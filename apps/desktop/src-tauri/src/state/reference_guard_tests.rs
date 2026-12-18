//! Plan `reference-mode`, paso 02: el modo de solo lectura se bloquea en el
//! backend, venga la edición de donde venga.

use std::fs;

use libretracks_core::{
    AutomationAction, AutomationCue, Clip, MidiClip, Song, SongMaster, SongRegion, Track, TrackKind,
};
use libretracks_project::reference::ReferenceMeta;
use libretracks_project::{create_song_folder, save_song, SONG_FILE_NAME};
use tempfile::tempdir;

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;

use super::DesktopSession;

fn region(id: &str, start: f64, end: f64) -> SongRegion {
    SongRegion { crossfade_seconds: None, crossfade_shape: None,
        drum_loop: None,
        lyrics: None,
        key_changes: Vec::new(),
        id: id.into(),
        name: id.into(),
        start_seconds: start,
        end_seconds: end,
        transpose_semitones: 0,
        key: None,
        warp_enabled: false,
        warp_source_bpm: None,
        master: SongMaster::default(),
        compact_column_width_rem: None,
        chart: None,
        cover_image: None,
        voice_guide_count_style: None,
        structure: None,
        pitch_changes: Vec::new(),
        medley: None,
    }
}

fn track(id: &str, kind: TrackKind) -> Track {
    Track {
        eq: None,
        id: id.into(),
        name: id.into(),
        kind,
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
        midi_port: None,
        midi_channel: 1,
        midi_enabled: true,
        collapsed: false,
        height_offset: None,
        match_aliases: Vec::new(),
        guide: None,
        song_region_id: None,
    }
}

fn midi_clip(id: &str, start: f64) -> MidiClip {
    MidiClip {
        origin: None,
        lead: None,
        id: id.into(),
        track_id: "m1".into(),
        timeline_start_seconds: start,
        name: String::new(),
        events: vec![],
        color: None,
    }
}

fn reference_session(reference: bool) -> DesktopSession {
    let song = Song {
        id: "ref".into(),
        title: "Ref".into(),
        artist: None,
        key: None,
        bpm: 120.0,
        time_signature: "4/4".into(),
        duration_seconds: 24.0,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions: vec![region("r1", 0.0, 24.0)],
        tracks: vec![track("a1", TrackKind::Audio), track("m1", TrackKind::Midi)],
        clips: vec![Clip { owner_region_id: None,
            id: "c1".into(),
            track_id: "a1".into(),
            file_path: "audio/test.wav".into(),
            timeline_start_seconds: 0.0,
            source_start_seconds: 0.0,
            duration_seconds: 12.0,
            gain: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        }],
        midi_clips: vec![midi_clip("mc1", 3.0)],
        video_clips: vec![],
        section_markers: vec![],
    };
    let root = tempdir().expect("temp dir").keep();
    let song_dir = create_song_folder(&root, "ref").expect("song dir");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir");
    super::tests::write_silent_test_wav(&song_dir.join("audio").join("test.wav"), 12);
    save_song(&song_dir, &song).expect("save song");

    let mut session = DesktopSession::default();
    session.song_file_path = Some(song_dir.join(SONG_FILE_NAME));
    session.song_dir = Some(song_dir);
    session.engine.load_song(song).expect("load song");
    if reference {
        session.reference = Some(ReferenceMeta::new("Ref"));
    }
    session
}

fn song(session: &DesktopSession) -> Song {
    session.engine.song().cloned().expect("song loaded")
}

fn is_read_only<T: std::fmt::Debug>(result: Result<T, DesktopError>) -> bool {
    matches!(result, Err(DesktopError::ReferenceReadOnly { .. }))
}

#[test]
fn editing_anything_but_midi_is_refused_and_leaves_the_song_untouched() {
    let mut session = reference_session(true);
    let audio = AudioController::default();
    let before = song(&session);

    assert!(is_read_only(session.move_clip("c1", 2.0, &audio)), "clips");
    assert!(is_read_only(session.delete_clip("c1", &audio)), "delete clip");
    assert!(is_read_only(session.create_section_marker(4.0, None, None, None, &audio)), "markers");
    assert!(is_read_only(session.update_song_tempo(90.0, &audio)), "tempo");
    assert!(
        is_read_only(session.update_track("a1", None, Some(0.5), None, None, None, None, &audio)),
        "mix"
    );
    assert!(is_read_only(session.update_song_region("r1", "Otro", 0.0, 20.0, &audio)), "regions");
    assert!(
        is_read_only(session.create_track("Audio nuevo", TrackKind::Audio, None, None, &audio)),
        "new audio track"
    );

    assert_eq!(song(&session), before);
}

