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

use super::history::CueDelta;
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

/// Un elemento a colocar ya con su posición en segundos de fuente.
#[derive(Debug, Clone)]
pub(super) struct Job {
    pub item: CueItem,
    pub at_source: f64,
    pub pack_id: Option<String>,
    pub rule_id: Option<String>,
    /// La canción donde cae; sin ella, la que contiene `at_source`.
    pub region_id: Option<String>,
}

/// Lo que las asignaciones del usuario aportan a la resolución. Nada de esto se
/// persiste: solo ayuda a casar referencias por una elección.
#[derive(Debug, Default)]
pub(super) struct Assigned {
    /// Referencias que se omiten.
    pub omitted: HashSet<(AssignmentKind, String)>,
    /// Escenas elegidas, con el nombre de la referencia, solo para resolver.
    pub scenes: Vec<MixScene>,
    /// Pads elegidos con el nombre de la referencia.
    pub pads: Vec<(String, String)>,
}

/// Lo que un reaplicado quita antes de colocar lo nuevo.
#[derive(Debug, Clone, Default)]
pub(super) struct Removals {
    pub clip_ids: HashSet<String>,
    pub cue_ids: HashSet<String>,
}

impl Removals {
    fn is_empty(&self) -> bool {
        self.clip_ids.is_empty() && self.cue_ids.is_empty()
    }
}

