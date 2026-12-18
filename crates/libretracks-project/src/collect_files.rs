//! Collect the audio and video a session uses from outside its folder INTO the
//! folder, like "Collect All and Save" in a DAW.
//!
//! On desktop, importing audio never copies it: the session stores the
//! original path. That saves space, but a session built from an external drive
//! then needs that drive at the gig. Collecting copies those files into
//! `audio/` and `video/` once, on demand, and the caller then repoints the
//! session at the copies. The originals are never moved or deleted.
//!
//! This module plans and copies; it does not touch the live session. The
//! desktop crate owns the session and applies the old→new mapping in one edit.
//!
//! Names and folders come from the same planner the `.ltset` export uses
//! ([`super::session_package`]), so a collected session and an exported one
//! file the same audio under the same song folder.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use libretracks_core::Song;

use crate::session_package::{
    allocate_package_relative_path, audio_source_entries_for_session,
    video_source_entries_for_session,
};
use crate::ProjectError;

/// Kept free on the destination volume on top of the copies themselves, so
/// collecting never leaves the disk completely full.
const COLLECT_HEADROOM_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectKind {
    Audio,
    Video,
}

/// One file to copy into the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectItem {
    /// The path exactly as the session stores it today (clip, stored clip or
    /// library entry). The caller repoints every reference to this string.
    pub stored_path: String,
    /// Where the bytes are read from.
    pub source_abs: PathBuf,
    /// The new path, relative to the session folder (`audio/<song>/Bass.wav`).
    pub relative_path: String,
    pub kind: CollectKind,
    pub bytes: u64,
}

/// What collecting would do, before anything is copied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectPlan {
    pub items: Vec<CollectItem>,
    /// External paths the session references that are not on disk. They cannot
    /// be collected and keep pointing where they did.
    pub missing: Vec<String>,
    pub total_bytes: u64,
}

/// Plan the copies for the session in `song_dir`.
///
/// Only files OUTSIDE the session folder are planned: relative paths and
/// absolute ones that already point inside it are left alone, and so are
/// platform URIs (`content://`). Each planned file gets a name that is unique
/// among the plan AND free on disk, so nothing already in the session is ever
/// overwritten.
pub fn plan_collect_files(song_dir: &Path, song: &Song) -> CollectPlan {
    let mut plan = CollectPlan::default();
    let mut reserved_lower = HashSet::new();
    let entries = audio_source_entries_for_session(song_dir, song)
        .into_iter()
        .map(|(path, folder)| (path, folder, CollectKind::Audio))
        .chain(
            video_source_entries_for_session(song_dir, song)
                .into_iter()
                .map(|(path, folder)| (path, folder, CollectKind::Video)),
        );
    for (stored_path, folder, kind) in entries {
        if !is_external(song_dir, &stored_path) {
            continue;
        }
        let source_abs = PathBuf::from(&stored_path);
        let Ok(metadata) = fs::metadata(&source_abs) else {
            plan.missing.push(stored_path);
            continue;
        };
        if !metadata.is_file() {
            plan.missing.push(stored_path);
            continue;
        }
        let Some(file_name) = source_abs.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let root = match kind {
            CollectKind::Audio => "audio",
            CollectKind::Video => "video",
        };
        let relative_path = loop {
            let candidate =
                allocate_package_relative_path(&mut reserved_lower, root, folder.as_deref(), file_name);
            if !song_dir.join(&candidate).exists() {
                break candidate;
            }
        };
        plan.total_bytes = plan.total_bytes.saturating_add(metadata.len());
        plan.items.push(CollectItem {
            stored_path,
            source_abs,
            relative_path,
            kind,
            bytes: metadata.len(),
        });
    }
    plan
}

/// Refuse to start when the copies clearly do not fit on the session's volume.
pub fn ensure_space_for_collect(song_dir: &Path, plan: &CollectPlan) -> Result<(), ProjectError> {
    crate::disk_space::ensure_free_space(song_dir, plan.total_bytes, COLLECT_HEADROOM_BYTES)
}

