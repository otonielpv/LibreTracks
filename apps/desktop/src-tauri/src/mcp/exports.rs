//! Everything the app can write to a file, for the assistant: song, session,
//! reference, template, audio and cue pack. Every path goes through the path
//! guard, and a file that exists is only replaced when the call says so.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use libretracks_core::model::{Song, SongRegion, TrackKind};
use libretracks_mcp::{McpRuntime, PathGuard, Role, ToolResult};
use serde_json::{json, Value};
use tauri::AppHandle;

use super::exec::run_command;
use super::plans::{Plan, Step};
use super::resolve::{resolve_song, resolve_track, songs_in_order, ResolveError};
use super::tools::{load_song, resolve_failure, run_plan};
use crate::commands::cloud as staging;
use crate::infra::ui_text::ui_text;

const NAMES: &[&str] = &[
    "export_song_package",
    "export_session_package",
    "import_session_package",
    "export_reference",
    "save_session_template",
    "render_audio",
    "export_cue_pack",
];

pub(super) fn arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) fn flag(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn fail<T>(message: impl Into<String>) -> Result<T, ToolResult> {
    Err(ToolResult::error(message))
}

/// Where a file goes: allowed, in a folder that exists, with its extension.
fn destination(args: &Value, guard: &PathGuard, extension: &str, may_replace: bool) -> Result<PathBuf, ToolResult> {
    let Some(raw) = arg(args, "path") else {
        return fail("Missing required text argument 'path'");
    };
    let has_it = Path::new(raw)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(extension));
    let full = if has_it { raw.to_string() } else { format!("{raw}.{extension}") };
    let path = guard.check(&full).map_err(ToolResult::error)?;
    if !path.parent().is_some_and(Path::is_dir) {
        return fail(format!("The folder of '{full}' does not exist"));
    }
    if path.is_dir() {
        return fail(format!("'{full}' is a folder"));
    }
    if path.exists() && !(may_replace && flag(args, "overwrite", false)) {
        return fail(format!(
            "'{full}' already exists and was not touched. Use another name{}.",
            if may_replace { ", or overwrite: true if the user wants to replace it" } else { "" }
        ));
    }
    Ok(path)
}

/// The song a call names, or the whole session when it says so. Forgetting
/// both must not export everything.
fn song_or_session<'a>(song: &'a Song, args: &Value) -> Result<Option<&'a SongRegion>, ToolResult> {
    match (arg(args, "song"), flag(args, "wholeSession", false)) {
        (Some(query), false) => resolve_song(song, query).map(Some).map_err(resolve_failure),
        (None, true) => Ok(None),
        _ => fail("Give either 'song' or wholeSession: true"),
    }
}

/// How many videos a package of this song (or of the session) would carry.
pub(super) async fn video_count(app: &AppHandle, role: Role, region_id: Option<&str>) -> Result<u64, ToolResult> {
    run_command(app, role, "video_export_payload", json!({"regionId": region_id}))
        .await
        .map(|payload| payload["count"].as_u64().unwrap_or(0))
        .map_err(ToolResult::error)
}

/// Write the package of one song, or of the session without `region_id`.
pub(super) async fn write_package(
    app: &AppHandle,
    role: Role,
    region_id: Option<&str>,
    path: &Path,
    args: &Value,
) -> Result<(), String> {
    let write_path = path.to_string_lossy();
    let include_audio = flag(args, "includeAudio", true);
    let include_video = flag(args, "includeVideo", false);
    let (command, call) = match region_id {
        Some(id) => (
            "export_region_as_package_at",
            json!({
                "regionId": id, "writePath": write_path,
                "includeAudio": include_audio, "includeVideo": include_video,
            }),
        ),
        None => (
            "export_session_package_at",
            json!({
                "writePath": write_path, "includeAudio": include_audio,
                "prepared": flag(args, "optimizedAudio", false), "includeVideo": include_video,
                // The window waits for the end of its own export on that event.
                "quiet": true,
            }),
        ),
    };
    run_command(app, role, command, call).await.map(|_| ())
}