#[test]
fn a_song_update_nobody_classified_is_refused_too() {
    // Sin pasar por ningún comando: la barrera de datos no depende de la lista.
    let mut session = reference_session(true);
    let audio = AudioController::default();
    let mut edited = song(&session);
    edited.title = "Cambiado a mano".into();
    edited.regions[0].name = "Cambiado".into();
    let before = song(&session);
    let result = session.persist_song_update(
        edited,
        &audio,
        super::AudioChangeImpact::TimelineWindow,
        true,
    );
    assert!(is_read_only(result));
    assert_eq!(song(&session), before);
}

#[test]
fn midi_clips_and_tracks_can_be_added_moved_and_deleted_with_one_undo_step_each() {
    let mut session = reference_session(true);
    let audio = AudioController::default();

    let steps = session.undo_stack.len();
    session.upsert_midi_clip(midi_clip("mc2", 8.0), &audio).expect("add");
    assert_eq!(session.undo_stack.len(), steps + 1, "one undo step for an add");
    assert!(song(&session).midi_clips.iter().any(|clip| clip.id == "mc2"));

    session.move_midi_clip("mc2", 10.0, None, &audio).expect("move");
    session.create_track("Luces 2", TrackKind::Midi, None, None, &audio).expect("midi track");
    session.delete_midi_clip("mc2", &audio).expect("delete");
    assert!(!song(&session).midi_clips.iter().any(|clip| clip.id == "mc2"));

    // Deshacer devuelve el clip; rehacer lo vuelve a quitar.
    session.undo_action(&audio).expect("undo delete");
    assert!(song(&session).midi_clips.iter().any(|clip| clip.id == "mc2"));
    session.redo_action(&audio).expect("redo delete");
    assert!(!song(&session).midi_clips.iter().any(|clip| clip.id == "mc2"));
}

#[test]
fn cues_can_be_added_and_deleted_but_not_to_change_the_audio_mix() {
    let mut session = reference_session(true);
    let audio = AudioController::default();
    let cue = |id: &str, actions| AutomationCue {
        id: id.into(),
        name: id.into(),
        at_seconds: 2.0,
        enabled: true,
        max_runs: None,
        actions,
        lead: None,
        origin: None,
    };
    session
        .upsert_automation_cue(cue("ok", vec![AutomationAction::Wait { duration_seconds: 1.0 }]), &audio)
        .expect("a cue that touches no audio");
    assert_eq!(session.automation.cues.len(), 1);
    assert!(is_read_only(session.upsert_automation_cue(
        cue("mix", vec![AutomationAction::SetTrackMute { track_id: "a1".into(), muted: true }]),
        &audio,
    )));
    assert_eq!(session.automation.cues.len(), 1);
    session.delete_automation_cue("ok", &audio).expect("delete cue");
    assert!(session.automation.cues.is_empty());
}

#[test]
fn a_normal_session_is_not_affected() {
    let mut session = reference_session(false);
    let audio = AudioController::default();
    session.move_clip("c1", 2.0, &audio).expect("normal sessions stay editable");
    session.update_song_tempo(100.0, &audio).expect("tempo");
}

#[test]
fn the_reference_file_survives_save_as_and_reopening() {
    let mut session = reference_session(true);
    let target_root = tempdir().expect("target");
    let target = target_root.path().join("copia.ltsession");
    session.save_project_as_to_path(target).expect("save as");
    let new_dir = session.song_dir.clone().expect("song dir");
    assert!(new_dir.ends_with("copia"));
    let read = libretracks_project::reference::read_reference_file(&new_dir);
    assert_eq!(read, session.reference);
    assert!(read.is_some());
}

#[test]
fn exporting_a_reference_session_carries_reference_json_as_a_sidecar() {
    let session = reference_session(true);
    let (_, _, sidecars) = session.prepare_session_package_export().expect("export");
    assert!(sidecars.iter().any(|sidecar| sidecar.file_name == "reference.json"));
}

