//! `StartVamp` cues. The song: intro 0-4, chorus 4-8, bridge from 8.

use super::tests::{session_with_song_dir, song_with_intro_chorus_bridge};
use super::{validate_automation_cue, DesktopSession};
use crate::audio::automation::{AutomationAction, AutomationCue};
use crate::audio::engine::AudioController;
use libretracks_audio::{JumpTrigger, TransitionType, VampMode};
use libretracks_core::lead_time::LeadTime;

fn vamp_cue(at_seconds: f64, bars: Option<u32>) -> AutomationCue {
    AutomationCue {
        id: "vamp".into(),
        name: "vamp".into(),
        at_seconds,
        enabled: true,
        max_runs: None,
        actions: vec![AutomationAction::StartVamp { bars }],
        lead: None,
        origin: None,
    }
}

fn session(name: &str, cues: Vec<AutomationCue>, audio: &AudioController) -> DesktopSession {
    let mut session = session_with_song_dir(name, song_with_intro_chorus_bridge());
    session.automation.cues = cues;
    session.play(audio).expect("play");
    session
}

/// What a tick does once the clock says the playhead is at `seconds`.
fn tick_at(session: &mut DesktopSession, seconds: f64, audio: &AudioController) {
    session
        .engine
        .sync_position_preserving_transport_state(seconds)
        .expect("position");
    session.advance_automation_job_actions(audio).expect("tick");
}

/// What the native wrap does when the loop comes round.
fn wrap(session: &mut DesktopSession, audio: &AudioController) {
    let start = session.engine.active_vamp().expect("looping").start_seconds;
    session
        .engine
        .sync_position_preserving_transport_state(start)
        .expect("position");
    session.active_automation_job = None;
    session
        .arm_automation_from_landing(audio, start, None)
        .expect("arm");
}

fn bounds(session: &DesktopSession) -> Option<(f64, f64)> {
    session
        .engine
        .active_vamp()
        .map(|vamp| (vamp.start_seconds, vamp.end_seconds))
}

#[test]
fn playing_into_the_cue_loops_its_section_and_every_pass_keeps_it_on() {
    let audio = AudioController::default();
    let mut session = session("vamp-cue", vec![vamp_cue(4.0, None)], &audio);
    tick_at(&mut session, 3.5, &audio);
    assert_eq!(bounds(&session), None);
    tick_at(&mut session, 4.1, &audio);
    assert_eq!(bounds(&session), Some((4.0, 8.0)));
    for _ in 0..3 {
        wrap(&mut session, &audio);
        tick_at(&mut session, 4.1, &audio);
        assert_eq!(bounds(&session), Some((4.0, 8.0)), "never toggled off");
    }
}

#[test]
fn an_intro_vamps_from_play_and_bars_start_at_the_cue() {
    let audio = AudioController::default();
    let mut intro = session("vamp-cue-intro", vec![vamp_cue(0.0, None)], &audio);
    tick_at(&mut intro, 0.1, &audio);
    assert_eq!(bounds(&intro), Some((0.0, 4.0)));

    // A tick a quarter of a second late still loops from the cue's bar.
    let mut bars = session("vamp-cue-bars", vec![vamp_cue(4.0, Some(1))], &audio);
    tick_at(&mut bars, 4.25, &audio);
    let (start, end) = bounds(&bars).expect("looping");
    assert!((start - 4.0).abs() < 1e-6 && end > start && end < 8.0, "{start}-{end}");
}

#[test]
fn leaving_the_loop_before_the_cue_does_not_start_it_again() {
    let audio = AudioController::default();
    // The cue sits in the middle of the section: after the wrap it is ahead.
    let mut session = session("vamp-cue-leave", vec![vamp_cue(6.0, None)], &audio);
    tick_at(&mut session, 6.1, &audio);
    assert_eq!(bounds(&session), Some((4.0, 8.0)));
    wrap(&mut session, &audio);
    tick_at(&mut session, 5.0, &audio);
    session.toggle_vamp(VampMode::Section, &audio).expect("vamp off");
    tick_at(&mut session, 6.1, &audio);
    assert_eq!(bounds(&session), None, "the person left: keep going");

    // Coming back to the section later loops it again.
    session
        .schedule_marker_jump("chorus", JumpTrigger::Immediate, TransitionType::Instant, &audio)
        .expect("jump");
    tick_at(&mut session, 6.1, &audio);
    assert_eq!(bounds(&session), Some((4.0, 8.0)));
}

#[test]
fn jumping_out_ends_the_loop_and_frees_the_cues_ahead() {
    let audio = AudioController::default();
    let mut later = vamp_cue(8.0, None);
    later.id = "vamp_bridge".into();
    let mut session = session("vamp-cue-jump", vec![vamp_cue(4.0, None), later], &audio);
    tick_at(&mut session, 4.1, &audio);
    session
        .schedule_marker_jump("bridge", JumpTrigger::Immediate, TransitionType::Instant, &audio)
        .expect("jump");
    assert_eq!(bounds(&session), None);
    tick_at(&mut session, 8.1, &audio);
    assert_eq!(bounds(&session).map(|(start, _)| start), Some(8.0));
}

#[test]
fn a_programmed_jump_wins_over_the_cue() {
    let audio = AudioController::default();
    let mut session = session("vamp-cue-pending", vec![vamp_cue(4.0, None)], &audio);
    session.seek(2.0, &audio).expect("seek");
    session
        .schedule_marker_jump("intro", JumpTrigger::RegionEnd, TransitionType::Instant, &audio)
        .expect("jump");
    assert!(session.engine.pending_marker_jump().is_some());
    tick_at(&mut session, 4.1, &audio);
    assert_eq!(bounds(&session), None);
    assert!(session.engine.pending_marker_jump().is_some(), "still going out");
}

#[test]
fn the_run_limit_counts_vamps_not_passes() {
    let audio = AudioController::default();
    let mut cue = vamp_cue(4.0, None);
    cue.max_runs = Some(2);
    let mut session = session("vamp-cue-runs", vec![cue], &audio);
    tick_at(&mut session, 4.1, &audio);
    for _ in 0..3 {
        wrap(&mut session, &audio);
        tick_at(&mut session, 4.1, &audio);
    }
    assert_eq!(session.automation_run_counts.get("vamp"), Some(&1));
}

#[test]
fn a_lead_does_not_make_it_loop_the_section_before() {
    let audio = AudioController::default();
    let mut cue = vamp_cue(4.0, None);
    cue.lead = Some(LeadTime::Beats { count: 2.0 });
    let mut session = session("vamp-cue-lead", vec![cue], &audio);
    tick_at(&mut session, 3.5, &audio);
    assert_eq!(bounds(&session), None);
    tick_at(&mut session, 4.1, &audio);
    assert_eq!(bounds(&session), Some((4.0, 8.0)));
}

#[test]
fn a_cue_cannot_vamp_and_jump_nor_loop_zero_bars() {
    let song = song_with_intro_chorus_bridge();
    let doc = Default::default();
    assert!(validate_automation_cue(&song, &doc, &vamp_cue(4.0, None)).is_ok());
    assert!(validate_automation_cue(&song, &doc, &vamp_cue(4.0, Some(0))).is_err());
    let cue: AutomationCue = serde_json::from_str(
        r#"{"id":"c","name":"c","atSeconds":4.0,"actions":[{"type":"startVamp"},
            {"type":"jump","target":{"kind":"marker","markerId":"intro"}}]}"#,
    )
    .expect("parses");
    assert!(validate_automation_cue(&song, &doc, &cue).is_err());
}
