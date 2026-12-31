use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use thiserror::Error;

pub const AUTOMATION_FILE_NAME: &str = "automation.ltautomation";

#[derive(Debug, Error)]
pub enum AutomationError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutomationDocument {
    #[serde(default)]
    pub cues: Vec<AutomationCue>,
    #[serde(default)]
    pub mix_scenes: Vec<MixScene>,
    /// Whether the user has added the automation track to the timeline. The
    /// track is a synthetic UI lane (not a real song `Track`); its presence is
    /// what gives the cues meaning, so removing the track clears `cues`.
    #[serde(default)]
    pub track_present: bool,
    /// Id of the audio track the automation lane sits *after* in the timeline
    /// order. `None` = first row. Persisted by id so it survives reordering of
    /// the real tracks without index recomputation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_after_id: Option<String>,
    /// Whether the automation lane runs. Lets the user park a whole set of cues
    /// without deleting them — the same on/off a MIDI track has. Documents
    /// written before this field default to enabled.
    #[serde(default = "default_true")]
    pub track_enabled: bool,
}

fn default_true() -> bool {
    true
}

// Hand-written rather than derived: `derive(Default)` would make
// `track_enabled` false, so a brand-new document would start with its
// automation switched off.
impl Default for AutomationDocument {
    fn default() -> Self {
        Self {
            cues: Vec::new(),
            mix_scenes: Vec::new(),
            track_present: false,
            track_after_id: None,
            track_enabled: true,
        }
    }
}

pub use libretracks_core::automation::{
    AutomationAction, AutomationCue, AutomationJumpTarget, AutomationTransitionMode, SceneMode,
};

/// Scenes moved to the core with their rules (plan live-scenes, paso 01);
/// pre-plan `trackOverrides` migrate on read.
pub use libretracks_core::mix_scene::MixScene;

pub fn automation_file_path(song_dir: impl AsRef<Path>) -> PathBuf {
    song_dir.as_ref().join(AUTOMATION_FILE_NAME)
}

pub fn load_automation(song_dir: impl AsRef<Path>) -> Result<AutomationDocument, AutomationError> {
    let path = automation_file_path(song_dir);
    if !path.exists() {
        return Ok(AutomationDocument::default());
    }
    let json = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&json)?)
}

