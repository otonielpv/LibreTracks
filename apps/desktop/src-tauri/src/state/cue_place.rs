//! Colocar elementos de la biblioteca de cues en la sesión (plan `cue-library`,
//! pasos 04 y 05).
//!
//! Un lote es **un** paso de deshacer (D8): se resuelve todo sobre copias de la
//! canción y de la automatización y solo si no queda nada por asignar se apila
//! el historial una vez y se persiste una vez. Los clips y cues llevan `origin`
//! (D7) para poder reaplicar sin pisar lo editado a mano.
//!
//! Si alguna referencia no casa con nada (D5) no se toca la sesión: se devuelve
//! `needs_assignment` y quien llama vuelve con `assignments`. Elegir una pista
//! guarda el nombre de la referencia como alias de esa pista, así la próxima
//! vez casa sola.

use std::collections::HashSet;

use libretracks_core::cue_library::{
    region_at, resolve_item, CueBody, CueItem, ResolveContext, Resolved, UnresolvedKind,
};
use libretracks_core::mix_scene::MixScene;
use libretracks_core::{source_seconds_at_view, AutomationCue, MidiClip, Song, Track, TrackKind};
use libretracks_project::cue_library::new_entry_id;
use serde::{Deserialize, Serialize};

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::{validate_automation_cue, AudioChangeImpact, DesktopSession, UpdatePhase};

/// Un elemento a colocar y dónde (tiempo de vista, lo que el usuario ve).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuePlacementRequest {
    pub item: CueItem,
    pub at_seconds: f64,
    #[serde(default)]
    pub pack_id: Option<String>,
    #[serde(default)]
    pub rule_id: Option<String>,
}

/// Qué tipo de referencia no casó.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum AssignmentKind {
    Track,
    Marker,
    Song,
    Scene,
    Pad,
}

impl From<UnresolvedKind> for AssignmentKind {
    fn from(kind: UnresolvedKind) -> Self {
        match kind {
            UnresolvedKind::Track => Self::Track,
            UnresolvedKind::Marker => Self::Marker,
            UnresolvedKind::Song => Self::Song,
            UnresolvedKind::Scene => Self::Scene,
            UnresolvedKind::Pad => Self::Pad,
        }
    }
}

/// La decisión del usuario para una referencia sin casar: `choice` = id de la
/// pista elegida, o `None` para omitir esa acción. Vale para todos los
/// elementos del lote que la nombren. Solo las pistas admiten elegir; en el
/// resto de referencias la salida es omitir.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CueAssignment {
    pub kind: AssignmentKind,
    pub name: String,
    #[serde(default)]
    pub choice: Option<String>,
}

/// Una referencia que hay que asignar antes de colocar.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UnresolvedReport {
    pub item_id: String,
    pub item_name: String,
    pub kind: AssignmentKind,
    pub name: String,
}

/// Qué ha hecho un lote.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlaceCueOutcome {
    pub midi_clips_placed: usize,
    pub cues_placed: usize,
    /// Pistas MIDI creadas porque ninguna casaba con el destino (D6).
    pub tracks_created: Vec<String>,
    /// Ids de las escenas embebidas que se han creado en la sesión.
    pub scenes_created: Vec<String>,
    /// Alias guardados en pistas por una asignación.
    pub aliases_saved: usize,
    /// Referencias sin casar y sin asignación: si hay alguna, no se ha tocado
    /// nada.
    pub needs_assignment: Vec<UnresolvedReport>,
}

/// Lo que devuelve el comando: la sesión resultante y qué se hizo.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceCueResult {
    pub snapshot: TransportSnapshot,
    pub outcome: PlaceCueOutcome,
}

fn key(kind: AssignmentKind, name: &str) -> (AssignmentKind, String) {
    (kind, name.trim().to_lowercase())
}