/// El resultado de resolver un lote sobre copias de la sesión.
#[derive(Debug, Default)]
pub(super) struct Batch {
    pub clips: Vec<MidiClip>,
    pub cues: Vec<AutomationCue>,
    pub scenes: Vec<MixScene>,
    pub outcome: PlaceCueOutcome,
    /// Referencias sin casar y sin omitir, con la canción donde ocurrieron.
    pub pending: Vec<(UnresolvedReport, String)>,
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
        let song = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        let jobs: Vec<Job> = requests
            .iter()
            .map(|request| Job {
                item: request.item.clone(),
                at_source: source_seconds_at_view(song, request.at_seconds.max(0.0)),
                pack_id: request.pack_id.clone(),
                rule_id: request.rule_id.clone(),
                region_id: None,
            })
            .collect();
        self.run_batch(&jobs, target_track_id, assignments, installed_pads, &Removals::default(), audio)
    }

    /// Resuelve y confirma un lote: todo o nada y **un** paso de deshacer.
    pub(super) fn run_batch(
        &mut self,
        jobs: &[Job],
        target_track_id: Option<&str>,
        assignments: &[CueAssignment],
        installed_pads: Option<&[(String, String)]>,
        removals: &Removals,
        audio: &AudioController,
    ) -> Result<(TransportSnapshot, PlaceCueOutcome), DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let assigned = self.apply_assignments(&mut song, assignments, installed_pads)?;
        let aliases_saved = alias_count(&song, self.engine.song());
        let mut batch =
            self.resolve_batch(&mut song, jobs, target_track_id, &assigned, installed_pads)?;
        batch.outcome.aliases_saved = aliases_saved;

        if !batch.pending.is_empty() {
            // D5: nada cambia hasta que no quede ninguna referencia sin casar.
            return Ok((
                self.snapshot(),
                PlaceCueOutcome {
                    needs_assignment: batch.pending.into_iter().map(|(report, _)| report).collect(),
                    ..PlaceCueOutcome::default()
                },
            ));
        }

        let Batch { clips, cues, scenes, mut outcome, .. } = batch;
        outcome.midi_clips_placed = clips.len();
        outcome.cues_placed = cues.len();
        let song_changed = !clips.is_empty()
            || !outcome.tracks_created.is_empty()
            || outcome.aliases_saved > 0
            || song.midi_clips.iter().any(|clip| removals.clip_ids.contains(&clip.id));
        let cues_changed = !cues.is_empty()
            || self.automation.cues.iter().any(|cue| removals.cue_ids.contains(&cue.id));
        if !song_changed && !cues_changed {
            return Ok((self.snapshot(), outcome));
        }
        song.midi_clips.retain(|clip| !removals.clip_ids.contains(&clip.id));
        for clip in clips {
            Self::insert_midi_clip(&mut song, clip);
        }

        if !cues_changed && removals.is_empty() {
            // Un solo paso: el historial se apila una vez, antes de cualquier
            // cambio (también la pista creada), y se persiste una vez.
            self.push_history_entry();
            self.redo_stack.clear();
            let snapshot = self.commit_midi_clips(song, audio)?;
            return Ok((snapshot, outcome));
        }

        let mut automation = self.automation.clone();
        automation.mix_scenes = scenes;
        let mut all_cues: Vec<AutomationCue> = automation
            .cues
            .iter()
            .filter(|cue| !removals.cue_ids.contains(&cue.id))
            .cloned()
            .collect();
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
        if !automation.cues.is_empty() {
            automation.track_present = true;
        }

        // El mismo paso recuerda las cues de antes: deshacer quita clips y cues
        // a la vez (no hay una segunda pila).
        let delta = CueDelta::between(
            &self.automation.cues,
            &automation.cues,
            &self.automation.mix_scenes,
            &automation.mix_scenes,
        );
        self.push_history_entry_with_cues(delta);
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

    /// Aplica las asignaciones a la copia de la canción (elegir una pista =
    /// guardar el nombre como alias de ella) y devuelve lo que se omite.
    fn apply_assignments(
        &self,
        song: &mut Song,
        assignments: &[CueAssignment],
        installed_pads: Option<&[(String, String)]>,
    ) -> Result<Assigned, DesktopError> {
        let mut assigned = Assigned::default();
        for assignment in assignments {
            match (&assignment.choice, assignment.kind) {
                (None, kind) => {
                    assigned.omitted.insert(key(kind, &assignment.name));
                }
                (Some(scene_id), AssignmentKind::Scene) => {
                    let exists = self.automation.mix_scenes.iter().any(|scene| &scene.id == scene_id);
                    if !exists {
                        return Err(DesktopError::AudioCommand(format!("scene `{scene_id}` does not exist")));
                    }
                    assigned.scenes.push(MixScene {
                        id: scene_id.clone(),
                        name: assignment.name.clone(),
                        ramp_seconds: 0.0,
                        rules: Vec::new(),
                    });
                }
                (Some(pad_id), AssignmentKind::Pad) => {
                    let known = installed_pads
                        .is_some_and(|pads| pads.iter().any(|(id, _)| id == pad_id));
                    if !known {
                        return Err(DesktopError::AudioCommand(format!("pad `{pad_id}` is not installed")));
                    }
                    assigned.pads.push((pad_id.clone(), assignment.name.clone()));
                }
                (Some(track_id), AssignmentKind::Track) => {
                    let track = song
                        .tracks
                        .iter_mut()
                        .find(|track| &track.id == track_id)
                        .ok_or_else(|| DesktopError::TrackNotFound(track_id.clone()))?;
                    add_alias(track, &assignment.name);
                }
                (Some(_), kind) => {
                    return Err(DesktopError::AudioCommand(format!(
                        "{kind:?} references can only be omitted"
                    )))
                }
            }
        }
        Ok(assigned)
    }

    /// Resuelve cada elemento contra la canción (copia) sin tocar la sesión.
    pub(super) fn resolve_batch(
        &self,
        song: &mut Song,
        jobs: &[Job],
        target_track_id: Option<&str>,
        assigned: &Assigned,
        installed_pads: Option<&[(String, String)]>,
    ) -> Result<Batch, DesktopError> {
        let omitted = &assigned.omitted;
        let pads_lookup: Option<Vec<(String, String)>> = installed_pads.map(|installed| {
            assigned.pads.iter().chain(installed.iter()).cloned().collect()
        });
        let mut batch = Batch::default();
        let mut scenes: Vec<MixScene> = self.automation.mix_scenes.clone();
        let new_id = |kind: &str| new_entry_id(kind);

        for job in jobs {
            let item = &job.item;
            let region_id = job.region_id.clone().unwrap_or_else(|| {
                region_at(song, job.at_source)
                    .map(|region| region.id.clone())
                    .unwrap_or_default()
            });
            let scenes_now: Vec<MixScene> =
                assigned.scenes.iter().chain(scenes.iter()).cloned().collect();
            let mut context = ResolveContext::new(&scenes_now);
            context.target_track_id = target_track_id;
            context.pack_id = job.pack_id.as_deref();
            context.rule_id = job.rule_id.as_deref();
            context.pads = pads_lookup.as_deref();

            let mut resolution = resolve_item(item, song, &region_id, job.at_source, &context, &new_id);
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
                let created = create_midi_track(song, item)?;
                batch.outcome.tracks_created.push(created);
                resolution = resolve_item(item, song, &region_id, job.at_source, &context, &new_id);
            }

            let mut blocked = false;
            for reference in &resolution.unresolved {
                let kind = AssignmentKind::from(reference.kind);
                if !omitted.contains(&key(kind, &reference.name)) {
                    blocked = true;
                    batch.pending.push((
                        UnresolvedReport {
                            item_id: item.id.clone(),
                            item_name: item.name.clone(),
                            kind,
                            name: reference.name.clone(),
                        },
                        region_id.clone(),
                    ));
                }
            }
            if blocked {
                continue;
            }

            match resolution.resolved {
                Some(Resolved::Midi(clip)) => batch.clips.push(Self::normalized_midi_clip(song, clip)?),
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
                        batch.outcome.scenes_created.push(scene.id.clone());
                        scenes.push(scene);
                    }
                    batch.cues.push(cue);
                }
                None => {}
            }
        }
        batch.scenes = scenes;
        Ok(batch)
    }
}

/// Cuántos alias nuevos hay en `after` respecto a `before` (la sesión actual).
fn alias_count(after: &Song, before: Option<&Song>) -> usize {
    let Some(before) = before else { return 0 };
    after
        .tracks
        .iter()
        .map(|track| {
            let previous = before
                .tracks
                .iter()
                .find(|candidate| candidate.id == track.id)
                .map_or(0, |candidate| candidate.match_aliases.len());
            track.match_aliases.len().saturating_sub(previous)
        })
        .sum()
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