/// Copy one planned file into the session.
///
/// Written to a `.partial` sibling and renamed only when complete, so a copy
/// that is cut short (cancel, full disk, unplugged drive) never leaves a
/// truncated file that looks like real audio. `on_bytes(n)` reports bytes
/// copied so far for this file; a single video can be several gigabytes, so a
/// per-file count alone would sit still for minutes.
///
/// `should_continue` is polled between chunks; returning `false` stops the
/// copy, removes the partial file and yields `Interrupted`.
pub fn copy_collect_item(
    song_dir: &Path,
    item: &CollectItem,
    mut on_bytes: impl FnMut(u64),
    should_continue: impl Fn() -> bool,
) -> Result<PathBuf, ProjectError> {
    let target = song_dir.join(&item.relative_path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let partial = partial_path(&target);
    let result = (|| -> io::Result<()> {
        let mut reader = File::open(&item.source_abs)?;
        let mut writer = File::create(&partial)?;
        let mut buffer = vec![0_u8; 4 * 1024 * 1024];
        let mut copied: u64 = 0;
        loop {
            if !should_continue() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "collect cancelled"));
            }
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            writer.write_all(&buffer[..read])?;
            copied += read as u64;
            on_bytes(copied);
        }
        writer.sync_all()?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&partial);
        return Err(error.into());
    }
    // Never replace a file that appeared since planning.
    if target.exists() {
        let _ = fs::remove_file(&partial);
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", target.display()),
        )
        .into());
    }
    fs::rename(&partial, &target)?;
    Ok(target)
}

/// Carry the waveform of an audio file over to its collected copy, so the
/// timeline does not re-analyse gigabytes of audio after collecting.
///
/// The global waveform cache is keyed by the absolute source path, so the copy
/// is a miss there. Writing the summary to the session-local cache under the
/// NEW relative path is enough: the loader migrates it into the global cache on
/// the next read and re-stamps its freshness (the size matches; only the mtime
/// differs, which is what the migration tolerates). Best effort: a missing
/// waveform just means the copy is analysed once, as on any first open.
pub fn carry_waveform_to_collected_copy(cache_root: &Path, song_dir: &Path, item: &CollectItem) {
    if item.kind != CollectKind::Audio {
        return;
    }
    let Ok(summary) =
        crate::waveform::load_global_waveform(cache_root, song_dir, Path::new(&item.stored_path))
    else {
        return;
    };
    let target = crate::waveform::waveform_file_path(song_dir, &item.relative_path);
    let _ = crate::waveform::write_waveform_summary(&target, &summary);
}

fn partial_path(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(".partial");
    target.with_file_name(name)
}

/// Whether `stored_path` names a real file outside the session folder.
fn is_external(song_dir: &Path, stored_path: &str) -> bool {
    if stored_path.contains("://") {
        return false;
    }
    let path = Path::new(stored_path);
    if !path.is_absolute() {
        return false;
    }
    let session_key = comparable(song_dir);
    let path_key = comparable(path);
    !(path_key == session_key || path_key.starts_with(&format!("{session_key}/")))
}