/// The folder a session package is unpacked into: a new one, always.
pub(super) fn new_session_folder(parent: &Path, name: &str) -> Result<PathBuf, ToolResult> {
    let name = libretracks_cloud::portable_name(name);
    let folder = parent.join(&name);
    if folder.exists() {
        return fail(format!(
            "There is already a session folder '{}'. Pass another 'name'.",
            folder.display()
        ));
    }
    Ok(folder)
}

/// Unpack a session package and open it.
pub(super) async fn open_package(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    role: Role,
    args: &Value,
    package: &Path,
    default_name: &str,
) -> Result<ToolResult, ToolResult> {
    let folder = session_folder(app, runtime, args, default_name)?;
    let plan = Plan {
        steps: vec![Step::ProjectWork {
            command: "import_session_package_at",
            args: json!({
                "packagePath": package.to_string_lossy(),
                "targetSongDir": folder.to_string_lossy(),
            }),
        }],
        info: json!({"openedSession": folder.to_string_lossy()}),
    };
    Ok(run_plan(app, role, plan, None).await)
}

/// Where `open_package` would unpack it, checked before any slow work.
pub(super) fn session_folder(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    args: &Value,
    default_name: &str,
) -> Result<PathBuf, ToolResult> {
    let parent = match arg(args, "parentFolder") {
        Some(raw) => {
            let folder = runtime.paths.check(raw).map_err(ToolResult::error)?;
            if !folder.is_dir() {
                return fail("'parentFolder' must be an existing folder");
            }
            folder
        }
        None => crate::state::create_song_default_directory(app),
    };
    new_session_folder(&parent, arg(args, "name").unwrap_or(default_name))
}

fn overlaps(song: &Song, track_id: &str, region: Option<&SongRegion>) -> bool {
    song.clips.iter().any(|clip| {
        clip.track_id == track_id
            && region.is_none_or(|r| {
                clip.timeline_start_seconds < r.end_seconds
                    && clip.timeline_start_seconds + clip.duration_seconds > r.start_seconds
            })
    })
}

/// The tracks a render dialog would list: audio with something sounding there.
fn renderable(song: &Song, region: Option<&SongRegion>) -> Vec<String> {
    song.tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Audio && overlaps(song, &t.id, region))
        .map(|t| t.id.clone())
        .collect()
}

/// The tracks a list of names means: a folder stands for everything inside,
/// and without a song a name is looked up in every song.
fn named_tracks(song: &Song, region: Option<&SongRegion>, names: &[&str]) -> Result<Vec<String>, ToolResult> {
    let regions: Vec<&SongRegion> = region.map_or_else(|| songs_in_order(song), |r| vec![r]);
    let mut found = Vec::new();
    for name in names {
        let before = found.len();
        let mut missing = None;
        for region in &regions {
            match resolve_track(song, region, name) {
                Ok(track) => found.push(track.id.clone()),
                Err(error @ ResolveError::NotFound { .. }) => missing = Some(error),
                Err(error) => return Err(resolve_failure(error)),
            }
        }
        if found.len() == before {
            return Err(missing.map_or_else(|| ToolResult::error("There are no songs"), resolve_failure));
        }
    }
    // Tracks are stored parents first, but do not rely on it.
    loop {
        let inside: Vec<String> = song
            .tracks
            .iter()
            .filter(|t| t.parent_track_id.as_ref().is_some_and(|p| found.contains(p)) && !found.contains(&t.id))
            .map(|t| t.id.clone())
            .collect();
        if inside.is_empty() {
            return Ok(found);
        }
        found.extend(inside);
    }
}

