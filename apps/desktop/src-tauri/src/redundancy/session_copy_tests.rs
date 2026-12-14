//! Redundancy step 18: copying the main's session to the backup.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use libretracks_link::{connect_as_backup, start_host, GuestConfig, GuestEvent, GuestState, HostConfig};

use super::*;
use crate::infra::settings::AppSettings;
use crate::state::FingerprintSource;

/// A main session folder: two audios inside, one imported by reference from
/// another folder (absolute path), a song using all three.
struct MainSession {
    _root: tempfile::TempDir,
    _elsewhere: tempfile::TempDir,
    dir: PathBuf,
    song: Song,
}

fn main_session() -> MainSession {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let dir = root.path().join("Domingo");
    fs::create_dir_all(dir.join("audio")).unwrap();
    fs::create_dir_all(dir.join("cache").join("waveforms")).unwrap();
    fs::write(dir.join("audio").join("Drums.wav"), vec![1u8; 3 * 1024 * 1024 + 17]).unwrap();
    fs::write(dir.join("audio").join("Bass.wav"), vec![2u8; 5000]).unwrap();
    fs::write(dir.join("cache").join("waveforms").join("x.ltpeaks"), b"cache").unwrap();
    let external = elsewhere.path().join("Click.wav");
    fs::write(&external, vec![3u8; 70_000]).unwrap();
    let song: Song = serde_json::from_value(serde_json::json!({
        "id": "s", "title": "Domingo", "durationSeconds": 100.0,
        "regions": [{ "id": "r1", "name": "Uno", "startSeconds": 0.0, "endSeconds": 100.0 }],
        "tracks": [
            { "id": "t1", "name": "Drums", "kind": "audio", "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false },
            { "id": "t2", "name": "Bass", "kind": "audio", "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false },
            { "id": "t3", "name": "Click", "kind": "audio", "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false }
        ],
        "clips": [
            { "id": "c1", "trackId": "t1", "filePath": "audio/Drums.wav", "timelineStartSeconds": 0.0, "sourceStartSeconds": 0.0, "durationSeconds": 50.0, "gain": 1.0 },
            { "id": "c2", "trackId": "t2", "filePath": "audio/Bass.wav", "timelineStartSeconds": 0.0, "sourceStartSeconds": 0.0, "durationSeconds": 50.0, "gain": 1.0 },
            { "id": "c3", "trackId": "t3", "filePath": external.to_string_lossy(), "timelineStartSeconds": 0.0, "sourceStartSeconds": 0.0, "durationSeconds": 50.0, "gain": 1.0 }
        ],
        "sectionMarkers": []
    }))
    .unwrap();
    libretracks_project::save_song(&dir, &song).unwrap();
    MainSession {
        _root: root,
        _elsewhere: elsewhere,
        dir,
        song,
    }
}

fn fingerprint_of(song: Song, dir: &Path) -> libretracks_core::session_fingerprint::SessionFingerprint {
    crate::redundancy::fingerprint::compute(
        &FingerprintSource {
            song,
            song_dir: Some(dir.to_path_buf()),
            automation_cues: Vec::new(),
        },
        &AppSettings::default(),
    )
}

#[test]
fn the_manifest_rewrites_external_audio_and_skips_caches() {
    let main = main_session();
    let served = build_manifest("Domingo", &main.song, &main.dir, libretracks_project::SONG_FILE_NAME).unwrap();
    let paths: Vec<_> = served.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, vec!["audio/Bass.wav", "audio/Click.wav", "audio/Drums.wav"]);
    assert!(served.song_document.contains("\"audio/Click.wav\""));
    assert!(!served.song_document.contains(&*main._elsewhere.path().to_string_lossy().replace('\\', "\\\\")));
    assert!(read_chunk(&served, "../secret.txt", 0, 10).is_err(), "only manifest paths");
}

#[test]
fn files_already_there_or_anywhere_local_do_not_travel() {
    let target = tempfile::tempdir().unwrap();
    fs::create_dir_all(target.path().join("audio")).unwrap();
    fs::write(target.path().join("audio").join("Bass.wav"), vec![0u8; 5000]).unwrap();
    let local = tempfile::tempdir().unwrap();
    fs::write(local.path().join("DRUMS.WAV"), vec![0u8; 100]).unwrap();
    let candidates = local_candidates(Some(local.path()), None);
    let files = vec![
        SessionFile { path: "audio/Bass.wav".into(), size: 5000 },
        SessionFile { path: "audio/Drums.wav".into(), size: 100 },
        SessionFile { path: "audio/Click.wav".into(), size: 7 },
        SessionFile { path: "audio/Guide.wav".into(), size: 5000 },
    ];
    let plan = plan_copy(&files, target.path(), &candidates);
    assert_eq!(plan.keep.len(), 1, "same path and size");
    assert_eq!(plan.reuse.len(), 1, "same name (any case) and size elsewhere");
    let fetched: Vec<_> = plan.fetch.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(fetched, vec!["audio/Click.wav", "audio/Guide.wav"]);
    assert_eq!(plan.fetch_bytes(), 5007);
}

#[test]
fn a_session_copies_over_loopback_and_ends_with_the_same_fingerprint() {
    let main = main_session();
    // The backup already has one of the three files in its own session.
    let backup_session = tempfile::tempdir().unwrap();
    fs::write(backup_session.path().join("Bass.wav"), vec![2u8; 5000]).unwrap();
    let copies = tempfile::tempdir().unwrap();

    let (song_file, fetched_bytes) = tauri::async_runtime::block_on(async {
        let mut host = start_host(HostConfig {
            bind_ip: IpAddr::from(Ipv4Addr::LOCALHOST),
            preferred_port: 0,
            port_attempts: 1,
            accept_guests: false,
            accept_backup: true,
            backup_pin: Some("4321".into()),
            ..HostConfig::new("PC A")
        })
        .await
        .unwrap();
        let port = host.handle.port();
        let handle = host.handle.clone();
        let (dir, song) = (main.dir.clone(), main.song.clone());
        // The main's side, with the same functions the app uses.
        tokio::spawn(async move {
            let mut served = None;
            while let Some(message) = host.backup_messages.recv().await {
                match message {
                    RedundancyMessage::SessionRequest { request_id } => {
                        let manifest =
                            build_manifest("Domingo", &song, &dir, libretracks_project::SONG_FILE_NAME).unwrap();
                        handle.send_to_backup(&RedundancyMessage::SessionManifest {
                            request_id,
                            name: manifest.name.clone(),
                            song_document: manifest.song_document.clone(),
                            files: manifest.files.clone(),
                        });
                        served = Some(manifest);
                    }
                    RedundancyMessage::FileChunkRequest { request_id, path, offset, length } => {
                        if let Some(served) = &served {
                            handle.send_to_backup(&chunk_message(served, request_id, &path, offset, length));
                        }
                    }
                    _ => {}
                }
            }
        });

        let mut backup = connect_as_backup(GuestConfig {
            pin: Some("4321".into()),
            ..GuestConfig::new(format!("ws://127.0.0.1:{port}"), "pc-b")
        })
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while backup.handle.state() != GuestState::Connected {
                let _ = backup.events.recv().await;
            }
        })
        .await
        .unwrap();
        assert!(backup.handle.send_redundancy(RedundancyMessage::SessionRequest { request_id: 7 }));
        let candidates = local_candidates(Some(backup_session.path()), None);
        let mut job: Option<CopyJob> = None;
        let mut requests = 0;
        let song_file = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let Some(GuestEvent::Redundancy(message)) = backup.events.recv().await else {
                    continue;
                };
                let step = match message {
                    RedundancyMessage::SessionManifest { request_id, name, song_document, files } => {
                        let (started, step) = CopyJob::start(
                            request_id,
                            &files,
                            song_document,
                            target_dir(copies.path(), &name),
                            &candidates,
                        )
                        .unwrap();
                        job = Some(started);
                        step
                    }
                    RedundancyMessage::FileChunk { path, offset, data, error, .. } => job
                        .as_mut()
                        .unwrap()
                        .on_chunk(&path, offset, &data, error.as_deref()),
                    _ => continue,
                };
                match step {
                    CopyStep::Request(request) => {
                        requests += 1;
                        assert!(backup.handle.send_redundancy(request));
                    }
                    CopyStep::Done(song_file) => return song_file,
                    CopyStep::Failed(error) => panic!("copy failed: {error}"),
                }
            }
        })
        .await
        .expect("copy finished");
        let progress = job.unwrap().progress;
        assert_eq!(progress.done_bytes, progress.total_bytes);
        assert!(requests >= 5, "chunked: {requests} requests for ~3 MiB");
        (song_file, progress.total_bytes)
    });

    // Two files travelled (Drums + Click); Bass was copied locally, and the
    // progress counts it too (it was stuck at 0 % while copying locally).
    assert_eq!(fetched_bytes, (3 * 1024 * 1024 + 17) + 70_000 + 5000);
    let target = song_file.parent().unwrap().to_path_buf();
    assert!(target.join("audio").join("Bass.wav").exists());
    assert!(!target.join("cache").exists(), "caches are regenerated, not copied");
    let copied = libretracks_project::load_song(&target).unwrap();
    assert_eq!(
        fingerprint_of(copied, &target),
        fingerprint_of(main.song.clone(), &main.dir),
        "same session on both"
    );
}

