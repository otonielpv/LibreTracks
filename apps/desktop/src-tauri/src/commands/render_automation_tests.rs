use super::*;

use crate::audio::automation::AutomationDocument;

/// Two songs: "a" (0-20 s) with a chorus marker at 8 s, "b" (20-30 s).
fn song() -> Song {
    serde_json::from_value(serde_json::json!({
        "id": "session", "title": "Set", "durationSeconds": 30.0,
        "regions": [
            {"id": "a", "name": "A", "startSeconds": 0.0, "endSeconds": 20.0},
            {"id": "b", "name": "B", "startSeconds": 20.0, "endSeconds": 30.0}
        ],
        "tracks": [
            {"id": "drums", "name": "Drums", "kind": "audio", "parentTrackId": null,
             "volume": 0.8, "pan": 0.0, "muted": false, "solo": false},
            {"id": "keys", "name": "Keys", "kind": "audio", "parentTrackId": null,
             "volume": 1.0, "pan": 0.0, "muted": true, "solo": false}
        ],
        "clips": [],
        "sectionMarkers": [
            {"id": "chorus", "name": "Chorus", "startSeconds": 8.0, "digit": null}
        ]
    }))
    .unwrap()
}

fn document(cues: serde_json::Value) -> AutomationDocument {
    serde_json::from_value(serde_json::json!({
        "cues": cues,
        "mixScenes": [{
            "id": "quiet", "name": "Quiet", "rampSeconds": 0.0,
            "rules": [{"select": {"type": "track", "trackId": "drums"},
                       "change": {"volume": {"type": "absolute", "value": 0.2}}}]
        }],
        "trackPresent": true
    }))
    .unwrap()
}

fn plan(cues: serde_json::Value, region_id: &str) -> Option<RenderAutomation> {
    let song = song();
    let automation = document(cues);
    let settings = AppSettings::default();
    plan_render_automation(&AutomationPlanInputs {
        song: &song,
        automation: &automation,
        region_id,
        settings: &settings,
        pads_dir: "pads".into(),
    })
}

fn segments(plan: &RenderAutomation) -> Vec<(f64, f64)> {
    plan.segments.iter().map(|segment| (segment.start_seconds, segment.end_seconds)).collect()
}

fn keys(keys: &[RenderKey]) -> Vec<(f64, f32)> {
    keys.iter().map(|key| (key.seconds, key.value)).collect()
}

fn track<'a>(plan: &'a RenderAutomation, id: &str) -> &'a RenderTrackAutomation {
    plan.tracks.iter().find(|track| track.track_id == id).expect("track has keys")
}

#[test]
fn no_cues_in_the_song_means_no_plan() {
    let cues = serde_json::json!([
        {"id": "c", "name": "B mute", "atSeconds": 22.0,
         "actions": [{"type": "setTrackMute", "trackId": "drums", "muted": true}]}
    ]);
    assert!(plan(cues.clone(), "a").is_none());
    assert!(plan(cues, "b").is_some());
}

#[test]
fn disabled_lane_or_cue_plans_nothing() {
    let song = song();
    let mut automation = document(serde_json::json!([
        {"id": "c", "name": "Mute", "atSeconds": 2.0,
         "actions": [{"type": "setTrackMute", "trackId": "drums", "muted": true}]}
    ]));
    automation.track_enabled = false;
    let settings = AppSettings::default();
    let inputs = AutomationPlanInputs {
        song: &song,
        automation: &automation,
        region_id: "a",
        settings: &settings,
        pads_dir: String::new(),
    };
    assert!(plan_render_automation(&inputs).is_none());
}