fn names<'a>(args: &'a Value, key: &str) -> Vec<&'a str> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// The render the app's own dialog would ask for, with its defaults, and the
/// extension of the file it writes.
fn render_request(song: &Song, args: &Value) -> Result<(Value, &'static str), ToolResult> {
    let (region, scope) = match (arg(args, "song"), arg(args, "scope")) {
        (Some(query), None | Some("song")) => (Some(resolve_song(song, query).map_err(resolve_failure)?), "song"),
        (None, Some("session")) => (None, "session"),
        (None, Some("songs")) => (None, "songs"),
        _ => return fail("Give 'song', or scope: 'session' (one file) or 'songs' (one file per song)"),
    };
    let only = names(args, "tracks");
    let without = names(args, "withoutTracks");
    if !only.is_empty() && !without.is_empty() {
        return fail("Give 'tracks' or 'withoutTracks', not both");
    }
    let mut tracks = renderable(song, region);
    if !only.is_empty() {
        let wanted = named_tracks(song, region, &only)?;
        tracks.retain(|id| wanted.contains(id));
    } else if !without.is_empty() {
        let unwanted = named_tracks(song, region, &without)?;
        tracks.retain(|id| !unwanted.contains(id));
    }
    let (click, guide) = (flag(args, "includeClick", false), flag(args, "includeVoiceGuide", false));
    if tracks.is_empty() && !click && !guide {
        return fail("No track with audio is left to render");
    }

    let in_path = arg(args, "path")
        .and_then(|p| Path::new(p).extension())
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let file_type = match arg(args, "fileType").or(in_path.as_deref()) {
        Some("flac") => "flac",
        Some("mp3") => "mp3",
        _ => "wav",
    };
    let stems = flag(args, "separateTracks", false);
    let format = match (args.get("bitDepth").and_then(Value::as_u64), file_type) {
        (Some(16), _) => "pcm16",
        (Some(32), "wav") => "float32",
        _ => "pcm24",
    };
    let request = json!({
        "regionId": region.map_or("", |r| r.id.as_str()),
        "scope": scope,
        "trackIds": tracks,
        "mode": if stems { "stems" } else { "mix" },
        "format": format,
        "fileType": file_type,
        "mp3Bitrate": args.get("mp3Bitrate").and_then(Value::as_u64).unwrap_or(320),
        "sampleRate": args.get("sampleRate").and_then(Value::as_u64),
        "channels": if flag(args, "mono", false) { 1 } else { 2 },
        "normalize": flag(args, "normalize", false),
        "applyMixer": flag(args, "applyMixer", true),
        "includeMetronome": click,
        "includeVoiceGuide": guide,
        "fileName": region.map_or(song.title.as_str(), |r| r.name.as_str()),
        "metronomeLabel": ui_text("transport.renderModal.metronomeStem"),
        "voiceGuideLabel": ui_text("transport.renderModal.voiceGuideStem"),
        "padLabel": ui_text("transport.renderModal.padStem"),
        "applyAutomation": scope != "session" && flag(args, "applyAutomation", false),
    });
    Ok((request, if stems || scope == "songs" { "zip" } else { file_type }))
}

/// `None` = not one of them.
pub async fn export_tool(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    role: Role,
    name: &str,
    args: &Value,
) -> Option<ToolResult> {
    if !NAMES.contains(&name) {
        return None;
    }
    Some(run(app, runtime, role, name, args).await.unwrap_or_else(|failure| failure))
}

