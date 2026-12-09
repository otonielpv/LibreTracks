//! Colocar elementos de la biblioteca de cues en la sesión (plan `cue-library`,
//! pasos 04 y 05).
//!
//! Un lote es **un** paso de deshacer (D8): se resuelve todo sobre una copia de
//! la canción y solo si hay algo que cambiar se apila el historial una vez y se
//! persiste una vez. Los clips llevan `origin` (D7) para poder reaplicar sin
//! pisar lo editado a mano.

use libretracks_core::cue_library::{
    region_at, resolve_item, CueItem, ResolveContext, Resolved, UnresolvedKind,
};
use libretracks_core::{source_seconds_at_view, MidiClip, Song, Track, TrackKind};
use libretracks_project::cue_library::new_entry_id;
use serde::{Deserialize, Serialize};

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::DesktopSession;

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

/// Qué ha hecho un lote.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlaceCueOutcome {
    pub midi_clips_placed: usize,
    /// Pistas MIDI creadas porque ninguna casaba con el destino (D6).
    pub tracks_created: Vec<String>,
    /// Elementos de automatización: los coloca el paso 05, aquí se ignoran.
    pub automation_skipped: usize,
}

/// Lo que devuelve el comando: la sesión resultante y qué se hizo.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceCueResult {
    pub snapshot: TransportSnapshot,
    pub outcome: PlaceCueOutcome,
}

impl DesktopSession {
    /// Coloca los clips MIDI pedidos en **un** paso de deshacer.
    ///
    /// `target_track_id` = soltado sobre un carril MIDI concreto; `None` = casar
    /// por el nombre del destino y, si no hay pista, crearla con su puerto y
    /// canal (D6).
    pub fn place_cue_items(
        &mut self,
        requests: &[CuePlacementRequest],
        target_track_id: Option<&str>,
        audio: &AudioController,
    ) -> Result<(TransportSnapshot, PlaceCueOutcome), DesktopError> {
        self.sync_position(audio)?;
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let scenes = self.automation.mix_scenes.clone();
        let mut outcome = PlaceCueOutcome::default();
        let mut clips: Vec<MidiClip> = Vec::new();

        for request in requests {
            if !matches!(request.item.body, libretracks_core::cue_library::CueBody::Midi { .. }) {
                outcome.automation_skipped += 1;
                continue;
            }
            let at_source = source_seconds_at_view(&song, request.at_seconds.max(0.0));
            let region_id = region_at(&song, at_source)
                .map(|region| region.id.clone())
                .unwrap_or_default();
            let mut context = ResolveContext::new(&scenes);
            context.target_track_id = target_track_id;
            context.pack_id = request.pack_id.as_deref();
            context.rule_id = request.rule_id.as_deref();
            let new_id = |kind: &str| new_entry_id(kind);

            let mut resolution =
                resolve_item(&request.item, &song, &region_id, at_source, &context, &new_id);
            let missing_track = resolution
                .unresolved
                .iter()
                .any(|reference| reference.kind == UnresolvedKind::Track);
            if resolution.resolved.is_none() && missing_track && target_track_id.is_none() {
                let created = create_midi_track(&mut song, &request.item)?;
                outcome.tracks_created.push(created);
                resolution =
                    resolve_item(&request.item, &song, &region_id, at_source, &context, &new_id);
            }
            match resolution.resolved {
                Some(Resolved::Midi(clip)) => {
                    clips.push(Self::normalized_midi_clip(&song, clip)?);
                }
                _ => {
                    return Err(DesktopError::AudioCommand(format!(
                        "cue item `{}` could not be placed",
                        request.item.name
                    )))
                }
            }
        }

        if clips.is_empty() && outcome.tracks_created.is_empty() {
            return Ok((self.snapshot(), outcome));
        }
        outcome.midi_clips_placed = clips.len();
        for clip in clips {
            Self::insert_midi_clip(&mut song, clip);
        }
        // Un solo paso: el historial se apila una vez, antes de cualquier cambio
        // (también la pista creada), y se persiste una vez.
        self.push_history_entry();
        self.redo_stack.clear();
        let snapshot = self.commit_midi_clips(song, audio)?;
        Ok((snapshot, outcome))
    }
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