#[test]
fn a_jump_back_with_no_limit_plays_the_section_twice_then_goes_on() {
    let plan = plan(
        serde_json::json!([
            {"id": "loop", "name": "Again", "atSeconds": 14.0,
             "actions": [{"type": "jump", "target": {"kind": "marker", "markerId": "chorus"}}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(segments(&plan), vec![(0.0, 14.0), (8.0, 20.0)]);
    // A short declick around the cut, on the tracks only.
    assert_eq!(
        keys(&plan.master_gain),
        vec![(0.0, 1.0), (14.0 - JUMP_DECLICK_SECONDS, 1.0), (14.0, 0.0), (14.0, 0.0),
             (14.0 + JUMP_DECLICK_SECONDS, 1.0)]
    );
}

#[test]
fn max_runs_limits_the_loop() {
    let plan = plan(
        serde_json::json!([
            {"id": "loop", "name": "x3", "atSeconds": 14.0, "maxRuns": 2,
             "actions": [{"type": "jump", "target": {"kind": "marker", "markerId": "chorus"},
                          "transition": {"mode": "fade_out", "durationSeconds": 1.0}}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(segments(&plan), vec![(0.0, 14.0), (8.0, 14.0), (8.0, 20.0)]);
    // The fade-out ends on each cut and the fade-in starts there.
    let master = keys(&plan.master_gain);
    assert!(master.contains(&(13.0, 1.0)) && master.contains(&(14.0, 0.0)));
    assert!(master.contains(&(19.0, 1.0)) && master.contains(&(20.0, 0.0)));
    assert!(master.contains(&(21.0, 1.0)));
}

#[test]
fn a_jump_out_of_the_song_is_ignored() {
    let plan = plan(
        serde_json::json!([
            {"id": "next", "name": "Next song", "atSeconds": 18.0,
             "actions": [{"type": "jump", "target": {"kind": "region", "regionId": "b"}}]},
            {"id": "m", "name": "Mute", "atSeconds": 19.0,
             "actions": [{"type": "setTrackMute", "trackId": "drums", "muted": true}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(segments(&plan), vec![(0.0, 20.0)]);
    assert_eq!(keys(&track(&plan, "drums").mute), vec![(0.0, 0.0), (19.0, 1.0)]);
}

#[test]
fn mix_changes_follow_the_output_timeline_across_a_jump() {
    let plan = plan(
        serde_json::json!([
            {"id": "down", "name": "Down", "atSeconds": 10.0,
             "actions": [{"type": "setTrackMix", "trackId": "drums", "volume": 0.4,
                          "rampSeconds": 2.0}]},
            {"id": "loop", "name": "Again", "atSeconds": 14.0, "maxRuns": 1,
             "actions": [{"type": "jump", "target": {"kind": "marker", "markerId": "chorus"}}]}
        ]),
        "a",
    )
    .unwrap();
    // First pass ramps at 10 s; the second pass (output 14 s = source 8 s)
    // fires the cue again at source 10 s = output 16 s, from where it is.
    assert_eq!(
        keys(&track(&plan, "drums").gain),
        vec![(0.0, 0.8), (10.0, 0.8), (12.0, 0.4), (16.0, 0.4), (18.0, 0.4)]
    );
}

#[test]
fn a_new_change_cuts_a_ramp_where_it_is() {
    let plan = plan(
        serde_json::json!([
            {"id": "down", "name": "Down", "atSeconds": 10.0,
             "actions": [{"type": "setTrackMix", "trackId": "drums", "volume": 0.0,
                          "rampSeconds": 4.0}]},
            {"id": "up", "name": "Up", "atSeconds": 12.0,
             "actions": [{"type": "setTrackMix", "trackId": "drums", "volume": 1.0}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(
        keys(&track(&plan, "drums").gain),
        vec![(0.0, 0.8), (10.0, 0.8), (12.0, 0.4), (12.0, 1.0)]
    );
}

#[test]
fn waits_delay_the_actions_and_the_jump() {
    let plan = plan(
        serde_json::json!([
            {"id": "c", "name": "Out", "atSeconds": 4.0, "maxRuns": 1, "actions": [
                {"type": "setTrackMute", "trackId": "drums", "muted": true},
                {"type": "wait", "durationSeconds": 2.0},
                {"type": "setTrackMute", "trackId": "drums", "muted": false},
                {"type": "wait", "durationSeconds": 1.0},
                {"type": "jump", "target": {"kind": "frame", "seconds": 1.0}}
            ]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(segments(&plan), vec![(0.0, 7.0), (1.0, 20.0)]);
    assert_eq!(
        keys(&track(&plan, "drums").mute),
        // First pass at 4 and 6; the cue is spent on the second pass.
        vec![(0.0, 0.0), (4.0, 1.0), (6.0, 0.0)]
    );
}

#[test]
fn untouched_tracks_get_no_keys_and_solo_brings_every_track_in() {
    let plan = plan(
        serde_json::json!([
            {"id": "s", "name": "Solo drums", "atSeconds": 5.0,
             "actions": [{"type": "setTrackSolo", "trackId": "drums", "solo": true}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(keys(&track(&plan, "drums").solo), vec![(0.0, 0.0), (5.0, 1.0)]);
    let keys_track = track(&plan, "keys");
    assert_eq!(keys(&keys_track.solo), vec![(0.0, 0.0)]);
    // Keys is muted in the model but no cue touches its mute: still ignored.
    assert!(keys_track.mute.is_empty());
    assert!(keys_track.gain.is_empty());
}

#[test]
fn scenes_engage_and_restore() {
    let plan = plan(
        serde_json::json!([
            {"id": "on", "name": "Quiet", "atSeconds": 3.0,
             "actions": [{"type": "applyScene", "sceneId": "quiet", "rampSeconds": 1.0}]},
            {"id": "off", "name": "Back", "atSeconds": 6.0,
             "actions": [{"type": "applyScene", "sceneId": "quiet", "mode": "restore"}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(
        keys(&track(&plan, "drums").gain),
        vec![(0.0, 0.8), (3.0, 0.8), (4.0, 0.2), (6.0, 0.2), (6.0, 0.8)]
    );
}

#[test]
fn click_guide_and_pad_changes_land_on_the_output_timeline() {
    let plan = plan(
        serde_json::json!([
            {"id": "c", "name": "Intro", "atSeconds": 2.0, "actions": [
                {"type": "setMetronome", "enabled": false},
                {"type": "setVoiceGuide", "language": "en"},
                {"type": "setPad", "enabled": true, "padId": "warm", "padKey": 14,
                 "volume": 0.5, "output": "monitor", "fadeInSeconds": 3.0}
            ]},
            {"id": "c2", "name": "Click back", "atSeconds": 9.0,
             "actions": [{"type": "setMetronome", "subdivision": 2}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(plan.metronome.len(), 2);
    assert_eq!((plan.metronome[0].seconds, plan.metronome[0].enabled), (2.0, false));
    // No `enabled` in the cue: the click stays as the last cue left it.
    assert_eq!((plan.metronome[1].seconds, plan.metronome[1].enabled), (9.0, false));
    assert_eq!(plan.metronome[1].config.subdivision, 2);
    assert_eq!(plan.voice_guide[0].lang, "en");
    assert!(plan.voice_guide[0].enabled);
    assert_eq!(plan.pad[0].key, 11);
    assert_eq!(plan.pad[0].fade_in_seconds, 3.0);
    // No fade-out of its own: the key change takes the pad's general crossfade.
    assert_eq!(plan.pad[0].crossfade_seconds, 2.0);
    assert_eq!(plan.pads_dir, "pads");
}

#[test]
fn a_jump_scene_applies_on_landing() {
    let plan = plan(
        serde_json::json!([
            {"id": "loop", "name": "Again", "atSeconds": 14.0, "maxRuns": 1,
             "actions": [{"type": "jump", "target": {"kind": "marker", "markerId": "chorus"},
                          "mixSceneId": "quiet"}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(keys(&track(&plan, "drums").gain), vec![(0.0, 0.8), (14.0, 0.8), (14.0, 0.2)]);
}

#[test]
fn a_cue_with_lead_fires_its_actions_ahead_of_its_anchor() {
    let plan = plan(
        serde_json::json!([
            {"id": "c", "name": "Mute", "atSeconds": 8.0,
             "lead": {"unit": "seconds", "seconds": 1.5},
             "actions": [{"type": "setTrackMute", "trackId": "drums", "muted": true}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(keys(&track(&plan, "drums").mute), vec![(0.0, 0.0), (6.5, 1.0)]);
}

#[test]
fn a_cue_jump_pre_fires_the_landing_cue_and_holds_back_the_skipped_one() {
    // Jump at 6 s to 14 s. The cue on 8 s (skipped) must not fire; the one on
    // 14 s (landing) fires 1 s before the jump and not again after it.
    let plan = plan(
        serde_json::json!([
            {"id": "skip", "name": "Skipped", "atSeconds": 8.0,
             "lead": {"unit": "seconds", "seconds": 1.0},
             "actions": [{"type": "setTrackMute", "trackId": "keys", "muted": false}]},
            {"id": "land", "name": "Landing", "atSeconds": 14.0,
             "lead": {"unit": "seconds", "seconds": 1.0},
             "actions": [{"type": "setTrackMute", "trackId": "drums", "muted": true}]},
            {"id": "go", "name": "Go", "atSeconds": 6.0, "maxRuns": 1,
             "actions": [{"type": "jump", "target": {"kind": "frame", "seconds": 14.0}}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(segments(&plan), vec![(0.0, 6.0), (14.0, 20.0)]);
    assert_eq!(keys(&track(&plan, "drums").mute), vec![(0.0, 0.0), (5.0, 1.0)]);
    assert!(plan.tracks.iter().all(|track| track.track_id != "keys"));
}

#[test]
fn pre_fired_actions_past_the_cut_continue_after_the_landing() {
    // Lead 1 s, but the action waits 2 s: half of it goes before the jump at
    // 6 s, the unmute lands 1 s after the landing (output 6 + 1 = 7).
    let plan = plan(
        serde_json::json!([
            {"id": "land", "name": "Landing", "atSeconds": 14.0,
             "lead": {"unit": "seconds", "seconds": 1.0}, "actions": [
                {"type": "setTrackMute", "trackId": "drums", "muted": true},
                {"type": "wait", "durationSeconds": 2.0},
                {"type": "setTrackMute", "trackId": "drums", "muted": false}
             ]},
            {"id": "go", "name": "Go", "atSeconds": 6.0, "maxRuns": 1,
             "actions": [{"type": "jump", "target": {"kind": "frame", "seconds": 14.0}}]}
        ]),
        "a",
    )
    .unwrap();
    assert_eq!(
        keys(&track(&plan, "drums").mute),
        vec![(0.0, 0.0), (5.0, 1.0), (7.0, 0.0)]
    );
}

// --- Plan track-eq-2, paso 04: cues y escenas de EQ en el render ------------

#[test]
fn an_eq_cue_reaches_the_render_as_one_change_with_its_ramp() {
    let plan = plan(
        serde_json::json!([
            {"id": "eq", "name": "EQ", "atSeconds": 5.0,
             "actions": [{"type": "setTrackEq", "trackId": "drums", "rampSeconds": 2.0,
                          "eq": {"enabled": true, "bands": [
                              {"enabled": true, "kind": "peak", "frequencyHz": 1000.0,
                               "gainDb": 30.0, "q": 1.0, "slope": 12}]}}]},
            {"id": "off", "name": "Off", "atSeconds": 9.0,
             "actions": [{"type": "setTrackEqEnabled", "trackId": "drums", "enabled": false}]}
        ]),
        "a",
    )
    .unwrap();
    let eq = &track(&plan, "drums").eq;
    assert_eq!(eq.len(), 2);
    assert_eq!((eq[0].seconds, eq[0].smoothing_seconds), (5.0, 2.0));
    // Llega recortado, como cualquier EQ que va al motor.
    assert_eq!(eq[0].eq.as_ref().unwrap()["bands"][0]["gainDb"], 18.0);
    assert_eq!((eq[1].seconds, eq[1].smoothing_seconds), (9.0, 0.0));
    assert_eq!(eq[1].eq.as_ref().unwrap()["enabled"], false);
    // Sin cambios de ganancia: esa pista no gana claves de mezcla.
    assert!(track(&plan, "drums").gain.is_empty());
}

#[test]
fn an_eq_scene_changes_the_render_eq_at_once_and_releasing_restores_it() {
    let song = song();
    let automation: AutomationDocument = serde_json::from_value(serde_json::json!({
        "cues": [
            {"id": "on", "name": "On", "atSeconds": 4.0,
             "actions": [{"type": "applyScene", "sceneId": "eq", "mode": "apply"}]},
            {"id": "off", "name": "Off", "atSeconds": 8.0,
             "actions": [{"type": "applyScene", "sceneId": "eq", "mode": "restore"}]}
        ],
        "mixScenes": [{
            "id": "eq", "name": "EQ", "rampSeconds": 1.0,
            "rules": [{"select": {"type": "track", "trackId": "keys"},
                       "change": {"eq": {"enabled": true}}}]
        }],
        "trackPresent": true
    }))
    .unwrap();
    let settings = AppSettings::default();
    let plan = plan_render_automation(&AutomationPlanInputs {
        song: &song,
        automation: &automation,
        region_id: "a",
        settings: &settings,
        pads_dir: "pads".into(),
    })
    .unwrap();
    let eq = &track(&plan, "keys").eq;
    assert_eq!(eq.len(), 2, "{eq:?}");
    assert_eq!((eq[0].seconds, eq[0].smoothing_seconds), (4.0, 0.0), "sin rampa de escena");
    assert_eq!(eq[0].eq.as_ref().unwrap()["enabled"], true);
    assert_eq!(eq[1].seconds, 8.0);
    assert_eq!(eq[1].eq, None, "al soltarla vuelve a no tener EQ");
}

#[test]
fn renders_without_eq_cues_carry_no_eq_changes() {
    let plan = plan(
        serde_json::json!([
            {"id": "c", "name": "Mute", "atSeconds": 2.0,
             "actions": [{"type": "setTrackMute", "trackId": "drums", "muted": true}]}
        ]),
        "a",
    )
    .unwrap();
    assert!(plan.tracks.iter().all(|track| track.eq.is_empty()));
    let json = serde_json::to_value(&plan).unwrap();
    assert!(json["tracks"][0].get("eq").is_none(), "sin cambios, la clave no viaja");
}

#[test]
fn a_song_volume_cue_becomes_the_song_envelope_from_its_own_fader() {
    let mut song = song();
    song.regions[0].master.gain = 0.5;
    let automation = document(serde_json::json!([
        {"id": "down", "name": "Down", "atSeconds": 4.0,
         "actions": [{"type": "setSongVolume", "volume": 0.25, "rampSeconds": 2.0}]},
        {"id": "up", "name": "Up", "atSeconds": 10.0,
         "actions": [{"type": "setSongVolume", "volume": 1.0}]},
        {"id": "other", "name": "Other song", "atSeconds": 22.0,
         "actions": [{"type": "setSongVolume", "volume": 0.0}]}
    ]));
    let settings = AppSettings::default();
    let plan = plan_render_automation(&AutomationPlanInputs {
        song: &song,
        automation: &automation,
        region_id: "a",
        settings: &settings,
        pads_dir: "pads".into(),
    })
    .unwrap();
    let at = |seconds: f64| linear_value_at(&plan.song_gain, seconds, 9.0);
    assert_eq!(at(0.0), 0.5, "starts at the song's own volume");
    assert_eq!(at(3.9), 0.5);
    assert!((at(5.0) - 0.375).abs() < 1e-6, "half way down the ramp");
    assert_eq!(at(6.0), 0.25);
    assert_eq!(at(9.9), 0.25);
    assert_eq!(at(10.0), 1.0, "at once without a ramp");
    assert_eq!(at(19.0), 1.0, "the other song's cue is not here");
    assert!(plan.tracks.is_empty(), "no track fader moves");
}