#[test]
fn an_interrupted_copy_never_leaves_a_session_to_open() {
    let main = main_session();
    let served = build_manifest("Domingo", &main.song, &main.dir, libretracks_project::SONG_FILE_NAME).unwrap();
    let copies = tempfile::tempdir().unwrap();
    let target = target_dir(copies.path(), "Domingo");
    let (mut job, step) =
        CopyJob::start(1, &served.files, served.song_document.clone(), target.clone(), &HashMap::new()).unwrap();
    // Feed chunks until the copy is in the middle of a file.
    let mut step = step;
    let path = loop {
        let CopyStep::Request(RedundancyMessage::FileChunkRequest { path, offset, length, .. }) = step else {
            panic!("expected a request, got {step:?}");
        };
        if offset > 0 {
            break path;
        }
        let RedundancyMessage::FileChunk { data, .. } = chunk_message(&served, 1, &path, offset, length) else {
            unreachable!()
        };
        step = job.on_chunk(&path, offset, &data, None);
    };
    // The network goes here: the job is dropped.
    drop(job);
    assert!(!target.join(libretracks_project::SONG_FILE_NAME).exists(), "no session document");
    assert!(!target.join(&path).exists(), "no half file under its real name");
    // Nor the half file at all: the next copy starts it from zero (the `.part`
    // is opened with truncate), so keeping it only took space, gigabytes on
    // a long stem, on a machine that may have run out of it.
    assert!(!target.join(format!("{path}.part")).exists(), "no orphan .part");
}

