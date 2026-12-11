//! Biblioteca de cues: el formato portable de un clip MIDI o de un cue de
//! automatización, y su resolución contra una canción (plan `cue-library`).
//!
//! Un [`CueItem`] nunca lleva ids de la sesión de origen (D4): las pistas van
//! por nombre, tipo y alias; las marcas por sección y aparición; las escenas
//! por nombre (con la escena embebida); los saltos `Frame` relativos al inicio
//! de la canción. El tiempo va en negras cuando es musical (D3) y se convierte
//! a segundos de fuente al colocar, con [`LeadGrid`], de modo que una curva de
//! cuatro negras dura cuatro negras a 70 y a 140 BPM (y en 6/8 como en 4/4).
//!
//! Todo es puro: nada aquí toca la sesión. Colocar de verdad es de los caminos
//! de edición existentes (`upsert_midi_clip` / `commit_cue_edit`).

use serde::{Deserialize, Serialize};

use crate::automation::{
    AutomationAction, AutomationCue, AutomationJumpTarget, AutomationTransition, SceneMode,
};
use crate::lead_time::{LeadGrid, LeadTime, LeadUnit};
use crate::lyrics_match::section_match_score;
use crate::lyrics_schedule::region_section_markers;
use crate::mix_scene::{MixScene, TrackSelector};
use crate::model::{
    Marker, MarkerKind, MidiClip, MidiEvent, MidiEventKind, Song, SongRegion, Track, TrackKind,
};
use crate::section_vocab::{marker_section_id, SectionId};
use crate::track_eq::TrackEq;
use crate::track_matching::fold_text;

pub const CUE_PACK_FORMAT: &str = "libretracks-cues";
pub const CUE_PACK_VERSION: u32 = 1;

/// Procedencia de lo colocado (D7). Los ids son de la biblioteca o del pack,
/// nunca de una sesión.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CueOrigin {
    pub item_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
}

/// Tiempo de un elemento (D3).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(tag = "unit", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MusicalTime {
    /// Negras, sea cual sea el compás (como Ableton y los ficheros MIDI): un
    /// cue de 4 negras dura 4 negras a 70 y a 140 BPM, en 4/4 y en 6/8.
    Quarters { count: f64 },
    /// Segundos fijos, para lo que la persona fija en segundos.
    Seconds { seconds: f64 },
}

impl MusicalTime {
    pub fn zero() -> Self {
        MusicalTime::Quarters { count: 0.0 }
    }

    fn amount(&self) -> f64 {
        match *self {
            MusicalTime::Quarters { count } => count,
            MusicalTime::Seconds { seconds } => seconds,
        }
    }

    /// Segundos de fuente de este tiempo medido desde `from`. Admite
    /// negativos (un desplazamiento antes del ancla); nunca baja de 0.
    pub fn seconds_from(&self, grid: &LeadGrid, from: f64) -> f64 {
        let amount = self.amount();
        if !amount.is_finite() || amount == 0.0 {
            return from;
        }
        if matches!(self, MusicalTime::Seconds { .. }) {
            return (from + amount).max(0.0);
        }
        if amount > 0.0 {
            grid.seconds_after(from, amount, LeadUnit::Quarters)
        } else {
            grid.seconds_before(from, -amount, LeadUnit::Quarters)
        }
    }
}

/// Una sección del vocabulario único (`section_vocab`), serializable.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PortableSection {
    pub kind: MarkerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<u8>,
}

impl From<SectionId> for PortableSection {
    fn from(id: SectionId) -> Self {
        Self {
            kind: id.kind,
            variant: id.variant,
        }
    }
}

