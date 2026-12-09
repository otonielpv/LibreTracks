//! «Limpiar datos de la sesión» (`library_cleanup.rs`).

use crate::state::tests::{demo_song, session_with_song_dir, write_silent_test_wav};
use crate::state::write_library_manifest;

#[test]
fn only_audio_no_clip_uses_is_offered_and_deleted() {
    let mut session = session_with_song_dir("cleanup-demo", demo_song());
    let song_dir = session.song_dir.clone().expect("song dir");
    let spare = song_dir.join("audio").join("spare.wav");
    write_silent_test_wav(&spare, 2);
    write_library_manifest(
        &song_dir,
        &["audio/test.wav".to_string(), "audio/spare.wav".to_string()],
    )
    .expect("manifest");

    let unused = session.unused_library_assets().expect("unused");
    assert_eq!(unused.len(), 1, "solo el que no usa ningún clip: {unused:?}");
    assert_eq!(unused[0].file_path, "audio/spare.wav");
    assert!(unused[0].size_bytes > 0);

    // Pedir también uno en uso no lo borra.
    let result = session
        .delete_unused_library_assets(&["audio/spare.wav".to_string(), "audio/test.wav".to_string()])
        .expect("cleanup");
    assert_eq!(result.deleted, 1);
    assert!(result.freed_bytes > 0);
    assert!(!spare.exists());
    assert!(song_dir.join("audio").join("test.wav").exists());
    assert!(session.unused_library_assets().expect("unused").is_empty());
}

#[test]
fn audio_that_undo_can_bring_back_is_not_offered() {
    let mut session = session_with_song_dir("cleanup-undo-demo", demo_song());
    let song_dir = session.song_dir.clone().expect("song dir");
    write_library_manifest(&song_dir, &["audio/test.wav".to_string()]).expect("manifest");
    // El historial aún tiene la canción con el clip: deshacer lo devolvería.
    let with_clip = session.engine.song().cloned().expect("song");
    session.undo_stack.push(with_clip.into());
    let mut without = session.engine.song().cloned().expect("song");
    without.clips.clear();
    session.engine.load_song(without).expect("load");

    assert!(session.unused_library_assets().expect("unused").is_empty());
}

#[test]
fn audio_kept_by_an_arrangement_original_or_block_is_not_offered() {
    use libretracks_core::{
        Arrangement, ArrangementBlock, BlockContent, OriginalSection, OriginalSnapshot, SongStructure,
    };

    let mut song = demo_song();
    let mut in_original = song.clips[0].clone();
    in_original.file_path = "audio/original.wav".into();
    let mut in_block = song.clips[0].clone();
    in_block.file_path = "audio/block.wav".into();
    in_block.id = "block_clip".into();
    in_block.timeline_start_seconds = 0.0;
    in_block.duration_seconds = 1.0;
    song.regions[0].structure = Some(SongStructure {
        original: OriginalSnapshot {
            origin_seconds: song.regions[0].start_seconds,
            duration_seconds: song.regions[0].end_seconds - song.regions[0].start_seconds,
            base_bpm: 120.0,
            base_time_signature: "4/4".into(),
            clips: vec![in_original],
            ..Default::default()
        },
        sections: vec![OriginalSection {
            marker_id: "s".into(),
            start_seconds: song.regions[0].start_seconds,
            end_seconds: song.regions[0].start_seconds + 2.0,
        }],
        arrangements: vec![Arrangement {
            id: "a".into(),
            name: "A".into(),
            blocks: vec![ArrangementBlock {
                id: "b".into(),
                section_marker_id: "s".into(),
                content: Some(BlockContent {
                    duration_seconds: 2.0,
                    clips: vec![in_block],
                    ..Default::default()
                }),
            }],
        }],
        applied_arrangement_id: None,
    });
    // El arnés guarda la canción validada; el arreglo de mentira entra luego.
    let mut session = session_with_song_dir("cleanup-arrangement-demo", demo_song());
    session.engine.load_song(song).expect("load");
    let song_dir = session.song_dir.clone().expect("song dir");
    write_silent_test_wav(&song_dir.join("audio").join("original.wav"), 2);
    write_silent_test_wav(&song_dir.join("audio").join("block.wav"), 2);
    write_library_manifest(
        &song_dir,
        &[
            "audio/test.wav".to_string(),
            "audio/original.wav".to_string(),
            "audio/block.wav".to_string(),
        ],
    )
    .expect("manifest");

    assert!(
        session.unused_library_assets().expect("unused").is_empty(),
        "volver al original o al arreglo los necesita"
    );
}