/// Diagnóstico manual: LT_SESSION_DIR=<carpeta de sesión real>.
#[test]
#[ignore]
fn real_session_copy_keeps_the_fingerprint() {
    let Ok(dir) = std::env::var("LT_SESSION_DIR") else { return };
    let dir = PathBuf::from(dir);
    let file = std::env::var("LT_SESSION_FILE").unwrap();
    let song = libretracks_project::load_song_from_file(dir.join(&file)).unwrap();
    let served = build_manifest("Real", &song, &dir, &file).unwrap();
    println!("FILES: {:?}", served.files.iter().map(|f| &f.path).collect::<Vec<_>>());
    let copies = tempfile::tempdir().unwrap();
    let candidates = local_candidates(Some(&dir), Some(&song));
    let (_job, step) =
        CopyJob::start(1, &served.files, served.song_document.clone(), target_dir(copies.path(), "Real"), &candidates)
            .unwrap();
    let CopyStep::Done(song_file) = step else { panic!("not all local: {step:?}") };
    let target = song_file.parent().unwrap().to_path_buf();
    let copied = libretracks_project::load_song(&target).unwrap();
    let main = fingerprint_of(song, &dir);
    let backup = fingerprint_of(copied, &target);
    let diffs = libretracks_core::session_fingerprint::compare(&main, &backup);
    println!("DIFFS: {diffs:?}");
    assert!(diffs.is_empty());
}