pub fn save_automation(
    song_dir: impl AsRef<Path>,
    automation: &AutomationDocument,
) -> Result<PathBuf, AutomationError> {
    let path = automation_file_path(song_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(automation)?;
    // Todo o nada, como el `.ltsession`: con `fs::write` un pendrive quitado
    // justo despues de guardar dejo este fichero en 0 bytes.
    libretracks_project::write_file_atomically(&path, json.as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::automation::AutomationTransition;
    use libretracks_core::mix_scene::{SceneRule, TrackChange, TrackSelector, VolumeChange};

    #[test]
    fn automation_document_round_trips() {
        let dir = tempfile::tempdir().expect("temp dir");
        let document = AutomationDocument {
            cues: vec![AutomationCue {
                // Plan cue-library, D7: el origen sobrevive a guardar y cargar.
                origin: Some(libretracks_core::cue_library::CueOrigin {
                    item_id: "item-1".into(),
                    pack_id: None,
                    rule_id: Some("rule-1".into()),
                }),
                lead: None,
                id: "cue_1".into(),
                name: "Jump early".into(),
                at_seconds: 42.0,
                enabled: true,
                max_runs: Some(2),
                actions: vec![
                    AutomationAction::SetTrackMute {
                        track_id: "track_voice".into(),
                        muted: true,
                    },
                    AutomationAction::Wait {
                        duration_seconds: 2.0,
                    },
                    AutomationAction::SetPad {
                        enabled: true,
                        pad_id: "organic".into(),
                        pad_key: 7,
                        volume: 0.7,
                        output: "master".into(),
                        fade_in_seconds: Some(3.0),
                        fade_out_seconds: None,
                    },
                    AutomationAction::Jump {
                        target: AutomationJumpTarget::Region {
                            region_id: "region_outro".into(),
                        },
                        transition: AutomationTransition {
                            mode: AutomationTransitionMode::FadeOut,
                            duration_seconds: Some(1.5),
                        },
                        mix_scene_id: Some("scene_soft".into()),
                    },
                ],
            }],
            mix_scenes: vec![MixScene {
                id: "scene_soft".into(),
                name: "Soft".into(),
                ramp_seconds: 1.5,
                rules: vec![SceneRule {
                    select: TrackSelector::ActiveSong,
                    except: vec![TrackSelector::NameContains {
                        words: vec!["voz".into()],
                    }],
                    change: TrackChange {
                        volume: Some(VolumeChange::RelativeDb(-12.0)),
                        ..TrackChange::default()
                    },
                }],
            }],
            track_present: true,
            track_after_id: Some("track_drums".into()),
            track_enabled: true,
        };

        save_automation(dir.path(), &document).expect("save automation");
        let loaded = load_automation(dir.path()).expect("load automation");

        assert_eq!(loaded, document);
    }

    #[test]
    fn jump_target_uses_camel_case_fields() {
        // The frontend speaks camelCase; deserialization must accept regionId /
        // markerId (not region_id) or upsert_automation_cue rejects the cue.
        let json = r#"{
            "id": "cue_1",
            "name": "Jump",
            "atSeconds": 10.0,
            "enabled": true,
            "action": {
                "type": "jump",
                "target": { "kind": "marker", "markerId": "m1" },
                "transition": { "mode": "fade_out", "durationSeconds": 1.5 },
                "mixSceneId": "s1"
            }
        }"#;
        // The legacy single `action` key migrates into a one-element `actions`.
        let cue: AutomationCue = serde_json::from_str(json).expect("camelCase cue parses");
        assert_eq!(cue.actions.len(), 1);
        let AutomationAction::Jump { target, .. } = &cue.actions[0] else {
            panic!("expected jump");
        };
        assert_eq!(
            target,
            &AutomationJumpTarget::Marker {
                marker_id: "m1".into(),
            }
        );

        // And serialization round-trips back to camelCase keys.
        let serialized = serde_json::to_string(&cue).expect("serialize");
        assert!(serialized.contains("\"markerId\""));
        assert!(serialized.contains("\"mixSceneId\""));
        assert!(!serialized.contains("marker_id"));
        assert!(!serialized.contains("mix_scene_id"));

        // Region target deserializes from regionId too.
        let region_json = r#"{ "kind": "region", "regionId": "r1" }"#;
        let region: AutomationJumpTarget =
            serde_json::from_str(region_json).expect("regionId parses");
        assert_eq!(
            region,
            AutomationJumpTarget::Region {
                region_id: "r1".into()
            }
        );
    }

    #[test]
    fn multi_action_cue_round_trips_and_helpers() {
        let json = r#"{
            "id": "c1", "name": "Job", "atSeconds": 10.0, "enabled": true,
            "actions": [
                { "type": "setTrackMute", "trackId": "t1", "muted": true },
                { "type": "wait", "durationSeconds": 2.0 },
                { "type": "applyScene", "sceneId": "s1" },
                { "type": "jump",
                  "target": { "kind": "region", "regionId": "r1" },
                  "transition": { "mode": "instant" } }
            ]
        }"#;
        let cue: AutomationCue = serde_json::from_str(json).expect("multi-action parses");
        assert_eq!(cue.actions.len(), 4);
        // Helpers: jump is last, waits sum, pre-jump timed actions carry offsets.
        assert!(cue.jump_action().is_some());
        assert_eq!(cue.pre_jump_wait_seconds(), 2.0);
        let timed = cue.timed_pre_jump_actions();
        assert_eq!(timed.len(), 2); // mute + applyScene (wait/jump excluded)
        assert_eq!(timed[0].0, 0.0); // mute at offset 0
        assert_eq!(timed[1].0, 2.0); // applyScene after the 2s wait

        // camelCase fields survive serialization.
        let serialized = serde_json::to_string(&cue).expect("serialize");
        assert!(serialized.contains("\"trackId\""));
        assert!(serialized.contains("\"durationSeconds\""));
        assert!(serialized.contains("\"sceneId\""));
    }

    #[test]
    fn timed_pre_jump_actions_accumulate_multiple_waits() {
        // mute @0, wait 1, solo @1, wait 0.5, mix @1.5, jump (effective @1.5).
        let json = r#"{
            "id": "c1", "name": "J", "atSeconds": 5.0, "enabled": true,
            "actions": [
                { "type": "setTrackMute", "trackId": "t1", "muted": true },
                { "type": "wait", "durationSeconds": 1.0 },
                { "type": "setTrackSolo", "trackId": "t1", "solo": true },
                { "type": "wait", "durationSeconds": 0.5 },
                { "type": "setTrackMix", "trackId": "t1", "volume": 0.5 },
                { "type": "jump",
                  "target": { "kind": "marker", "markerId": "m1" },
                  "transition": { "mode": "instant" } }
            ]
        }"#;
        let cue: AutomationCue = serde_json::from_str(json).expect("parses");
        assert_eq!(cue.pre_jump_wait_seconds(), 1.5);
        let timed = cue.timed_pre_jump_actions();
        assert_eq!(timed.len(), 3);
        assert_eq!(timed[0].0, 0.0); // mute
        assert_eq!(timed[1].0, 1.0); // solo after first wait
        assert_eq!(timed[2].0, 1.5); // mix after both waits
    }

    #[test]
    fn jumpless_job_has_no_jump_action() {
        let json = r#"{
            "id": "c1", "name": "MixOnly", "atSeconds": 3.0, "enabled": true,
            "actions": [
                { "type": "setTrackMute", "trackId": "t1", "muted": true },
                { "type": "applyScene", "sceneId": "s1", "rampSeconds": 2.0 }
            ]
        }"#;
        let cue: AutomationCue = serde_json::from_str(json).expect("parses");
        assert!(cue.jump_action().is_none());
        assert_eq!(cue.pre_jump_wait_seconds(), 0.0);
        // Both actions are timed (no jump/wait to exclude).
        assert_eq!(cue.timed_pre_jump_actions().len(), 2);
    }

    #[test]
    fn max_runs_round_trips_and_omits_when_none() {
        let with_limit: AutomationCue = serde_json::from_str(
            r#"{ "id":"c","name":"n","atSeconds":1.0,"enabled":true,"maxRuns":2,
                 "actions":[{ "type":"wait","durationSeconds":1.0 }] }"#,
        )
        .expect("parses maxRuns");
        assert_eq!(with_limit.max_runs, Some(2));
        assert!(serde_json::to_string(&with_limit)
            .unwrap()
            .contains("\"maxRuns\":2"));

        // Unlimited cue omits the field on serialize.
        let unlimited: AutomationCue = serde_json::from_str(
            r#"{ "id":"c","name":"n","atSeconds":1.0,"enabled":true,
                 "actions":[{ "type":"wait","durationSeconds":1.0 }] }"#,
        )
        .expect("parses no maxRuns");
        assert_eq!(unlimited.max_runs, None);
        assert!(!serde_json::to_string(&unlimited)
            .unwrap()
            .contains("maxRuns"));
    }

    #[test]
    fn ramp_seconds_round_trips_on_mix_and_scene() {
        let cue: AutomationCue = serde_json::from_str(
            r#"{ "id":"c","name":"n","atSeconds":1.0,"enabled":true,"actions":[
                 { "type":"setTrackMix","trackId":"t1","volume":0.3,"rampSeconds":1.5 },
                 { "type":"applyScene","sceneId":"s1","rampSeconds":2.0 }
               ] }"#,
        )
        .expect("parses ramps");
        match &cue.actions[0] {
            AutomationAction::SetTrackMix { ramp_seconds, .. } => {
                assert_eq!(*ramp_seconds, Some(1.5))
            }
            _ => panic!("expected mix"),
        }
        match &cue.actions[1] {
            AutomationAction::ApplyScene { ramp_seconds, .. } => {
                assert_eq!(*ramp_seconds, Some(2.0))
            }
            _ => panic!("expected applyScene"),
        }
        let json = serde_json::to_string(&cue).unwrap();
        assert!(json.contains("\"rampSeconds\":1.5"));
        assert!(json.contains("\"rampSeconds\":2.0"));
    }

    #[test]
    fn document_migrates_multiple_legacy_action_cues() {
        // A whole document written by the old single-`action` schema must load.
        let json = r#"{
            "cues": [
                { "id":"a","name":"A","atSeconds":1.0,"enabled":true,
                  "action": { "type":"jump",
                    "target": { "kind":"region","regionId":"r1" },
                    "transition": { "mode":"instant" } } },
                { "id":"b","name":"B","atSeconds":2.0,"enabled":true,
                  "action": { "type":"jump",
                    "target": { "kind":"marker","markerId":"m1" },
                    "transition": { "mode":"fade_out","durationSeconds":1.0 } } }
            ],
            "mixScenes": [],
            "trackPresent": true
        }"#;
        let doc: AutomationDocument = serde_json::from_str(json).expect("legacy doc loads");
        assert_eq!(doc.cues.len(), 2);
        assert_eq!(doc.cues[0].actions.len(), 1);
        assert_eq!(doc.cues[1].actions.len(), 1);
        assert!(doc.cues[0].jump_action().is_some());
        assert!(doc.track_present);
    }

    #[test]
    fn click_and_guide_actions_keep_only_the_fields_they_change() {
        let cue: AutomationCue = serde_json::from_str(
            r#"{ "id":"c","name":"n","atSeconds":1.0,"enabled":true,"actions":[
                 { "type":"setMetronome","enabled":false,"accentPreset":2,"subdivision":null },
                 { "type":"setVoiceGuide","language":"en","countStyle":"halfThenFull" }
               ] }"#,
        )
        .expect("parses click and guide actions");
        assert_eq!(
            cue.actions[0],
            AutomationAction::SetMetronome {
                enabled: Some(false),
                accent_enabled: None,
                accent_preset: Some(2),
                beat_preset: None,
                subdivision: None,
                subdivision_preset: None,
                output: None,
            }
        );
        assert_eq!(
            cue.actions[1],
            AutomationAction::SetVoiceGuide {
                enabled: None,
                language: Some("en".into()),
                output: None,
                lead_bars: None,
                count_in_enabled: None,
                count_style: Some(libretracks_core::VoiceGuideCountStyle::HalfThenFull),
            }
        );

        // Unchanged settings are left out of the file, not written as null.
        let json = serde_json::to_string(&cue).unwrap();
        assert!(json.contains("\"accentPreset\":2"));
        assert!(json.contains("\"countStyle\":\"halfThenFull\""));
        assert!(!json.contains("beatPreset"));
        assert!(!json.contains("null"));
    }

    #[test]
    fn missing_automation_file_loads_empty_document() {
        let dir = tempfile::tempdir().expect("temp dir");
        let loaded = load_automation(dir.path()).expect("load missing automation");

        assert_eq!(loaded, AutomationDocument::default());
    }

    /// Before this, one action of a newer version made the whole session
    /// refuse to open.
    #[test]
    fn a_file_with_a_newer_action_loads_and_keeps_it_when_saved() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cue: AutomationCue = serde_json::from_str(
            r#"{"id":"c","name":"c","atSeconds":1.0,"enabled":true,
                "actions":[{"type":"fromTheFuture","bars":4}]}"#,
        )
        .expect("parses");
        let mut document = AutomationDocument::default();
        document.cues.push(cue);
        save_automation(dir.path(), &document).expect("save");
        let loaded = load_automation(dir.path()).expect("load");
        assert_eq!(loaded, document);
        save_automation(dir.path(), &loaded).expect("save again");
        let json = std::fs::read_to_string(automation_file_path(dir.path())).expect("read");
        assert!(json.contains("fromTheFuture") && json.contains("\"bars\": 4"), "{json}");
    }
}