/// Separators unified, long-path prefixes stripped, case folded: macOS and
/// Windows volumes are case-insensitive in practice, and a session folder
/// spelled `C:/Users/...` must still contain `c:\users\...`.
fn comparable(path: &Path) -> String {
    let mut text = path.to_string_lossy().replace('\\', "/");
    for prefix in ["//?/", "//./"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.to_string();
        }
    }
    text.trim_end_matches('/').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::{Clip, Song, SongRegion, Track, TrackKind, VideoClip};
    use tempfile::tempdir;

    fn track(id: &str) -> Track {
        Track {
            eq: None,
            id: id.into(),
            name: id.into(),
            kind: TrackKind::Audio,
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

    fn clip(id: &str, file_path: &str, start: f64) -> Clip {
        Clip { owner_region_id: None,
            id: id.into(),
            track_id: "t1".into(),
            file_path: file_path.into(),
            timeline_start_seconds: start,
            source_start_seconds: 0.0,
            duration_seconds: 1.0,
            gain: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        }
    }

    fn region(id: &str, name: &str, start: f64, end: f64) -> SongRegion {
        SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: id.into(),
            name: name.into(),
            start_seconds: start,
            end_seconds: end,
            transpose_semitones: 0,
            warp_enabled: false,
            warp_source_bpm: None,
            key: None,
            master: libretracks_core::SongMaster::default(),
            compact_column_width_rem: None,
            chart: None,
            cover_image: None,
            voice_guide_count_style: None,
            structure: None,
            pitch_changes: Vec::new(),
            medley: None,
        }
    }

    fn song_with(clips: Vec<Clip>) -> Song {
        Song {
            id: "s".into(),
            title: "Set".into(),
            artist: None,
            key: None,
            bpm: 120.0,
            time_signature: "4/4".into(),
            duration_seconds: 20.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions: vec![
                region("r1", "Song A", 0.0, 10.0),
                region("r2", "Song B", 10.0, 20.0),
            ],
            tracks: vec![track("t1")],
            clips,
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![],
        }
    }

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn abs(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn only_files_outside_the_session_are_planned() {
        let session = tempdir().unwrap();
        let external = tempdir().unwrap();
        write(&session.path().join("audio/Song A/Inside.wav"), b"in");
        let inside_abs = session.path().join("audio/Song A/Inside.wav");
        write(&external.path().join("Drums.wav"), b"drums");
        let song = song_with(vec![
            clip("c1", "audio/Song A/Inside.wav", 0.0),
            clip("c2", &abs(&inside_abs), 1.0),
            clip("c3", &abs(&external.path().join("Drums.wav")), 2.0),
        ]);

        let plan = plan_collect_files(session.path(), &song);

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].relative_path, "audio/Song A/Drums.wav");
        assert_eq!(plan.total_bytes, 5);
        assert!(plan.missing.is_empty());
    }

    #[test]
    fn songs_sharing_a_basename_keep_their_own_copy() {
        let session = tempdir().unwrap();
        let external = tempdir().unwrap();
        write(&external.path().join("a/Bass.wav"), b"a");
        write(&external.path().join("b/Bass.wav"), b"b");
        write(&external.path().join("c/BASS.wav"), b"c");
        let song = song_with(vec![
            clip("c1", &abs(&external.path().join("a/Bass.wav")), 0.0),
            clip("c2", &abs(&external.path().join("b/Bass.wav")), 12.0),
            clip("c3", &abs(&external.path().join("c/BASS.wav")), 13.0),
        ]);

        let plan = plan_collect_files(session.path(), &song);
        let paths: Vec<_> = plan.items.iter().map(|item| item.relative_path.as_str()).collect();

        assert_eq!(
            paths,
            vec!["audio/Song A/Bass.wav", "audio/Song B/Bass.wav", "audio/Song B/BASS-1.wav"]
        );
    }

    #[test]
    fn a_name_already_on_disk_is_never_reused() {
        let session = tempdir().unwrap();
        let external = tempdir().unwrap();
        write(&session.path().join("audio/Song A/Keys.wav"), b"existing");
        write(&external.path().join("Keys.wav"), b"new");
        let song = song_with(vec![clip("c1", &abs(&external.path().join("Keys.wav")), 0.0)]);

        let plan = plan_collect_files(session.path(), &song);

        assert_eq!(plan.items[0].relative_path, "audio/Song A/Keys-1.wav");
    }

    #[test]
    fn library_assets_no_clip_uses_are_collected_and_missing_ones_reported() {
        let session = tempdir().unwrap();
        let external = tempdir().unwrap();
        write(&external.path().join("Pad.wav"), b"pad");
        let gone = abs(&external.path().join("Gone.wav"));
        let library = serde_json::json!({
            "assets": [
                { "filePath": abs(&external.path().join("Pad.wav")), "folderPath": "Song B" },
                { "filePath": gone, "folderPath": null }
            ]
        });
        write(&session.path().join("library.json"), library.to_string().as_bytes());
        let song = song_with(Vec::new());

        let plan = plan_collect_files(session.path(), &song);

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].relative_path, "audio/Song B/Pad.wav");
        assert_eq!(plan.missing, vec![gone]);
    }

    #[test]
    fn videos_go_to_their_own_folder() {
        let session = tempdir().unwrap();
        let external = tempdir().unwrap();
        write(&external.path().join("Intro.mp4"), b"video");
        let mut song = song_with(Vec::new());
        song.video_clips.push(VideoClip {
            id: "v1".into(),
            track_id: "t1".into(),
            file_path: abs(&external.path().join("Intro.mp4")),
            timeline_start_seconds: 11.0,
            source_start_seconds: 0.0,
            duration_seconds: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fit: None,
            color: None,
        });

        let plan = plan_collect_files(session.path(), &song);

        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].kind, CollectKind::Video);
        assert_eq!(plan.items[0].relative_path, "video/Song B/Intro.mp4");
    }

    #[test]
    fn copying_writes_the_file_and_leaves_no_partial() {
        let session = tempdir().unwrap();
        let external = tempdir().unwrap();
        write(&external.path().join("Vox.wav"), b"vocals");
        let song = song_with(vec![clip("c1", &abs(&external.path().join("Vox.wav")), 0.0)]);
        let plan = plan_collect_files(session.path(), &song);
        let mut reported = 0;

        let target =
            copy_collect_item(session.path(), &plan.items[0], |n| reported = n, || true).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"vocals");
        assert_eq!(reported, 6);
        assert!(!partial_path(&target).exists());
        assert!(external.path().join("Vox.wav").exists(), "the original stays");
    }

    #[test]
    fn a_cancelled_copy_leaves_nothing_behind() {
        let session = tempdir().unwrap();
        let external = tempdir().unwrap();
        write(&external.path().join("Vox.wav"), b"vocals");
        let song = song_with(vec![clip("c1", &abs(&external.path().join("Vox.wav")), 0.0)]);
        let plan = plan_collect_files(session.path(), &song);
        let target = session.path().join(&plan.items[0].relative_path);

        let result = copy_collect_item(session.path(), &plan.items[0], |_| {}, || false);

        assert!(result.is_err());
        assert!(!target.exists());
        assert!(!partial_path(&target).exists());
    }

    #[test]
    fn a_file_that_appeared_since_planning_is_not_overwritten() {
        let session = tempdir().unwrap();
        let external = tempdir().unwrap();
        write(&external.path().join("Vox.wav"), b"vocals");
        let song = song_with(vec![clip("c1", &abs(&external.path().join("Vox.wav")), 0.0)]);
        let plan = plan_collect_files(session.path(), &song);
        let target = session.path().join(&plan.items[0].relative_path);
        write(&target, b"theirs");

        let result = copy_collect_item(session.path(), &plan.items[0], |_| {}, || true);

        assert!(result.is_err());
        assert_eq!(fs::read(&target).unwrap(), b"theirs");
    }

    #[test]
    fn session_folder_matching_ignores_case_and_separators() {
        let session = tempdir().unwrap();
        let song_dir = session.path();
        let inside_other_spelling = format!("{}/audio/x.wav", abs(song_dir).to_uppercase());
        let sibling_with_same_prefix = format!("{}2/x.wav", abs(song_dir));
        assert!(!is_external(song_dir, &inside_other_spelling));
        assert!(is_external(song_dir, &sibling_with_same_prefix));
        assert!(!is_external(song_dir, "audio/x.wav"));
        assert!(!is_external(song_dir, "content://media/42"));
    }
}