impl DesktopSession {
    /// Coloca los elementos pedidos en **un** paso de deshacer.
    ///
    /// `target_track_id` = soltado sobre un carril MIDI concreto; `None` = casar
    /// por el nombre del destino y, si no hay pista, crearla con su puerto y
    /// canal (D6). `installed_pads` = `(id, nombre)` de los pads de esta
    /// máquina, `None` si no se conocen.
    pub fn place_cue_items(
        &mut self,
        requests: &[CuePlacementRequest],
        target_track_id: Option<&str>,
        assignments: &[CueAssignment],
        installed_pads: Option<&[(String, String)]>,
        audio: &AudioController,
    ) -> Result<(TransportSnapshot, PlaceCueOutcome), DesktopError> {
        self.sync_position(audio)?;
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let mut outcome = PlaceCueOutcome::default();

        // Asignaciones: elegir una pista = guardar el nombre como alias de ella
        // (en la copia; solo se persiste si el lote sale entero).
        let mut omitted: HashSet<(AssignmentKind, String)> = HashSet::new();
        for assignment in assignments {
            match (&assignment.choice, assignment.kind) {
                (None, kind) => {
                    omitted.insert(key(kind, &assignment.name));
                }
                (Some(track_id), AssignmentKind::Track) => {
                    let track = song
                        .tracks
                        .iter_mut()
                        .find(|track| &track.id == track_id)
                        .ok_or_else(|| DesktopError::TrackNotFound(track_id.clone()))?;
                    if add_alias(track, &assignment.name) {
                        outcome.aliases_saved += 1;
                    }
                }
                (Some(_), kind) => {
                    return Err(DesktopError::AudioCommand(format!(
                        "only tracks can be assigned; {kind:?} references can only be omitted"
                    )))
                }
            }
        }

        let mut scenes: Vec<MixScene> = self.automation.mix_scenes.clone();
        let mut clips: Vec<MidiClip> = Vec::new();
        let mut cues: Vec<AutomationCue> = Vec::new();
        let mut pending: Vec<UnresolvedReport> = Vec::new();
        let new_id = |kind: &str| new_entry_id(kind);

        for request in requests {
            let item = &request.item;
            let at_source = source_seconds_at_view(&song, request.at_seconds.max(0.0));
            let region_id = region_at(&song, at_source)
                .map(|region| region.id.clone())
                .unwrap_or_default();
            let scenes_now = scenes.clone();
            let mut context = ResolveContext::new(&scenes_now);
            context.target_track_id = target_track_id;
            context.pack_id = request.pack_id.as_deref();
            context.rule_id = request.rule_id.as_deref();
            context.pads = installed_pads;

            let mut resolution = resolve_item(item, &song, &region_id, at_source, &context, &new_id);
            let is_midi = matches!(item.body, CueBody::Midi { .. });

            // D6: un clip MIDI sin pista que case crea la suya, salvo que el
            // usuario soltara sobre un carril concreto o pidiera omitirlo.
            let missing_track = resolution
                .unresolved
                .iter()
                .any(|reference| reference.kind == UnresolvedKind::Track);
            let midi_name = item
                .destination
                .as_ref()
                .map(|destination| destination.track_name.as_str())
                .unwrap_or_default();
            if is_midi && resolution.resolved.is_none() && missing_track && target_track_id.is_none() {
                if omitted.contains(&key(AssignmentKind::Track, midi_name)) {
                    continue;
                }
                let created = create_midi_track(&mut song, item)?;
                outcome.tracks_created.push(created);
                resolution = resolve_item(item, &song, &region_id, at_source, &context, &new_id);
            }

            let mut blocked = false;
            for reference in &resolution.unresolved {
                let kind = AssignmentKind::from(reference.kind);
                if !omitted.contains(&key(kind, &reference.name)) {
                    blocked = true;
                    pending.push(UnresolvedReport {
                        item_id: item.id.clone(),
                        item_name: item.name.clone(),
                        kind,
                        name: reference.name.clone(),
                    });
                }
            }
            if blocked {
                continue;
            }

            match resolution.resolved {
                Some(Resolved::Midi(clip)) => clips.push(Self::normalized_midi_clip(&song, clip)?),
                Some(Resolved::Automation {
                    mut cue,
                    scenes_to_create,
                }) => {
                    // Lo omitido ya salió del cue; si no queda ninguna acción no
                    // hay nada que colocar.
                    if cue.actions.is_empty() {
                        continue;
                    }
                    cue.name = cue.name.trim().to_string();
                    if cue.name.is_empty() {
                        cue.name = "Automation cue".into();
                    }
                    for scene in scenes_to_create {
                        outcome.scenes_created.push(scene.id.clone());
                        scenes.push(scene);
                    }
                    cues.push(cue);
                }
                None => {}
            }
        }

        if !pending.is_empty() {
            // D5: nada cambia hasta que no quede ninguna referencia sin casar.
            return Ok((
                self.snapshot(),
                PlaceCueOutcome {
                    needs_assignment: pending,
                    ..PlaceCueOutcome::default()
                },
            ));
        }

        outcome.midi_clips_placed = clips.len();
        outcome.cues_placed = cues.len();
        let songs_changed = !clips.is_empty()
            || !outcome.tracks_created.is_empty()
            || outcome.aliases_saved > 0;
        if clips.is_empty() && cues.is_empty() && !songs_changed {
            return Ok((self.snapshot(), outcome));
        }
        for clip in clips {
            Self::insert_midi_clip(&mut song, clip);
        }

        if cues.is_empty() {
            // Un solo paso: el historial se apila una vez, antes de cualquier
            // cambio (también la pista creada), y se persiste una vez.
            self.push_history_entry();
            self.redo_stack.clear();
            let snapshot = self.commit_midi_clips(song, audio)?;
            return Ok((snapshot, outcome));
        }

        let mut automation = self.automation.clone();
        automation.mix_scenes = scenes;
        let mut all_cues = automation.cues.clone();
        for cue in cues {
            validate_automation_cue(&song, &automation, &cue)?;
            all_cues.push(cue);
        }
        all_cues.sort_by(|left, right| {
            left.at_seconds
                .partial_cmp(&right.at_seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // Una canción con arreglo aplicado se queda con sus cues en su bloque
        // (`absorb_cue_edits`), igual que al crear una a mano.
        super::structure_guard::absorb_cue_edits(&mut song, &self.automation.cues, &mut all_cues)?;
        automation.cues = all_cues;
        automation.track_present = true;

        // El mismo paso recuerda las cues de antes: deshacer quita clips y cues
        // a la vez (no hay una segunda pila).
        self.push_history_entry_with_cues();
        self.redo_stack.clear();
        self.persist_song_and_automation(
            song,
            Some(automation),
            audio,
            AudioChangeImpact::TimelineWindow,
            false,
            UpdatePhase::Commit,
        )?;
        self.reset_midi_cursor(self.engine.position_seconds());
        Ok((self.snapshot(), outcome))
    }
}

/// Suma `name` a los alias de la pista si no lo tiene ya (sin distinguir
/// mayúsculas) y devuelve si lo añadió.
fn add_alias(track: &mut Track, name: &str) -> bool {
    let wanted = name.trim().to_lowercase();
    if wanted.is_empty()
        || track.name.trim().to_lowercase() == wanted
        || track
            .match_aliases
            .iter()
            .any(|alias| alias.trim().to_lowercase() == wanted)
    {
        return false;
    }
    track.match_aliases.push(name.trim().to_string());
    true
}

/// Crea una pista MIDI para el destino del elemento y devuelve su id. El
/// nombre, puerto y canal salen del destino; sin él, una pista «MIDI».
fn create_midi_track(song: &mut Song, item: &CueItem) -> Result<String, DesktopError> {
    let destination = item.destination.as_ref();
    let name = destination
        .map(|destination| destination.track_name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "MIDI".to_string());
    let base = format!("track-{}", slug(&name));
    let mut id = base.clone();
    let mut counter = 2;
    while song.tracks.iter().any(|track| track.id == id) {
        id = format!("{base}-{counter}");
        counter += 1;
    }
    song.tracks.push(Track {
        eq: None,
        id: id.clone(),
        name,
        kind: TrackKind::Midi,
        parent_track_id: None,
        volume: 1.0,
        pan: 0.0,
        muted: false,
        solo: false,
        transpose_enabled: true,
        audio_to: "master".into(),
        channel_mode: Default::default(),
        color: None,
        auto_created: false,
        midi_port: destination.and_then(|destination| destination.port.clone()),
        midi_channel: destination.and_then(|destination| destination.channel).unwrap_or(1),
        midi_enabled: true,
        collapsed: false,
        height_offset: None,
        match_aliases: Vec::new(),
        guide: None,
        song_region_id: None,
    });
    Ok(id)
}

fn slug(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { "midi".into() } else { slug }
}
