//! Automatizaciones: el modelo de una cue (instante, acciones y saltos).
//!
//! Vive en el core —no en el crate de escritorio, donde se carga y se ejecuta—
//! porque la instantánea del original de un arreglo (`SongStructure`) guarda
//! las cues de la canción junto a sus clips y marcas.

use serde::{Deserialize, Serialize};

use crate::track_eq::TrackEq;

fn default_true() -> bool {
    true
}

/// What a cue does with a mix scene. Every mode latches: a scene a cue
/// applied can be released later by another cue, a button or MIDI.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum SceneMode {
    #[default]
    Apply,
    Toggle,
    Restore,
}

impl SceneMode {
    pub fn is_apply(&self) -> bool {
        *self == SceneMode::Apply
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            SceneMode::Apply => "apply",
            SceneMode::Toggle => "toggle",
            SceneMode::Restore => "restore",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "apply" => Some(SceneMode::Apply),
            "toggle" => Some(SceneMode::Toggle),
            "restore" => Some(SceneMode::Restore),
            _ => None,
        }
    }
}

/// A cue is a "job": an ordered list of actions executed in sequence when the
/// playhead reaches `at_seconds`. A jump, if present, must be the last action
/// (it's scheduled sample-exact in the native engine as the culmination).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutomationCue {
    pub id: String,
    pub name: String,
    pub at_seconds: f64,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Max times this cue fires per playback session. `None` = unlimited. Used to
    /// break loops (e.g. "jump back to the chorus, but only twice"). The run
    /// count itself is session state, not persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runs: Option<u32>,
    /// Ordered actions. The legacy single `action` key is aliased here and the
    /// custom deserializer accepts either a single action object or an array,
    /// so existing automation.ltautomation files migrate transparently.
    #[serde(default, alias = "action", deserialize_with = "deserialize_actions")]
    pub actions: Vec<AutomationAction>,
    /// Fire this long BEFORE the section at `at_seconds` really starts. Moves
    /// the cue's actions, never its jump (which stays on the bar). See
    /// [`crate::lead_time`]. `None` = fire on the anchor, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<crate::lead_time::LeadTime>,
    /// De qué elemento de la biblioteca de cues salió (D7). Editarlo a mano
    /// lo borra: pasa a ser de la persona y reaplicar nunca lo pisa.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<crate::cue_library::CueOrigin>,
}

/// Deserialize `actions: [...]` (new) or legacy `action: {...}` (single).
/// Implemented over an untagged helper so both shapes round-trip into a Vec.
fn deserialize_actions<'de, D>(deserializer: D) -> Result<Vec<AutomationAction>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // The cue struct already routes the `actions` key here; legacy files carry
    // `action` instead, handled by a flattened alias in a wrapper. Simplest
    // robust approach: accept either a sequence or a single action object.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        Many(Vec<AutomationAction>),
        One(AutomationAction),
    }

    match OneOrMany::deserialize(deserializer)? {
        OneOrMany::Many(actions) => Ok(actions),
        OneOrMany::One(action) => Ok(vec![action]),
    }
}