mod commands {
    use super::super::reference_guard::*;
    use crate::link::proxy_dispatch::{REFERENCE_ALLOWED, REFERENCE_BLOCKED};

    /// Los comandos que `lib.rs` registra, tal como los lee el generador.
    fn registered() -> Vec<String> {
        let lib = include_str!("../lib.rs");
        let block = &lib[lib.find("generate_handler![").expect("handler list")..];
        block
            .lines()
            .filter_map(|line| {
                let line = line.trim().strip_suffix(',')?;
                let (path, name) = line.rsplit_once("::")?;
                (path.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c == ':' || c.is_ascii_digit())
                    && !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit()))
                .then(|| name.to_string())
            })
            .collect()
    }

    /// Lo que rompe el test: registrados sin clasificar o clasificados dos veces.
    fn problems(registered: &[String], allowed: &[&str], blocked: &[&str]) -> Vec<String> {
        let mut found = Vec::new();
        for name in registered {
            let (a, b) = (allowed.contains(&name.as_str()), blocked.contains(&name.as_str()));
            if a == b {
                found.push(format!("{name}: allowed={a} blocked={b}"));
            }
        }
        found
    }

    #[test]
    fn every_registered_command_is_classified_for_reference_mode() {
        let registered = registered();
        assert!(registered.len() > 400, "parsed {} commands", registered.len());
        assert_eq!(problems(&registered, REFERENCE_ALLOWED, REFERENCE_BLOCKED), Vec::<String>::new());
    }

    #[test]
    fn the_enumeration_test_knows_how_to_fail() {
        let mut registered = registered();
        registered.push("a_command_nobody_classified".to_string());
        assert_eq!(
            problems(&registered, REFERENCE_ALLOWED, REFERENCE_BLOCKED),
            vec!["a_command_nobody_classified: allowed=false blocked=false".to_string()]
        );
    }

    #[test]
    fn blocked_commands_are_refused_only_while_the_mode_is_on() {
        for command in ["import_audio_files_from_paths", "render_song_audio", "move_clip", "delete_library_asset"] {
            assert!(REFERENCE_BLOCKED.contains(&command), "{command}");
        }
        for command in ["upsert_midi_clip", "undo_action", "place_cue_items", "play_transport", "save_project"] {
            assert!(REFERENCE_ALLOWED.contains(&command), "{command}");
        }
        set_active(true);
        assert!(local_command_blocked("move_clip"));
        assert!(!local_command_blocked("upsert_midi_clip"));
        assert!(!local_command_blocked("plugin:dialog|open"));
        assert!(!proxied_command_allowed("move_clip"));
        assert!(!proxied_command_allowed("a_command_nobody_classified"));
        assert!(proxied_command_allowed("upsert_midi_clip"));
        set_active(false);
        assert!(!local_command_blocked("move_clip"));
        assert!(proxied_command_allowed("move_clip"));
    }
}

#[test]
fn a_locked_song_inside_a_normal_session_refuses_its_edits_but_not_midi_or_new_tracks() {
    let mut session = reference_session(false);
    session.reference_regions = vec![libretracks_project::reference::ReferenceRegion {
        region_id: "r1".into(),
        source_title: "Ref".into(),
        rendered_at: String::new(),
    }];
    let audio = AudioController::default();
    let before = song(&session);

    assert!(is_read_only(session.move_clip("c1", 2.0, &audio)), "clip");
    assert!(is_read_only(session.create_section_marker(4.0, None, None, None, &audio)), "marker");
    assert!(is_read_only(session.update_song_region("r1", "Otro", 0.0, 20.0, &audio)), "region");
    assert_eq!(song(&session), before);

    // Lo que no es de la canción bloqueada sigue editable.
    session.upsert_midi_clip(midi_clip("mc2", 8.0), &audio).expect("midi clip");
    session
        .create_track("Audio nuevo", TrackKind::Audio, None, None, &audio)
        .expect("new track");
    assert!(song(&session).midi_clips.iter().any(|clip| clip.id == "mc2"));

    // Borrar el último audio de la canción la quita entera, como con cualquier
    // canción: quitar una canción de referencia es una decisión válida.
    session.delete_clip("c1", &audio).expect("remove the whole song");
    assert!(song(&session).regions.is_empty());
}