async fn run(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    role: Role,
    name: &str,
    args: &Value,
) -> Result<ToolResult, ToolResult> {
    let guard = &runtime.paths;
    match name {
        "import_session_package" => {
            let raw = arg(args, "path").ok_or_else(|| ToolResult::error("Missing required text argument 'path'"))?;
            let package = guard.check(raw).map_err(ToolResult::error)?;
            let is_set = package.extension().is_some_and(|e| e.eq_ignore_ascii_case("ltset"));
            if !is_set || !package.is_file() {
                return fail("'path' must be an existing .ltset file");
            }
            let stem = package.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
            return open_package(app, runtime, role, args, &package, &stem).await;
        }
        "export_cue_pack" => {
            let query = arg(args, "pack")
                .ok_or_else(|| ToolResult::error("Missing 'pack': a pack name or id (see list_cue_library)"))?;
            let library = crate::commands::cue_library::list_cue_library(app.clone()).map_err(ToolResult::error)?;
            let library = serde_json::to_value(library).map_err(|e| ToolResult::error(e.to_string()))?;
            let pack = super::cues::find_pack(&library, query)?;
            let path = destination(args, guard, "ltcues", true)?;
            run_command(app, role, "export_cue_pack_at", json!({"pack": pack, "writePath": path.to_string_lossy()}))
                .await
                .map_err(ToolResult::error)?;
            return Ok(saved(&path, json!({"pack": pack["name"]})));
        }
        _ => {}
    }

    let (song, _) = load_song(app).map_err(ToolResult::error)?;
    match name {
        "export_song_package" | "export_session_package" => {
            let (region, extension) = if name == "export_song_package" {
                let query = arg(args, "song").ok_or_else(|| ToolResult::error("Missing required text argument 'song'"))?;
                (Some(resolve_song(&song, query).map_err(resolve_failure)?), "ltpkg")
            } else {
                (None, "ltset")
            };
            let id = region.map(|r| r.id.as_str());
            let path = destination(args, guard, extension, true)?;
            let videos = video_count(app, role, id).await?;
            write_package(app, role, id, &path, args).await.map_err(ToolResult::error)?;
            let left_out = if flag(args, "includeVideo", false) { 0 } else { videos };
            Ok(saved(&path, json!({
                "name": region.map_or(&song.title, |r| &r.name), "videosNotIncluded": left_out,
            })))
        }
        "export_reference" => {
            let region = song_or_session(&song, args)?;
            let path = destination(args, guard, if region.is_some() { "ltpkg" } else { "ltset" }, true)?;
            let done = run_command(
                app,
                role,
                "export_reference_at",
                json!({
                    "regionId": region.map(|r| &r.id), "includeClick": flag(args, "includeClick", false),
                    "writePath": path.to_string_lossy(),
                }),
            )
            .await
            .map_err(ToolResult::error)?;
            if done != json!(true) {
                return fail("The export was cancelled in the app");
            }
            Ok(saved(&path, json!({"name": region.map_or(&song.title, |r| &r.name)})))
        }
        "save_session_template" => {
            if args.get("path").is_some() {
                let path = destination(args, guard, "lttemplate", true)?;
                write_template(app, role, &path).await.map_err(ToolResult::error)?;
                return Ok(saved(&path, json!({})));
            }
            let name = libretracks_cloud::portable_name(arg(args, "name").unwrap_or(&song.title));
            let staged = Path::new(&staging::cloud_staging_dir(app.clone()).await.map_err(ToolResult::error)?)
                .join(format!("{name}.lttemplate"));
            let result = match write_template(app, role, &staged).await {
                Ok(()) => keep_template(app, &staged, &name),
                Err(error) => Err(error),
            };
            let _ = staging::cloud_discard_staged(app.clone(), staged.to_string_lossy().into_owned()).await;
            Ok(ToolResult::ok(json!({"ok": true, "template": result.map_err(ToolResult::error)?})))
        }
        _ => {
            let (request, extension) = render_request(&song, args)?;
            // Never over a file that exists: it could be a stem of the session.
            let path = destination(args, guard, extension, false)?;
            let done = run_command(
                app,
                role,
                "render_song_audio_at",
                json!({"request": request, "writePath": path.to_string_lossy()}),
            )
            .await
            .map_err(ToolResult::error)?;
            if done["saved"] != json!(true) {
                return fail("The render was cancelled in the app");
            }
            Ok(saved(&path, json!({
                "files": done["fileCount"], "tracks": request["trackIds"].as_array().map(Vec::len),
                "missingFiles": done["missingFiles"],
            })))
        }
    }
}

