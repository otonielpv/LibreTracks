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
    session.undo_stack.push(with_clip);
    let mut without = session.engine.song().cloned().expect("song");
    without.clips.clear();
    session.engine.load_song(without).expect("load");

    assert!(session.unused_library_assets().expect("unused").is_empty());
}