impl From<PortableSection> for SectionId {
    fn from(section: PortableSection) -> Self {
        SectionId {
            kind: section.kind,
            variant: section.variant,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PortableMidiKind {
    Note {
        note: u8,
        velocity: u8,
        duration: MusicalTime,
    },
    ControlChange {
        controller: u8,
        value: u8,
    },
    ProgramChange {
        program: u8,
    },
    ControlCurve {
        controller: u8,
        from_value: u8,
        to_value: u8,
        duration: MusicalTime,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PortableMidiEvent {
    pub at: MusicalTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    pub kind: PortableMidiKind,
}

/// Pista MIDI sugerida para un clip (D6).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MidiDestination {
    pub track_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CueBody {
    Midi {
        events: Vec<PortableMidiEvent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lead: Option<LeadTime>,
    },
    Automation {
        actions: Vec<PortableAction>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_runs: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lead: Option<LeadTime>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CueItem {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub body: CueBody,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<MidiDestination>,
}

/// Una pista por nombre, tipo y alias (D4).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackRef {
    pub name: String,
    pub kind: TrackKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

/// Una marca por sección y aparición (1 = la primera), con el nombre de
/// respaldo para lo que no es una sección reconocida.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MarkerRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<PortableSection>,
    #[serde(default)]
    pub name: String,
    #[serde(default = "first_occurrence")]
    pub occurrence: u32,
}

fn first_occurrence() -> u32 {
    1
}

/// Una escena de mezcla por nombre, con la escena embebida si hay que crearla.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SceneRef {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<MixScene>,
}

/// Un pad por el id del pack, con el nombre de respaldo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PadRef {
    pub pad_id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PortableJumpTarget {
    Marker { marker: MarkerRef },
    /// Otra canción por su nombre.
    Song { name: String },
    /// Un punto de esta canción, desde su inicio.
    SongOffset { at: MusicalTime },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PortableAction {
    Jump {
        target: PortableJumpTarget,
        #[serde(default)]
        transition: AutomationTransition,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mix_scene: Option<SceneRef>,
    },
    SetTrackMute {
        track: TrackRef,
        muted: bool,
    },
    SetTrackSolo {
        track: TrackRef,
        solo: bool,
    },
    SetTrackMix {
        track: TrackRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        volume: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pan: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ramp_seconds: Option<f64>,
    },
    SetTrackEq {
        track: TrackRef,
        #[serde(default)]
        eq: Option<TrackEq>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ramp_seconds: Option<f64>,
    },
    SetTrackEqEnabled {
        track: TrackRef,
        enabled: bool,
    },
    ApplyScene {
        scene: SceneRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ramp_seconds: Option<f64>,
        #[serde(default, skip_serializing_if = "SceneMode::is_apply")]
        mode: SceneMode,
    },
    SetPad {
        enabled: bool,
        pad: PadRef,
        pad_key: i32,
        volume: f64,
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fade_in_seconds: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fade_out_seconds: Option<f64>,
    },
    /// Una acción sin referencias a la sesión (metrónomo, guía de voz, espera):
    /// viaja tal cual.
    Plain { action: AutomationAction },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlacementRule {
    pub id: String,
    pub item_ids: Vec<String>,
    pub anchor: Anchor,
    /// Desplazamiento desde el ancla; puede ser negativo.
    #[serde(default = "MusicalTime::zero")]
    pub offset: MusicalTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Anchor {
    Section {
        section: PortableSection,
        occurrence: Occurrence,
    },
    /// Un nombre libre sin tipo de sección reconocido.
    SectionText { text: String },
    SongStart,
    SongEnd,
}

/// Qué apariciones de la sección casan. `Nth` cuenta desde 1.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Occurrence {
    #[default]
    All,
    Nth { n: u8 },
    Last,
}

/// El fichero `.ltcues`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CuePack {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub items: Vec<CueItem>,
    #[serde(default)]
    pub rules: Vec<PlacementRule>,
    #[serde(default)]
    pub scenes: Vec<MixScene>,
    /// Título de la canción de origen cuando el pack sale de una sesión de
    /// referencia. «Aplicar cues» avisa si no coincide con la canción destino.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_reference: Option<String>,
}

impl CuePack {
    pub fn new(id: &str, name: &str) -> Self {
        Self {
            format: CUE_PACK_FORMAT.to_string(),
            version: CUE_PACK_VERSION,
            id: id.to_string(),
            name: name.to_string(),
            items: Vec::new(),
            rules: Vec::new(),
            scenes: Vec::new(),
            from_reference: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Sesión → portable
// ---------------------------------------------------------------------------

pub fn region_at(song: &Song, seconds: f64) -> Option<&SongRegion> {
    song.regions
        .iter()
        .find(|region| seconds >= region.start_seconds && seconds < region.end_seconds)
        .or_else(|| song.regions.first())
}

fn track_ref(song: &Song, track_id: &str) -> TrackRef {
    match song.tracks.iter().find(|track| track.id == track_id) {
        Some(track) => TrackRef {
            name: track.name.clone(),
            kind: track.kind,
            aliases: track.match_aliases.clone(),
        },
        // Sin pista no hay nombre que dar, y un id de sesión no puede salir:
        // queda vacío y al colocar saldrá como «sin resolver» (D5).
        None => TrackRef {
            name: String::new(),
            kind: TrackKind::Audio,
            aliases: Vec::new(),
        },
    }
}

/// La referencia a una marca: su sección y la aparición (desde 1) entre las
/// marcas de su región que son de esa misma sección.
fn marker_ref(song: &Song, marker_id: &str) -> MarkerRef {
    let Some(marker) = song.section_markers.iter().find(|m| m.id == marker_id) else {
        return MarkerRef {
            section: None,
            name: String::new(),
            occurrence: 1,
        };
    };
    let section = marker_section_id(marker);
    let siblings: Vec<&Marker> = match region_at(song, marker.start_seconds) {
        Some(region) => region_section_markers(song, region),
        None => Vec::new(),
    };
    let occurrence = match section {
        Some(section) => {
            siblings
                .iter()
                .filter(|other| marker_section_id(other) == Some(section))
                .position(|other| other.id == marker.id)
                .unwrap_or(0) as u32
                + 1
        }
        None => 1,
    };
    MarkerRef {
        section: section.map(PortableSection::from),
        name: marker.name.clone(),
        occurrence,
    }
}

/// La escena sin ids de la sesión: su id se vacía y una regla por id de pista
/// pasa a «el nombre de la pista contiene…».
fn portable_scene(song: &Song, scene: &MixScene) -> MixScene {
    let mut portable = scene.clone();
    portable.id = String::new();
    let convert = |selector: &mut TrackSelector| {
        if let TrackSelector::Track { track_id } = selector {
            let name = song
                .tracks
                .iter()
                .find(|track| &track.id == track_id)
                .map(|track| track.name.clone())
                .unwrap_or_default();
            *selector = TrackSelector::NameContains { words: vec![name] };
        }
    };
    for rule in &mut portable.rules {
        convert(&mut rule.select);
        rule.except.iter_mut().for_each(convert);
    }
    portable
}

fn scene_ref(song: &Song, scenes: &[MixScene], scene_id: &str) -> SceneRef {
    match scenes.iter().find(|scene| scene.id == scene_id) {
        Some(scene) => SceneRef {
            name: scene.name.clone(),
            scene: Some(portable_scene(song, scene)),
        },
        None => SceneRef {
            name: String::new(),
            scene: None,
        },
    }
}

/// Un clip MIDI de una sesión, como elemento de la biblioteca (D3, D4).
pub fn midi_clip_to_item(song: &Song, clip: &MidiClip, item_id: &str, group: &str) -> CueItem {
    let grid = LeadGrid::new(song);
    let start = clip.timeline_start_seconds;
    let beats = |from: f64, seconds: f64| MusicalTime::Quarters {
        count: grid.musical_span(from, from + seconds.max(0.0), LeadUnit::Quarters),
    };
    let events = clip
        .events
        .iter()
        .map(|event| {
            let at_seconds = event.at_seconds.max(0.0);
            let at_abs = start + at_seconds;
            let kind = match &event.kind {
                MidiEventKind::Note {
                    note,
                    velocity,
                    duration_seconds,
                } => PortableMidiKind::Note {
                    note: *note,
                    velocity: *velocity,
                    duration: beats(at_abs, *duration_seconds),
                },
                MidiEventKind::ControlChange { controller, value } => {
                    PortableMidiKind::ControlChange {
                        controller: *controller,
                        value: *value,
                    }
                }
                MidiEventKind::ProgramChange { program } => {
                    PortableMidiKind::ProgramChange { program: *program }
                }
                MidiEventKind::ControlCurve {
                    controller,
                    from_value,
                    to_value,
                    duration_seconds,
                } => PortableMidiKind::ControlCurve {
                    controller: *controller,
                    from_value: *from_value,
                    to_value: *to_value,
                    duration: beats(at_abs, *duration_seconds),
                },
            };
            PortableMidiEvent {
                at: beats(start, at_seconds),
                channel: event.channel,
                kind,
            }
        })
        .collect();
    let destination = song
        .tracks
        .iter()
        .find(|track| track.id == clip.track_id)
        .map(|track| MidiDestination {
            track_name: track.name.clone(),
            port: track.midi_port.clone(),
            channel: Some(track.midi_channel),
        });
    CueItem {
        id: item_id.to_string(),
        name: clip.name.clone(),
        group: group.to_string(),
        color: clip.color.clone(),
        body: CueBody::Midi {
            events,
            lead: clip.lead,
        },
        destination,
    }
}

fn portable_action(
    song: &Song,
    scenes: &[MixScene],
    action: &AutomationAction,
    region: Option<&SongRegion>,
    grid: &LeadGrid,
) -> PortableAction {
    match action {
        AutomationAction::Jump {
            target,
            transition,
            mix_scene_id,
        } => PortableAction::Jump {
            target: match target {
                AutomationJumpTarget::Marker { marker_id } => PortableJumpTarget::Marker {
                    marker: marker_ref(song, marker_id),
                },
                AutomationJumpTarget::Region { region_id } => PortableJumpTarget::Song {
                    name: song
                        .regions
                        .iter()
                        .find(|region| &region.id == region_id)
                        .map(|region| region.name.clone())
                        .unwrap_or_default(),
                },
                AutomationJumpTarget::Frame { seconds } => {
                    let from = region.map_or(0.0, |region| region.start_seconds);
                    PortableJumpTarget::SongOffset {
                        at: MusicalTime::Quarters {
                            count: grid.musical_span(from, *seconds, LeadUnit::Quarters),
                        },
                    }
                }
            },
            transition: transition.clone(),
            mix_scene: mix_scene_id
                .as_deref()
                .map(|id| scene_ref(song, scenes, id)),
        },
        AutomationAction::SetTrackMute { track_id, muted } => PortableAction::SetTrackMute {
            track: track_ref(song, track_id),
            muted: *muted,
        },
        AutomationAction::SetTrackSolo { track_id, solo } => PortableAction::SetTrackSolo {
            track: track_ref(song, track_id),
            solo: *solo,
        },
        AutomationAction::SetTrackMix {
            track_id,
            volume,
            pan,
            ramp_seconds,
        } => PortableAction::SetTrackMix {
            track: track_ref(song, track_id),
            volume: *volume,
            pan: *pan,
            ramp_seconds: *ramp_seconds,
        },
        AutomationAction::SetTrackEq {
            track_id,
            eq,
            ramp_seconds,
        } => PortableAction::SetTrackEq {
            track: track_ref(song, track_id),
            eq: eq.clone(),
            ramp_seconds: *ramp_seconds,
        },
        AutomationAction::SetTrackEqEnabled { track_id, enabled } => {
            PortableAction::SetTrackEqEnabled {
                track: track_ref(song, track_id),
                enabled: *enabled,
            }
        }
        AutomationAction::ApplyScene {
            scene_id,
            ramp_seconds,
            mode,
        } => PortableAction::ApplyScene {
            scene: scene_ref(song, scenes, scene_id),
            ramp_seconds: *ramp_seconds,
            mode: *mode,
        },
        AutomationAction::SetPad {
            enabled,
            pad_id,
            pad_key,
            volume,
            output,
            fade_in_seconds,
            fade_out_seconds,
        } => PortableAction::SetPad {
            enabled: *enabled,
            pad: PadRef {
                pad_id: pad_id.clone(),
                name: pad_id.clone(),
            },
            pad_key: *pad_key,
            volume: *volume,
            output: output.clone(),
            fade_in_seconds: *fade_in_seconds,
            fade_out_seconds: *fade_out_seconds,
        },
        other => PortableAction::Plain {
            action: other.clone(),
        },
    }
}

/// Un cue de automatización de una sesión, como elemento (D3, D4). `scenes`
/// son las escenas de mezcla de la sesión (viven fuera del `Song`).
pub fn automation_cue_to_item(
    song: &Song,
    scenes: &[MixScene],
    cue: &AutomationCue,
    item_id: &str,
    group: &str,
) -> CueItem {
    let grid = LeadGrid::new(song);
    let region = region_at(song, cue.at_seconds);
    CueItem {
        id: item_id.to_string(),
        name: cue.name.clone(),
        group: group.to_string(),
        color: None,
        body: CueBody::Automation {
            actions: cue
                .actions
                .iter()
                .map(|action| portable_action(song, scenes, action, region, &grid))
                .collect(),
            max_runs: cue.max_runs,
            lead: cue.lead,
        },
        destination: None,
    }
}

// ---------------------------------------------------------------------------
// Portable → sesión
// ---------------------------------------------------------------------------

/// Lo que hace falta para resolver, además de la canción.
pub struct ResolveContext<'a> {
    /// Escenas de mezcla de la sesión destino.
    pub scenes: &'a [MixScene],
    /// Si se suelta sobre un carril MIDI, ese carril manda (D6).
    pub target_track_id: Option<&'a str>,
    pub pack_id: Option<&'a str>,
    pub rule_id: Option<&'a str>,
    /// Pads instalados en esta máquina como `(id, nombre)`. `None` = no se sabe
    /// y el id del pack pasa tal cual; `Some` = el pad casa por id, si no por
    /// nombre y, si no, queda sin resolver.
    pub pads: Option<&'a [(String, String)]>,
}

impl<'a> ResolveContext<'a> {
    pub fn new(scenes: &'a [MixScene]) -> Self {
        Self {
            scenes,
            target_track_id: None,
            pack_id: None,
            rule_id: None,
            pads: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedKind {
    Track,
    Marker,
    Song,
    Scene,
    Pad,
}

/// Una referencia que no casó con nada de la canción destino (D5).
#[derive(Debug, Clone, PartialEq)]
pub struct UnresolvedRef {
    /// Índice de la acción en el elemento; `None` si es la pista de un clip MIDI.
    pub action_index: Option<usize>,
    pub kind: UnresolvedKind,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Resolved {
    Midi(MidiClip),
    Automation {
        cue: AutomationCue,
        /// Escenas embebidas que no existen en la sesión: hay que crearlas
        /// (ya traen el id que usa el cue).
        scenes_to_create: Vec<MixScene>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resolution {
    pub resolved: Option<Resolved>,
    pub unresolved: Vec<UnresolvedRef>,
}

fn normalized(text: &str) -> String {
    fold_text(text).trim().to_string()
}

fn track_score(track: &Track, reference: &TrackRef) -> u8 {
    if track.kind != reference.kind {
        return 0;
    }
    let wanted = normalized(&reference.name);
    let own_name = normalized(&track.name);
    if !wanted.is_empty() && own_name == wanted {
        return 3;
    }
    let own_aliases: Vec<String> = track.match_aliases.iter().map(|a| normalized(a)).collect();
    if !wanted.is_empty() && own_aliases.contains(&wanted) {
        return 2;
    }
    let by_ref_alias = reference.aliases.iter().map(|a| normalized(a)).any(|alias| {
        !alias.is_empty() && (alias == own_name || own_aliases.contains(&alias))
    });
    u8::from(by_ref_alias)
}

/// La pista de la canción que corresponde a `reference`: nombre, luego alias,
/// y a igualdad las que son de esta canción antes que las compartidas.
pub fn find_track<'a>(song: &'a Song, region_id: &str, reference: &TrackRef) -> Option<&'a Track> {
    song.tracks
        .iter()
        .filter(|track| {
            track
                .song_region_id
                .as_deref()
                .is_none_or(|owner| owner == region_id)
        })
        .map(|track| (track_score(track, reference), track))
        .filter(|(score, _)| *score > 0)
        .max_by_key(|(score, track)| {
            (
                *score,
                u8::from(track.song_region_id.as_deref() == Some(region_id)),
            )
        })
        .map(|(_, track)| track)
}

/// Las marcas de sección de la región que casan con `section`, en orden de
/// tiempo (mismo criterio de casado que la letra por red).
fn markers_for_section<'a>(
    song: &'a Song,
    region: &SongRegion,
    section: SectionId,
) -> Vec<&'a Marker> {
    region_section_markers(song, region)
        .into_iter()
        .filter(|marker| {
            marker_section_id(marker)
                .is_some_and(|candidate| section_match_score(candidate, section) > 0)
        })
        .collect()
}

fn markers_for_text<'a>(song: &'a Song, region: &SongRegion, text: &str) -> Vec<&'a Marker> {
    let wanted = normalized(text);
    region_section_markers(song, region)
        .into_iter()
        .filter(|marker| normalized(&marker.name) == wanted)
        .collect()
}

fn resolve_marker<'a>(
    song: &'a Song,
    region: &SongRegion,
    reference: &MarkerRef,
) -> Option<&'a Marker> {
    let matches = match reference.section {
        Some(section) => markers_for_section(song, region, section.into()),
        None => markers_for_text(song, region, &reference.name),
    };
    let nth = reference.occurrence.max(1) as usize - 1;
    matches.get(nth).copied()
}

fn resolve_scene(
    reference: &SceneRef,
    ctx: &ResolveContext,
    new_id: &dyn Fn(&str) -> String,
    to_create: &mut Vec<MixScene>,
) -> Option<String> {
    let wanted = normalized(&reference.name);
    if let Some(existing) = ctx
        .scenes
        .iter()
        .find(|scene| !wanted.is_empty() && normalized(&scene.name) == wanted)
    {
        return Some(existing.id.clone());
    }
    let embedded = reference.scene.as_ref()?;
    if let Some(created) = to_create
        .iter()
        .find(|scene| normalized(&scene.name) == normalized(&embedded.name))
    {
        return Some(created.id.clone());
    }
    let mut scene = embedded.clone();
    scene.id = new_id("scene");
    let id = scene.id.clone();
    to_create.push(scene);
    Some(id)
}

fn resolve_midi(
    item: &CueItem,
    events: &[PortableMidiEvent],
    lead: Option<LeadTime>,
    song: &Song,
    region_id: &str,
    at_source_seconds: f64,
    ctx: &ResolveContext,
    new_id: &dyn Fn(&str) -> String,
    origin: Option<CueOrigin>,
) -> Resolution {
    let grid = LeadGrid::new(song);
    let track_id = match ctx.target_track_id {
        Some(id) => song
            .tracks
            .iter()
            .find(|track| track.id == id && track.kind == TrackKind::Midi)
            .map(|track| track.id.clone()),
        None => item.destination.as_ref().and_then(|destination| {
            let reference = TrackRef {
                name: destination.track_name.clone(),
                kind: TrackKind::Midi,
                aliases: Vec::new(),
            };
            find_track(song, region_id, &reference).map(|track| track.id.clone())
        }),
    };
    let Some(track_id) = track_id else {
        return Resolution {
            resolved: None,
            unresolved: vec![UnresolvedRef {
                action_index: None,
                kind: UnresolvedKind::Track,
                name: item
                    .destination
                    .as_ref()
                    .map(|destination| destination.track_name.clone())
                    .unwrap_or_default(),
            }],
        };
    };
    let events = events
        .iter()
        .map(|event| {
            let at_abs = event.at.seconds_from(&grid, at_source_seconds);
            let span = |duration: &MusicalTime| {
                duration.seconds_from(&grid, at_abs).max(at_abs) - at_abs
            };
            let kind = match &event.kind {
                PortableMidiKind::Note {
                    note,
                    velocity,
                    duration,
                } => MidiEventKind::Note {
                    note: *note,
                    velocity: *velocity,
                    duration_seconds: span(duration),
                },
                PortableMidiKind::ControlChange { controller, value } => {
                    MidiEventKind::ControlChange {
                        controller: *controller,
                        value: *value,
                    }
                }
                PortableMidiKind::ProgramChange { program } => {
                    MidiEventKind::ProgramChange { program: *program }
                }
                PortableMidiKind::ControlCurve {
                    controller,
                    from_value,
                    to_value,
                    duration,
                } => MidiEventKind::ControlCurve {
                    controller: *controller,
                    from_value: *from_value,
                    to_value: *to_value,
                    duration_seconds: span(duration),
                },
            };
            MidiEvent {
                id: new_id("event"),
                at_seconds: (at_abs - at_source_seconds).max(0.0),
                channel: event.channel,
                kind,
            }
        })
        .collect();
    Resolution {
        resolved: Some(Resolved::Midi(MidiClip {
            id: new_id("midiclip"),
            track_id,
            timeline_start_seconds: at_source_seconds,
            name: item.name.clone(),
            events,
            color: item.color.clone(),
            lead,
            origin,
        })),
        unresolved: Vec::new(),
    }
}

fn resolve_action(
    action: &PortableAction,
    index: usize,
    song: &Song,
    region_id: &str,
    grid: &LeadGrid,
    ctx: &ResolveContext,
    new_id: &dyn Fn(&str) -> String,
    scenes_to_create: &mut Vec<MixScene>,
    unresolved: &mut Vec<UnresolvedRef>,
) -> Option<AutomationAction> {
    let region = song.regions.iter().find(|region| region.id == region_id);
    let mut miss = |kind: UnresolvedKind, name: &str| {
        unresolved.push(UnresolvedRef {
            action_index: Some(index),
            kind,
            name: name.to_string(),
        });
    };
    let track = |reference: &TrackRef, miss: &mut dyn FnMut(UnresolvedKind, &str)| {
        let found = find_track(song, region_id, reference).map(|track| track.id.clone());
        if found.is_none() {
            miss(UnresolvedKind::Track, &reference.name);
        }
        found
    };
    match action {
        PortableAction::Jump {
            target,
            transition,
            mix_scene,
        } => {
            let target = match target {
                PortableJumpTarget::Marker { marker } => {
                    let found = region.and_then(|region| resolve_marker(song, region, marker));
                    if found.is_none() {
                        miss(UnresolvedKind::Marker, &marker.name);
                    }
                    found.map(|marker| AutomationJumpTarget::Marker {
                        marker_id: marker.id.clone(),
                    })
                }
                PortableJumpTarget::Song { name } => {
                    let found = song.regions.iter().find(|candidate| {
                        !name.is_empty() && normalized(&candidate.name) == normalized(name)
                    });
                    if found.is_none() {
                        miss(UnresolvedKind::Song, name);
                    }
                    found.map(|region| AutomationJumpTarget::Region {
                        region_id: region.id.clone(),
                    })
                }
                PortableJumpTarget::SongOffset { at } => {
                    let from = region.map_or(0.0, |region| region.start_seconds);
                    Some(AutomationJumpTarget::Frame {
                        seconds: at.seconds_from(grid, from),
                    })
                }
            };
            let mix_scene_id = match mix_scene {
                Some(reference) => {
                    let id = resolve_scene(reference, ctx, new_id, scenes_to_create);
                    if id.is_none() {
                        miss(UnresolvedKind::Scene, &reference.name);
                    }
                    Some(id)
                }
                None => None,
            };
            // Con la escena pedida y sin casar, el salto no se coloca a medias.
            if matches!(mix_scene_id, Some(None)) {
                return None;
            }
            Some(AutomationAction::Jump {
                target: target?,
                transition: transition.clone(),
                mix_scene_id: mix_scene_id.flatten(),
            })
        }
        PortableAction::SetTrackMute { track: reference, muted } => track(reference, &mut miss)
            .map(|track_id| AutomationAction::SetTrackMute {
                track_id,
                muted: *muted,
            }),
        PortableAction::SetTrackSolo { track: reference, solo } => track(reference, &mut miss)
            .map(|track_id| AutomationAction::SetTrackSolo {
                track_id,
                solo: *solo,
            }),
        PortableAction::SetTrackMix {
            track: reference,
            volume,
            pan,
            ramp_seconds,
        } => track(reference, &mut miss).map(|track_id| AutomationAction::SetTrackMix {
            track_id,
            volume: *volume,
            pan: *pan,
            ramp_seconds: *ramp_seconds,
        }),
        PortableAction::SetTrackEq {
            track: reference,
            eq,
            ramp_seconds,
        } => track(reference, &mut miss).map(|track_id| AutomationAction::SetTrackEq {
            track_id,
            eq: eq.clone(),
            ramp_seconds: *ramp_seconds,
        }),
        PortableAction::SetTrackEqEnabled {
            track: reference,
            enabled,
        } => track(reference, &mut miss).map(|track_id| AutomationAction::SetTrackEqEnabled {
            track_id,
            enabled: *enabled,
        }),
        PortableAction::ApplyScene {
            scene,
            ramp_seconds,
            mode,
        } => match resolve_scene(scene, ctx, new_id, scenes_to_create) {
            Some(scene_id) => Some(AutomationAction::ApplyScene {
                scene_id,
                ramp_seconds: *ramp_seconds,
                mode: *mode,
            }),
            None => {
                miss(UnresolvedKind::Scene, &scene.name);
                None
            }
        },
        PortableAction::SetPad {
            enabled,
            pad,
            pad_key,
            volume,
            output,
            fade_in_seconds,
            fade_out_seconds,
        } => {
            let pad_id = match ctx.pads {
                None => Some(pad.pad_id.clone()),
                Some(installed) => installed
                    .iter()
                    .find(|(id, _)| *id == pad.pad_id)
                    .or_else(|| {
                        let wanted = normalized(&pad.name);
                        installed
                            .iter()
                            .find(|(_, name)| !wanted.is_empty() && normalized(name) == wanted)
                    })
                    .map(|(id, _)| id.clone()),
            };
            let Some(pad_id) = pad_id else {
                let label = if pad.name.is_empty() { &pad.pad_id } else { &pad.name };
                miss(UnresolvedKind::Pad, label);
                return None;
            };
            Some(AutomationAction::SetPad {
                enabled: *enabled,
                pad_id,
                pad_key: *pad_key,
                volume: *volume,
                output: output.clone(),
                fade_in_seconds: *fade_in_seconds,
                fade_out_seconds: *fade_out_seconds,
            })
        }
        PortableAction::Plain { action } => Some(action.clone()),
    }
}

/// Un elemento colocado en `region_id` con su ancla en `at_source_seconds`
/// (segundos de fuente). Lo que no case va a `unresolved` y no se inventa
/// (D5): un cue con acciones sin resolver llega sin ellas y quien llama decide
/// (asignar u omitir) antes de colocar.
pub fn resolve_item(
    item: &CueItem,
    song: &Song,
    region_id: &str,
    at_source_seconds: f64,
    ctx: &ResolveContext,
    new_id: &dyn Fn(&str) -> String,
) -> Resolution {
    let origin = Some(CueOrigin {
        item_id: item.id.clone(),
        pack_id: ctx.pack_id.map(str::to_string),
        rule_id: ctx.rule_id.map(str::to_string),
    });
    match &item.body {
        CueBody::Midi { events, lead } => resolve_midi(
            item,
            events,
            *lead,
            song,
            region_id,
            at_source_seconds,
            ctx,
            new_id,
            origin,
        ),
        CueBody::Automation {
            actions,
            max_runs,
            lead,
        } => {
            let grid = LeadGrid::new(song);
            let mut unresolved = Vec::new();
            let mut scenes_to_create = Vec::new();
            let resolved_actions = actions
                .iter()
                .enumerate()
                .filter_map(|(index, action)| {
                    resolve_action(
                        action,
                        index,
                        song,
                        region_id,
                        &grid,
                        ctx,
                        new_id,
                        &mut scenes_to_create,
                        &mut unresolved,
                    )
                })
                .collect();
            Resolution {
                resolved: Some(Resolved::Automation {
                    cue: AutomationCue {
                        id: new_id("cue"),
                        name: item.name.clone(),
                        at_seconds: at_source_seconds,
                        enabled: true,
                        max_runs: *max_runs,
                        actions: resolved_actions,
                        lead: *lead,
                        origin,
                    },
                    scenes_to_create,
                }),
                unresolved,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Reglas
// ---------------------------------------------------------------------------

/// Dónde cae un elemento en una canción, sin tocar nada.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub region_id: String,
    pub item_id: String,
    pub rule_id: String,
    pub at_source_seconds: f64,
}

fn pick_occurrence(matches: Vec<f64>, occurrence: Occurrence) -> Vec<f64> {
    match occurrence {
        Occurrence::All => matches,
        Occurrence::Nth { n } => (n as usize)
            .checked_sub(1)
            .and_then(|index| matches.get(index).copied())
            .into_iter()
            .collect(),
        Occurrence::Last => matches.last().copied().into_iter().collect(),
    }
}

fn anchors_of(song: &Song, region: &SongRegion, anchor: &Anchor) -> Vec<f64> {
    match anchor {
        Anchor::SongStart => vec![region.start_seconds],
        Anchor::SongEnd => vec![region.end_seconds],
        Anchor::Section {
            section,
            occurrence,
        } => pick_occurrence(
            markers_for_section(song, region, (*section).into())
                .into_iter()
                .map(|marker| marker.start_seconds)
                .collect(),
            *occurrence,
        ),
        Anchor::SectionText { text } => markers_for_text(song, region, text)
            .into_iter()
            .map(|marker| marker.start_seconds)
            .collect(),
    }
}

/// Dónde cae cada elemento de las reglas del pack en cada canción.
/// `Occurrence::All` da una por cada marca que casa.
pub fn plan_rules(pack: &CuePack, song: &Song, region_ids: &[String]) -> Vec<Placement> {
    let grid = LeadGrid::new(song);
    let mut placements = Vec::new();
    for region_id in region_ids {
        let Some(region) = song.regions.iter().find(|region| &region.id == region_id) else {
            continue;
        };
        for rule in &pack.rules {
            for anchor in anchors_of(song, region, &rule.anchor) {
                let at = rule.offset.seconds_from(&grid, anchor);
                for item_id in &rule.item_ids {
                    placements.push(Placement {
                        region_id: region_id.clone(),
                        item_id: item_id.clone(),
                        rule_id: rule.id.clone(),
                        at_source_seconds: at,
                    });
                }
            }
        }
    }
    placements
}

// ---------------------------------------------------------------------------
// Reglas a partir de una canción montada (paso 06)
// ---------------------------------------------------------------------------

/// Un clip o cue ya colocado en la canción: qué elemento portable es y dónde
/// cae (segundos de fuente).
#[derive(Debug, Clone, PartialEq)]
pub struct InferEntry {
    pub item_id: String,
    pub at_seconds: f64,
}

/// Por debajo de esto (en negras) un elemento se considera sobre la marca.
const ON_MARKER_QUARTERS: f64 = 1.0 / 16.0;

/// Reglas que reproducen lo montado en `region_id`.
///
/// Cada elemento se ancla a la marca de sección más cercana **antes o en** su
/// posición. A menos de 1/16 de negra de ella, offset 0; si no, **offset
/// positivo en negras desde esa marca anterior** (un clip una negra antes del
/// puente queda a +N de la marca previa, no a −1 del puente). Un elemento
/// anterior a la primera marca se ancla a `SongStart` con su offset. Los
/// elementos iguales en apariciones de la misma sección se funden en una regla
/// `Occurrence::All` cuando cubren todas las apariciones; si no, una `Nth` por
/// aparición. Reglas con el mismo ancla y offset comparten `item_ids`.
pub fn infer_rules(
    song: &Song,
    region_id: &str,
    entries: &[InferEntry],
    new_id: &dyn Fn(&str) -> String,
) -> Vec<PlacementRule> {
    let Some(region) = song.regions.iter().find(|region| region.id == region_id) else {
        return Vec::new();
    };
    let grid = LeadGrid::new(song);
    let markers = region_section_markers(song, region);

    // (clave de ancla, offset redondeado) -> datos de agrupación.
    struct Hit {
        item_id: String,
        anchor_key: String,
        anchor: AnchorShape,
        occurrence: usize,
        offset_quarters: f64,
        at: f64,
    }
    #[derive(Clone)]
    enum AnchorShape {
        Section(PortableSection),
        Text(String),
        Start,
    }

    let mut hits: Vec<Hit> = Vec::new();
    for entry in entries {
        let at = entry.at_seconds;
        let mut chosen = markers
            .iter()
            .rposition(|marker| marker.start_seconds <= at + 1e-9);
        // Justo antes de una marca (1/16 de negra) también es «en» ella.
        if let Some(next) = markers.get(chosen.map_or(0, |index| index + 1)) {
            if next.start_seconds > at
                && grid.musical_span(at, next.start_seconds, LeadUnit::Quarters) <= ON_MARKER_QUARTERS
            {
                chosen = Some(chosen.map_or(0, |index| index + 1));
            }
        }
        let (anchor_key, anchor, occurrence, from) = match chosen {
            Some(index) => {
                let marker = markers[index];
                match marker_section_id(marker) {
                    Some(id) => {
                        let same = markers_for_section(song, region, id);
                        let position = same
                            .iter()
                            .position(|candidate| candidate.id == marker.id)
                            .unwrap_or(0);
                        let portable = PortableSection::from(id);
                        (
                            format!("section:{:?}:{:?}", portable.kind, portable.variant),
                            AnchorShape::Section(portable),
                            position,
                            marker.start_seconds,
                        )
                    }
                    None => (
                        format!("text:{}", normalized(&marker.name)),
                        AnchorShape::Text(marker.name.clone()),
                        0,
                        marker.start_seconds,
                    ),
                }
            }
            None => ("start".to_string(), AnchorShape::Start, 0, region.start_seconds),
        };
        let distance = grid.musical_span(from, at, LeadUnit::Quarters);
        let offset_quarters = if distance <= ON_MARKER_QUARTERS { 0.0 } else { distance };
        hits.push(Hit {
            item_id: entry.item_id.clone(),
            anchor_key,
            anchor,
            occurrence,
            offset_quarters,
            at,
        });
    }

    let offset_key = |quarters: f64| (quarters * 1000.0).round() as i64;
    // Cuántas apariciones tiene cada ancla en la región (para decidir All).
    let total_of = |hit: &Hit| match &hit.anchor {
        AnchorShape::Section(section) => {
            markers_for_section(song, region, (*section).into()).len()
        }
        AnchorShape::Text(text) => markers_for_text(song, region, text).len(),
        AnchorShape::Start => 1,
    };

    // Agrupa por (elemento, ancla, offset): las apariciones que cubre.
    let mut groups: Vec<(String, String, i64, AnchorShape, f64, Vec<usize>, usize, f64)> = Vec::new();
    for hit in &hits {
        let key = offset_key(hit.offset_quarters);
        match groups
            .iter_mut()
            .find(|group| group.0 == hit.item_id && group.1 == hit.anchor_key && group.2 == key)
        {
            Some(group) => {
                if !group.5.contains(&hit.occurrence) {
                    group.5.push(hit.occurrence);
                }
            }
            None => groups.push((
                hit.item_id.clone(),
                hit.anchor_key.clone(),
                key,
                hit.anchor.clone(),
                hit.offset_quarters,
                vec![hit.occurrence],
                total_of(hit),
                hit.at,
            )),
        }
    }

    // Una regla por (ancla con ocurrencia, offset), con los elementos que la comparten.
    let mut rules: Vec<(String, i64, PlacementRule, f64)> = Vec::new();
    for (item_id, anchor_key, key, shape, offset, mut occurrences, total, first_at) in groups {
        occurrences.sort_unstable();
        let covers_all = total > 0 && occurrences.len() >= total;
        let choices: Vec<Occurrence> = if matches!(shape, AnchorShape::Text(_) | AnchorShape::Start)
            || covers_all
        {
            vec![Occurrence::All]
        } else {
            occurrences
                .iter()
                .map(|position| Occurrence::Nth { n: (*position + 1).min(u8::MAX as usize) as u8 })
                .collect()
        };
        for occurrence in choices {
            let rule_key = format!("{anchor_key}:{occurrence:?}");
            match rules.iter_mut().find(|rule| rule.0 == rule_key && rule.1 == key) {
                Some(rule) => {
                    if !rule.2.item_ids.contains(&item_id) {
                        rule.2.item_ids.push(item_id.clone());
                    }
                }
                None => {
                    let anchor = match &shape {
                        AnchorShape::Section(section) => Anchor::Section {
                            section: *section,
                            occurrence,
                        },
                        AnchorShape::Text(text) => Anchor::SectionText { text: text.clone() },
                        AnchorShape::Start => Anchor::SongStart,
                    };
                    let offset_time = if offset == 0.0 {
                        MusicalTime::zero()
                    } else {
                        MusicalTime::Quarters { count: (offset * 1e6).round() / 1e6 }
                    };
                    rules.push((
                        rule_key,
                        key,
                        PlacementRule {
                            id: new_id("rule"),
                            item_ids: vec![item_id.clone()],
                            anchor,
                            offset: offset_time,
                        },
                        first_at,
                    ));
                }
            }
        }
    }
    rules.sort_by(|left, right| left.3.total_cmp(&right.3));
    rules.into_iter().map(|rule| rule.2).collect()
}

#[cfg(test)]
#[path = "cue_library_tests.rs"]
mod tests;