#[test]
fn a_copy_over_the_open_session_updates_it_in_place() {
    let main = main_session();
    let served = build_manifest("Domingo", &main.song, &main.dir, libretracks_project::SONG_FILE_NAME).unwrap();
    // The backup's own copy of the session: same audio, an older document
    // under another file name.
    let backup = tempfile::tempdir().unwrap();
    fs::create_dir_all(backup.path().join("audio")).unwrap();
    fs::write(backup.path().join("audio").join("Drums.wav"), vec![1u8; 3 * 1024 * 1024 + 17]).unwrap();
    fs::write(backup.path().join("audio").join("Bass.wav"), vec![2u8; 5000]).unwrap();
    fs::write(backup.path().join("Domingo.svvrep"), "old").unwrap();
    let candidates = local_candidates(Some(backup.path()), None);
    let (mut job, mut step) = CopyJob::start_with_progress(
        1,
        &served.files,
        served.song_document.clone(),
        backup.path().to_path_buf(),
        "Domingo.svvrep",
        &candidates,
        &|_| {},
    )
    .unwrap();
    let song_file = loop {
        match step {
            CopyStep::Request(RedundancyMessage::FileChunkRequest { path, offset, length, .. }) => {
                assert_eq!(path, "audio/Click.wav", "only the missing file travels");
                let RedundancyMessage::FileChunk { data, .. } = chunk_message(&served, 1, &path, offset, length) else {
                    unreachable!()
                };
                step = job.on_chunk(&path, offset, &data, None);
            }
            CopyStep::Done(file) => break file,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(song_file, backup.path().join("Domingo.svvrep"));
    assert_eq!(fs::read_to_string(&song_file).unwrap(), served.song_document);
    assert!(!backup.path().join(libretracks_project::SONG_FILE_NAME).exists());
}

#[test]
fn the_main_song_id_is_read_from_its_document() {
    let main = main_session();
    let served = build_manifest("Domingo", &main.song, &main.dir, libretracks_project::SONG_FILE_NAME).unwrap();
    assert_eq!(
        crate::redundancy::follower_runtime::main_song_id(&served.song_document).as_deref(),
        Some("s")
    );
    assert_eq!(crate::redundancy::follower_runtime::main_song_id("nope"), None);
}

#[test]
fn the_details_read_the_main_song_document() {
    let main = main_session();
    let served = build_manifest("Domingo", &main.song, &main.dir, libretracks_project::SONG_FILE_NAME).unwrap();
    let explain = crate::redundancy::follower_runtime::explain_against;
    let same = explain(&served.song_document, &main.song);
    assert_eq!(same.len(), 1, "{same:?}");
    assert!(same[0].starts_with("Las canciones coinciden"), "{same:?}");
    let mut other = main.song.clone();
    other.clips[0].duration_seconds = 10.0;
    let lines = explain(&served.song_document, &other);
    assert!(lines.iter().any(|line| line.contains("durationSeconds")), "{lines:?}");
}

/// Plan crossfade, paso 10 (C8): el principal sirve la forma de FICHERO (sin
/// solapes) aunque tenga un medley con crossfade en memoria, y el respaldo, al
/// abrirla, vuelve a la misma forma de trabajo: no hay divergencia.
#[test]
fn a_crossfaded_medley_is_served_as_file_form_and_reopens_identical() {
    let main = main_session();
    let mut song = main.song.clone();
    let mut a = song.regions[0].clone();
    a.id = "a".into();
    a.end_seconds = 40.0;
    let mut b = a.clone();
    b.id = "b".into();
    b.start_seconds = 40.0;
    b.end_seconds = 80.0;
    b.crossfade_seconds = Some(4.0);
    a.medley = Some("M".into());
    b.medley = Some("M".into());
    song.regions = vec![a, b];
    song.clips.clear();
    libretracks_core::crossfade::expand_crossfades(&mut song);
    assert!(song.regions[1].start_seconds < song.regions[0].end_seconds);

    let served = build_manifest("Domingo", &song, &main.dir, "session.ltsession").unwrap();
    let raw: serde_json::Value = serde_json::from_str(&served.song_document).unwrap();
    assert_eq!(raw["regions"][1]["startSeconds"], 40.0, "en el fichero van pegadas");
    assert_eq!(raw["regions"][1]["crossfadeSeconds"], 4.0);

    // El seguidor guarda el documento tal cual y lo abre como cualquier sesión.
    let follower = tempfile::tempdir().unwrap();
    let file = follower.path().join("session.ltsession");
    fs::write(&file, &served.song_document).unwrap();
    let reopened = libretracks_project::load_song_from_file(&file).unwrap();
    assert_eq!(
        reopened.regions.iter().map(|r| (r.start_seconds, r.end_seconds, r.crossfade_seconds)).collect::<Vec<_>>(),
        song.regions.iter().map(|r| (r.start_seconds, r.end_seconds, r.crossfade_seconds)).collect::<Vec<_>>(),
    );
}