/// What an [`AutomationAction::Unknown`] accepts: an object with a `type`.
fn deserialize_unknown_action<'de, D>(deserializer: D) -> Result<serde_json::Value, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(deserializer)?;
    if raw.get("type").is_some_and(serde_json::Value::is_string) {
        Ok(raw)
    } else {
        Err(serde::de::Error::custom("an automation action needs a type"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AutomationAction {
    Jump {
        target: AutomationJumpTarget,
        #[serde(default)]
        transition: AutomationTransition,
        #[serde(
            rename = "mixSceneId",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        mix_scene_id: Option<String>,
    },
    SetTrackMute {
        #[serde(rename = "trackId")]
        track_id: String,
        muted: bool,
    },
    SetTrackSolo {
        #[serde(rename = "trackId")]
        track_id: String,
        solo: bool,
    },
    SetTrackMix {
        #[serde(rename = "trackId")]
        track_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        volume: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pan: Option<f64>,
        #[serde(
            rename = "rampSeconds",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        ramp_seconds: Option<f64>,
    },
    /// Pone el EQ entero de una pista (plan track-eq-2, E4). `eq: None` lo
    /// quita. Con `rampSeconds` el motor recorre el cambio en ese tiempo (una
    /// sola orden); si cambia el tipo de una banda, esa banda se funde.
    SetTrackEq {
        #[serde(rename = "trackId")]
        track_id: String,
        #[serde(default)]
        eq: Option<TrackEq>,
        #[serde(
            rename = "rampSeconds",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        ramp_seconds: Option<f64>,
    },
    /// Enciende o apaga el EQ de una pista (bypass), con el fundido corto.
    SetTrackEqEnabled {
        #[serde(rename = "trackId")]
        track_id: String,
        enabled: bool,
    },
    /// Move the volume of the song the cue sits in: the same value as the
    /// song's own fader, over its tracks (never the click, guide or pads).
    /// It names no region on purpose, so the cue keeps working when it is
    /// copied to another song, saved to the cue library or its song is
    /// renamed, split or reordered.
    SetSongVolume {
        /// Linear gain, 1.0 = 0 dB.
        volume: f64,
        #[serde(
            rename = "rampSeconds",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        ramp_seconds: Option<f64>,
    },
    ApplyScene {
        #[serde(rename = "sceneId")]
        scene_id: String,
        /// Ramp the scene's volume/pan changes over this many seconds when
        /// applied (None / 0 = instant).
        #[serde(
            rename = "rampSeconds",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        ramp_seconds: Option<f64>,
        /// Engage, toggle or release the scene (plan live-scenes, paso 02).
        /// Cues written before it have no mode and apply.
        #[serde(default, skip_serializing_if = "SceneMode::is_apply")]
        mode: SceneMode,
    },
    SetPad {
        enabled: bool,
        #[serde(rename = "padId")]
        pad_id: String,
        #[serde(rename = "padKey")]
        pad_key: i32,
        volume: f64,
        output: String,
        /// Soft-entrance duration in seconds when this cue turns the pad on.
        /// 0 / absent = the pad enters at its normal (near-instant) speed.
        #[serde(
            rename = "fadeInSeconds",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        fade_in_seconds: Option<f64>,
        /// Soft-exit duration in seconds when this cue turns the pad off (or
        /// swaps its key/pack). 0 / absent = the fast performance swap.
        #[serde(
            rename = "fadeOutSeconds",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        fade_out_seconds: Option<f64>,
    },
    /// Change the click's settings from a cue. Every field is optional: `None`
    /// leaves that setting as it is, so a cue can just switch the click off
    /// without also pinning its sounds. Volumes and pitches are deliberately
    /// not here — those are mixed by ear, not scripted per song.
    SetMetronome {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(
            rename = "accentEnabled",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        accent_enabled: Option<bool>,
        /// Index into the metronome sound presets.
        #[serde(
            rename = "accentPreset",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        accent_preset: Option<i32>,
        #[serde(
            rename = "beatPreset",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        beat_preset: Option<i32>,
        /// 1 = off, 2 = eighths, 3 = triplets, 4 = sixteenths.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subdivision: Option<i32>,
        #[serde(
            rename = "subdivisionPreset",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        subdivision_preset: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    /// Change the voice guide's settings from a cue. Same `None` = unchanged
    /// rule as [`AutomationAction::SetMetronome`]; the volume stays out.
    SetVoiceGuide {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        /// Voice bank language ("es", "en").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(rename = "leadBars", default, skip_serializing_if = "Option::is_none")]
        lead_bars: Option<i32>,
        #[serde(
            rename = "countInEnabled",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        count_in_enabled: Option<bool>,
        /// The global count style. A song that overrides it
        /// (`SongRegion.voice_guide_count_style`) still wins.
        #[serde(
            rename = "countStyle",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        count_style: Option<crate::VoiceGuideCountStyle>,
    },
    /// Start the vamp by itself: the section the cue sits in, or `bars` bars
    /// from the cue's bar. It only ever turns the vamp ON (the playhead crosses
    /// the cue again on every pass); leaving it is up to the person playing.
    StartVamp {
        /// `None` = the whole section.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bars: Option<u32>,
    },
    Wait {
        #[serde(rename = "durationSeconds")]
        duration_seconds: f64,
    },
    /// An action this version cannot read, usually from a newer one: the
    /// session still opens, the action does nothing, and it is written back
    /// exactly as it came so that saving does not lose it.
    #[serde(untagged, deserialize_with = "deserialize_unknown_action")]
    Unknown(serde_json::Value),
}

impl AutomationAction {
    /// La pista a la que apunta la acción, si apunta a una. Es lo que remapean
    /// los sitios que cambian ids de pista (paquetes, partir canción,
    /// plantillas): una variante nueva con pista entra aquí y no se olvida.
    pub fn track_id_mut(&mut self) -> Option<&mut String> {
        match self {
            AutomationAction::SetTrackMute { track_id, .. }
            | AutomationAction::SetTrackSolo { track_id, .. }
            | AutomationAction::SetTrackMix { track_id, .. }
            | AutomationAction::SetTrackEq { track_id, .. }
            | AutomationAction::SetTrackEqEnabled { track_id, .. } => Some(track_id),
            _ => None,
        }
    }

    pub fn is_jump(&self) -> bool {
        matches!(self, AutomationAction::Jump { .. })
    }

    /// Wait duration in seconds for `Wait` actions, else 0.
    pub fn wait_seconds(&self) -> f64 {
        match self {
            AutomationAction::Wait { duration_seconds } => duration_seconds.max(0.0),
            _ => 0.0,
        }
    }
}

impl AutomationCue {
    /// Whether one of the actions starts the vamp.
    pub fn starts_vamp(&self) -> bool {
        self.actions
            .iter()
            .any(|action| matches!(action, AutomationAction::StartVamp { .. }))
    }

    /// The lead the cue really runs with. A cue that starts the vamp has none:
    /// ahead of its section it would loop the previous one.
    pub fn effective_lead(&self) -> Option<&crate::lead_time::LeadTime> {
        self.lead.as_ref().filter(|_| !self.starts_vamp())
    }

    /// The job's terminal jump action, if any. By invariant (validated) a jump
    /// is the last action and there is at most one.
    pub fn jump_action(&self) -> Option<&AutomationAction> {
        self.actions.last().filter(|action| action.is_jump())
    }

    /// Total wait time before the jump (= sum of all waits, since the jump is
    /// last). The jump's effective trigger is `at_seconds + this`.
    pub fn pre_jump_wait_seconds(&self) -> f64 {
        self.actions
            .iter()
            .map(|action| action.wait_seconds())
            .sum()
    }

    /// Non-jump actions paired with their effective offset from `at_seconds`
    /// (running sum of preceding waits). Used to fire mix actions on time.
    pub fn timed_pre_jump_actions(&self) -> Vec<(f64, AutomationAction)> {
        let mut offset = 0.0;
        let mut out = Vec::new();
        for action in &self.actions {
            match action {
                AutomationAction::Wait { duration_seconds } => {
                    offset += duration_seconds.max(0.0);
                }
                AutomationAction::Jump { .. } => {}
                other => out.push((offset, other.clone())),
            }
        }
        out
    }
}

// NOTE: for internally-tagged enums, serde's `rename_all` renames the variant
// TAGS but NOT the fields inside struct variants — so the fields must be renamed
// per-field to match the camelCase the frontend sends. Without these explicit
// renames `markerId` failed to deserialize ("missing field marker_id").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AutomationJumpTarget {
    Marker {
        #[serde(rename = "markerId")]
        marker_id: String,
    },
    Region {
        #[serde(rename = "regionId")]
        region_id: String,
    },
    Frame {
        seconds: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTransition {
    #[serde(default)]
    pub mode: AutomationTransitionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
}

impl Default for AutomationTransition {
    fn default() -> Self {
        Self {
            mode: AutomationTransitionMode::Instant,
            duration_seconds: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AutomationTransitionMode {
    #[default]
    Instant,
    FadeOut,
}

#[cfg(test)]
mod track_eq_action_tests {
    //! Plan track-eq-2, paso 04: las acciones de EQ de las cues.
    use super::*;

    #[test]
    fn eq_actions_are_camel_case_and_round_trip() {
        let mut eq = TrackEq::default();
        eq.bands[2].gain_db = 4.0;
        let action = AutomationAction::SetTrackEq {
            track_id: "t1".into(),
            eq: Some(eq.clone()),
            ramp_seconds: Some(2.5),
        };
        let json = serde_json::to_value(&action).unwrap();
        assert_eq!(json["type"], "setTrackEq");
        assert_eq!(json["trackId"], "t1");
        assert_eq!(json["rampSeconds"], 2.5);
        assert_eq!(json["eq"]["bands"][2]["gainDb"], 4.0);
        assert_eq!(serde_json::from_value::<AutomationAction>(json).unwrap(), action);

        let removal: AutomationAction =
            serde_json::from_str(r#"{"type":"setTrackEq","trackId":"t1","eq":null}"#).unwrap();
        assert_eq!(
            removal,
            AutomationAction::SetTrackEq { track_id: "t1".into(), eq: None, ramp_seconds: None }
        );

        let toggle = AutomationAction::SetTrackEqEnabled { track_id: "t2".into(), enabled: false };
        let json = serde_json::to_value(&toggle).unwrap();
        assert_eq!(json, serde_json::json!({"type": "setTrackEqEnabled", "trackId": "t2", "enabled": false}));
        assert_eq!(serde_json::from_value::<AutomationAction>(json).unwrap(), toggle);
    }

    #[test]
    fn every_action_with_a_track_exposes_it_for_remapping() {
        let mut actions = vec![
            AutomationAction::SetTrackMute { track_id: "a".into(), muted: true },
            AutomationAction::SetTrackSolo { track_id: "a".into(), solo: true },
            AutomationAction::SetTrackMix { track_id: "a".into(), volume: None, pan: None, ramp_seconds: None },
            AutomationAction::SetTrackEq { track_id: "a".into(), eq: None, ramp_seconds: None },
            AutomationAction::SetTrackEqEnabled { track_id: "a".into(), enabled: true },
        ];
        for action in &mut actions {
            *action.track_id_mut().expect("has a track") = "b".into();
            assert_eq!(action.track_id_mut().map(|id| id.as_str()), Some("b"));
        }
        let mut wait = AutomationAction::Wait { duration_seconds: 1.0 };
        assert!(wait.track_id_mut().is_none());
    }
}

#[cfg(test)]
mod unknown_action_tests {
    use super::*;

    const CUE: &str = r#"{"id":"c","name":"c","atSeconds":1.0,"enabled":true,"actions":[
        {"type":"fromTheFuture","trackId":"t","deep":{"n":[1,2]}},
        {"type":"applyScene","sceneId":"s","mode":"newMode"},
        {"type":"wait","durationSeconds":1.0}]}"#;

    #[test]
    fn a_newer_action_loads_does_nothing_and_is_saved_untouched() {
        let cue: AutomationCue = serde_json::from_str(CUE).expect("opens");
        assert!(matches!(cue.actions[0], AutomationAction::Unknown(_)));
        assert!(matches!(cue.actions[1], AutomationAction::Unknown(_)));
        assert_eq!(cue.actions[2], AutomationAction::Wait { duration_seconds: 1.0 });
        let saved: serde_json::Value = serde_json::to_value(&cue).unwrap();
        let original: serde_json::Value = serde_json::from_str(CUE).unwrap();
        assert_eq!(saved["actions"], original["actions"]);
    }

    #[test]
    fn something_that_is_not_an_action_is_still_an_error() {
        for actions in [r#"[{"durationSeconds":1.0}]"#, "3"] {
            let json = format!(r#"{{"id":"c","name":"c","atSeconds":1.0,"actions":{actions}}}"#);
            assert!(serde_json::from_str::<AutomationCue>(&json).is_err(), "{actions}");
        }
    }
}