async fn write_template(app: &AppHandle, role: Role, path: &Path) -> Result<(), String> {
    let call = json!({"templatePath": path.to_string_lossy()});
    run_command(app, role, "save_session_as_template_at", call).await.map(|_| ())
}

/// Copy a template into the ones the app lists.
pub(super) fn keep_template(app: &AppHandle, file: &Path, name: &str) -> Result<Value, String> {
    let folder = crate::state::templates_default_directory(app);
    let kept = crate::state::import_template_into_catalog(file, &folder, Some(name)).map_err(|e| e.to_string())?;
    serde_json::to_value(kept).map_err(|e| e.to_string())
}

fn saved(path: &Path, mut info: Value) -> ToolResult {
    info["ok"] = json!(true);
    info["savedTo"] = json!(path.to_string_lossy());
    ToolResult::ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Song {
        let track = |id: &str, name: &str, kind: &str, parent: Value, region: Value| {
            json!({
                "id": id, "name": name, "kind": kind, "parentTrackId": parent, "songRegionId": region,
                "volume": 1.0, "pan": 0.0, "muted": false, "solo": false,
            })
        };
        let clip = |id: &str, track: &str, start: f64| {
            json!({
                "id": id, "trackId": track, "filePath": "audio/a.wav", "timelineStartSeconds": start,
                "sourceStartSeconds": 0.0, "durationSeconds": 50.0, "gain": 1.0,
            })
        };
        serde_json::from_value(json!({
            "id": "s", "title": "Domingo", "artist": null, "key": null, "bpm": 120.0, "durationSeconds": 200.0,
            "tracks": [
                track("f", "Banda", "folder", Value::Null, json!("r0")),
                track("d0", "Drums", "audio", json!("f"), json!("r0")),
                track("b0", "Bass", "audio", json!("f"), json!("r0")),
                track("v0", "Voz", "audio", Value::Null, json!("r0")),
                track("e0", "Vacia", "audio", Value::Null, json!("r0")),
                track("d1", "Drums", "audio", Value::Null, json!("r1")),
                track("v1", "Voz", "audio", Value::Null, json!("r1")),
            ],
            "clips": [
                clip("1", "d0", 0.0), clip("2", "b0", 0.0), clip("3", "v0", 0.0),
                clip("4", "d1", 100.0), clip("5", "v1", 100.0),
            ],
            "sectionMarkers": [],
            "regions": [
                {"id": "r0", "name": "Alfa", "startSeconds": 0.0, "endSeconds": 100.0},
                {"id": "r1", "name": "Beta", "startSeconds": 100.0, "endSeconds": 200.0},
            ],
        }))
        .unwrap()
    }

    fn tracks(args: Value) -> Value {
        render_request(&song(), &args).unwrap().0["trackIds"].clone()
    }

    #[test]
    fn a_render_takes_the_tracks_that_sound_and_leaves_out_the_named_ones() {
        assert_eq!(tracks(json!({"song": "Alfa"})), json!(["d0", "b0", "v0"]));
        assert_eq!(tracks(json!({"song": "Alfa", "withoutTracks": ["Drums"]})), json!(["b0", "v0"]));
        // A folder means what is inside it.
        assert_eq!(tracks(json!({"song": "Alfa", "tracks": ["Banda"]})), json!(["d0", "b0"]));
        // In the whole session, in every song that has it.
        assert_eq!(tracks(json!({"scope": "songs", "withoutTracks": ["Drums"]})), json!(["b0", "v0", "v1"]));
        assert_eq!(tracks(json!({"scope": "session", "tracks": ["Bass"]})), json!(["b0"]));
    }

    #[test]
    fn a_render_that_is_not_clear_is_refused() {
        for args in [
            json!({}),
            json!({"song": "Alfa", "scope": "session"}),
            json!({"song": "Alfa", "tracks": ["Theremin"]}),
            json!({"song": "Alfa", "tracks": ["Vacia"]}),
            json!({"song": "Alfa", "tracks": ["Voz"], "withoutTracks": ["Drums"]}),
        ] {
            assert!(render_request(&song(), &args).is_err(), "{args}");
        }
    }

    #[test]
    fn the_render_file_type_comes_from_the_name_or_the_argument() {
        let of = |args: Value| {
            let (request, extension) = render_request(&song(), &args).unwrap();
            (request["fileType"].as_str().unwrap().to_string(), request["format"].as_str().unwrap().to_string(), extension)
        };
        let expect = |a: &str, b: &str, c: &'static str| (a.to_string(), b.to_string(), c);
        assert_eq!(of(json!({"song": "1", "path": "C:/x/mix.MP3"})), expect("mp3", "pcm24", "mp3"));
        assert_eq!(of(json!({"song": "1", "path": "C:/x/mix", "bitDepth": 32})), expect("wav", "float32", "wav"));
        assert_eq!(of(json!({"song": "1", "fileType": "flac", "bitDepth": 32})), expect("flac", "pcm24", "flac"));
        assert_eq!(of(json!({"song": "1", "separateTracks": true, "fileType": "mp3"})), expect("mp3", "pcm24", "zip"));
        assert_eq!(of(json!({"scope": "songs"})), expect("wav", "pcm24", "zip"));
    }

    /// The request must be the one `render_song_audio_at` reads.
    #[test]
    fn the_render_request_is_accepted_by_the_command() {
        let (request, _) = render_request(&song(), &json!({"song": "Beta", "includeClick": true})).unwrap();
        let parsed: crate::commands::render::RenderSongAudioRequest = serde_json::from_value(request).unwrap();
        assert_eq!(parsed.region_id, "r1");
        assert!(parsed.include_metronome && parsed.apply_mixer && !parsed.include_voice_guide);
    }

    #[test]
    fn a_file_is_only_replaced_when_told_and_never_outside_the_folders() {
        let dir = tempfile::tempdir().unwrap();
        let guard = PathGuard::from_roots(vec![dir.path().to_path_buf()]);
        let to = |name: &str, overwrite: bool, may: bool| {
            let path = dir.path().join(name);
            destination(&json!({"path": path.to_string_lossy(), "overwrite": overwrite}), &guard, "ltset", may)
        };
        assert!(to("Domingo", false, true).unwrap().ends_with("Domingo.ltset"));
        assert!(to("Domingo.LTSET", false, true).unwrap().ends_with("Domingo.LTSET"));
        std::fs::write(dir.path().join("Ya.ltset"), b"x").unwrap();
        assert!(to("Ya", false, true).is_err());
        assert!(to("Ya", true, true).is_ok());
        assert!(to("Ya", true, false).is_err());
        assert!(to("no-existe/Domingo", false, true).is_err());
        let elsewhere = tempfile::tempdir().unwrap();
        let outside = elsewhere.path().join("Domingo.ltset");
        assert!(destination(&json!({"path": outside.to_string_lossy()}), &guard, "ltset", true).is_err());
    }

    #[test]
    fn the_whole_session_is_never_exported_by_omission() {
        let s = song();
        assert!(song_or_session(&s, &json!({})).is_err());
        assert!(song_or_session(&s, &json!({"song": "Alfa", "wholeSession": true})).is_err());
        assert_eq!(song_or_session(&s, &json!({"song": "Beta"})).unwrap().unwrap().id, "r1");
        assert!(song_or_session(&s, &json!({"wholeSession": true})).unwrap().is_none());
    }

    #[test]
    fn a_session_package_never_lands_on_an_existing_session() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Domingo")).unwrap();
        assert!(new_session_folder(dir.path(), "Domingo").is_err());
        assert_eq!(new_session_folder(dir.path(), "A/../B").unwrap().parent().unwrap(), dir.path());
    }
}
