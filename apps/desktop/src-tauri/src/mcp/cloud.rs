//! Songs in the user's own cloud, for the assistant. The accounts are the ones
//! connected in the app: it can use them, never connect or disconnect them.
//! Transfers go through the same line as the window's (`cloud_queue`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use libretracks_core::track_matching::fold_text;
use libretracks_mcp::{McpRuntime, Role, ToolResult};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use super::bridge::UiBridge;
use super::exec::run_command;
use super::plans;
use super::resolve::resolve_song;
use super::summary::{DEFAULT_PAGE, MAX_PAGE};
use super::tools::{load_song, resolve_failure, run_plan};
use crate::commands::cloud::{self as api, CloudFile, CloudStatus};

#[derive(Debug, Clone)]
struct CloudSong {
    provider: String,
    file: CloudFile,
}

impl CloudSong {
    fn to_json(&self) -> Value {
        json!({
            "fileId": self.file.id,
            "fileName": self.file.name,
            "title": title_of(&self.file.name),
            "provider": self.provider,
            "sizeBytes": self.file.size_bytes,
            "modified": self.file.modified,
        })
    }
}

fn is_package(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".ltpkg")
}

/// The title in a package name: no extension and no `[120bpm Am 4-4]`, which a
/// file named by hand does not have.
fn title_of(file_name: &str) -> &str {
    let base = if is_package(file_name) {
        &file_name[..file_name.len() - ".ltpkg".len()]
    } else {
        file_name
    };
    let base = base.trim();
    match base.strip_suffix(']').and_then(|open| open.rfind('[')) {
        Some(at) if at > 0 => base[..at].trim_end(),
        _ => base,
    }
}

fn same(a: &str, b: &str) -> bool {
    fold_text(a.trim()) == fold_text(b.trim())
}

/// Several files fit: nothing is done, and the model gets them to choose from.
fn choose(error: &str, songs: &[&CloudSong], hint: &str) -> ToolResult {
    ToolResult::error(
        json!({
            "error": error,
            "candidates": songs.iter().take(20).map(|s| s.to_json()).collect::<Vec<_>>(),
            "hint": hint,
        })
        .to_string(),
    )
}

/// One file by id, else by file name, else by title.
fn pick<'a>(songs: &'a [CloudSong], query: &str) -> Result<&'a CloudSong, ToolResult> {
    let matchers: [&dyn Fn(&CloudSong) -> bool; 3] = [
        &|s| s.file.id == query,
        &|s| same(&s.file.name, query),
        &|s| same(title_of(&s.file.name), query),
    ];
    for matches in matchers {
        let found: Vec<&CloudSong> = songs.iter().filter(|s| matches(s)).collect();
        match found.as_slice() {
            [] => {}
            [one] => return Ok(one),
            many => {
                return Err(choose("ambiguous", many, "Ask the user which one and repeat with its fileId."))
            }
        }
    }
    let close: Vec<&CloudSong> = songs.iter().filter(|s| has_words(&s.file.name, query)).collect();
    Err(choose("notFound", &close, "Use list_cloud_songs to see what is there."))
}

fn has_words(name: &str, query: &str) -> bool {
    let name = fold_text(name);
    fold_text(query).split_whitespace().all(|word| name.contains(word))
}

/// Which file an upload called `name` updates; `None` makes a new one. The
/// same title under another tempo or key may be another arrangement, so that
/// is never overwritten without being told to.
fn upload_target(
    songs: &[CloudSong],
    name: &str,
    replace: Option<&str>,
    as_new: bool,
) -> Result<Option<String>, ToolResult> {
    if let Some(id) = replace {
        return match songs.iter().find(|s| s.file.id == id) {
            Some(song) => Ok(Some(song.file.id.clone())),
            None => Err(ToolResult::error(format!(
                "There is no song with fileId '{id}' in that account"
            ))),
        };
    }
    if as_new {
        return Ok(None);
    }
    let exact: Vec<&CloudSong> = songs.iter().filter(|s| same(&s.file.name, name)).collect();
    if let [one] = exact.as_slice() {
        return Ok(Some(one.file.id.clone()));
    }
    let titled: Vec<&CloudSong> = songs
        .iter()
        .filter(|s| same(title_of(&s.file.name), title_of(name)))
        .collect();
    if titled.is_empty() {
        return Ok(None);
    }
    Err(choose(
        "alreadyThere",
        &titled,
        "Nothing was uploaded. Repeat with replaceFileId to update one of them in place, or with asNewFile: true to keep them. Ask the user if it is not clear.",
    ))
}

/// The connected accounts a call works with.
fn accounts(statuses: &[CloudStatus], wanted: Option<&str>) -> Result<Vec<String>, ToolResult> {
    let connected: Vec<String> = statuses
        .iter()
        .filter(|s| s.connected && wanted.is_none_or(|w| w == s.provider))
        .map(|s| s.provider.clone())
        .collect();
    if connected.is_empty() {
        return Err(ToolResult::error(format!(
            "{} is not connected. Ask the user to connect it in LibreTracks, in the cloud panel; the assistant cannot sign in.",
            wanted.unwrap_or("A cloud account")
        )));
    }
    Ok(connected)
}

fn arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The songs of those accounts, newest first. One account failing does not
/// hide the others; it is reported next to them.
async fn songs_in(app: &AppHandle, accounts: &[String]) -> (Vec<CloudSong>, Vec<String>) {
    let mut songs = Vec::new();
    let mut problems = Vec::new();
    for provider in accounts {
        match api::cloud_list(app.clone(), provider.clone(), "songs".into()).await {
            Ok(files) => songs.extend(files.into_iter().filter(|f| is_package(&f.name)).map(|file| CloudSong {
                provider: provider.clone(),
                file,
            })),
            Err(error) => problems.push(format!("{provider}: {error}")),
        }
    }
    songs.sort_by(|a, b| b.file.modified.cmp(&a.file.modified));
    (songs, problems)
}

/// `None` = not one of them.
pub async fn cloud_tool(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    role: Role,
    name: &str,
    args: &Value,
) -> Option<ToolResult> {
    if !["list_cloud_songs", "upload_song_to_cloud", "download_cloud_song", "delete_cloud_song"].contains(&name) {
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
    let statuses = api::cloud_status(app.clone()).await.map_err(ToolResult::error)?;
    let accounts = accounts(&statuses, arg(args, "provider"))?;
    if name == "upload_song_to_cloud" {
        return upload(app, runtime, role, args, &accounts).await;
    }

    let (songs, problems) = songs_in(app, &accounts).await;
    if name == "list_cloud_songs" {
        if songs.is_empty() && !problems.is_empty() {
            return Err(ToolResult::error(problems.join("; ")));
        }
        return Ok(listing(&songs, &problems, args));
    }

    // Choosing from half the accounts could pick the wrong copy.
    if !problems.is_empty() {
        return Err(ToolResult::error(problems.join("; ")));
    }
    let query = arg(args, "song").ok_or_else(|| ToolResult::error("Missing required text argument 'song'"))?;
    let song = pick(&songs, query)?;
    if name == "delete_cloud_song" {
        api::trash_file(app, &song.provider, &song.file.id)
            .await
            .map_err(ToolResult::error)?;
        return Ok(ToolResult::ok(json!({"ok": true, "movedToTrash": song.to_json()})));
    }
    download(app, runtime, role, args, song).await
}

fn listing(songs: &[CloudSong], problems: &[String], args: &Value) -> ToolResult {
    let number = |key: &str, default: usize| args.get(key).and_then(Value::as_u64).map_or(default, |v| v as usize);
    let found: Vec<&CloudSong> = songs
        .iter()
        .filter(|s| arg(args, "query").is_none_or(|q| has_words(&s.file.name, q)))
        .collect();
    let offset = number("offset", 0);
    let page: Vec<Value> = found
        .iter()
        .skip(offset)
        .take(number("limit", DEFAULT_PAGE).clamp(1, MAX_PAGE))
        .map(|s| s.to_json())
        .collect();
    ToolResult::ok(json!({
        "total": found.len(),
        "offset": offset,
        "songs": page,
        "accountsThatFailed": problems,
    }))
}

async fn upload(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    role: Role,
    args: &Value,
    accounts: &[String],
) -> Result<ToolResult, ToolResult> {
    let [provider] = accounts else {
        return Err(ToolResult::error(format!(
            "Several accounts are connected: say which with 'provider' ({})",
            accounts.join(", ")
        )));
    };
    let (song, path) = (arg(args, "song"), arg(args, "path"));
    let file: Option<PathBuf> = match (song, path) {
        (Some(_), None) => None,
        (None, Some(path)) => Some(runtime.paths.check(path).map_err(ToolResult::error)?),
        _ => return Err(ToolResult::error("Give either 'song' or 'path'")),
    };
    // The name first: when it needs the user's choice, nothing is exported.
    let (name, region_id) = match &file {
        Some(path) => {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            if !is_package(&name) || !path.is_file() {
                return Err(ToolResult::error("'path' must be an existing .ltpkg file"));
            }
            (name, None)
        }
        None => {
            let (session, _) = load_song(app).map_err(ToolResult::error)?;
            let region = resolve_song(&session, song.unwrap_or_default()).map_err(resolve_failure)?;
            let named = app
                .state::<UiBridge>()
                .call(app, "song_package_name", json!({"regionId": region.id}))
                .await
                .map_err(ToolResult::error)?;
            let name = libretracks_cloud::portable_name(named["fileName"].as_str().unwrap_or_default());
            (name, Some(region.id.clone()))
        }
    };

    let (songs, problems) = songs_in(app, accounts).await;
    if !problems.is_empty() {
        return Err(ToolResult::error(problems.join("; ")));
    }
    let as_new = args.get("asNewFile").and_then(Value::as_bool).unwrap_or(false);
    let replace = upload_target(&songs, &name, arg(args, "replaceFileId"), as_new)?;

    let uploaded = match (file, region_id) {
        (Some(path), _) => api::upload_package(app, provider, &path, replace.as_deref()).await,
        (None, Some(region_id)) => export_and_upload(app, role, provider, &name, &region_id, replace.as_deref()).await,
        (None, None) => Err("nothing to upload".into()),
    }
    .map_err(ToolResult::error)?;
    let done = CloudSong {
        provider: provider.clone(),
        file: uploaded,
    };
    Ok(ToolResult::ok(json!({
        "ok": true,
        "updatedInPlace": replace.is_some(),
        "uploaded": done.to_json(),
    })))
}

async fn export_and_upload(
    app: &AppHandle,
    role: Role,
    provider: &str,
    name: &str,
    region_id: &str,
    replace: Option<&str>,
) -> Result<CloudFile, String> {
    let staged = Path::new(&api::cloud_staging_dir(app.clone()).await?).join(name);
    let result = async {
        run_command(
            app,
            role,
            "export_region_as_package_at",
            json!({
                "regionId": region_id, "writePath": staged.to_string_lossy(),
                "includeAudio": true, "includeVideo": false,
            }),
        )
        .await?;
        api::upload_package(app, provider, &staged, replace).await
    }
    .await;
    let _ = api::cloud_discard_staged(app.clone(), staged.to_string_lossy().into_owned()).await;
    result
}

async fn download(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    role: Role,
    args: &Value,
    song: &CloudSong,
) -> Result<ToolResult, ToolResult> {
    let fetch = |folder: String| {
        api::cloud_download(
            app.clone(),
            song.provider.clone(),
            song.file.id.clone(),
            song.file.name.clone(),
            folder,
            Some(song.file.size_bytes),
        )
    };
    if let Some(folder) = arg(args, "folder") {
        let folder = runtime.paths.check(folder).map_err(ToolResult::error)?;
        if !folder.is_dir() {
            return Err(ToolResult::error("'folder' must be an existing folder"));
        }
        let dest = folder.join(libretracks_cloud::portable_name(&song.file.name));
        if dest.exists() {
            return Err(ToolResult::error(format!("{} already exists; it was not overwritten", dest.display())));
        }
        let path = fetch(folder.to_string_lossy().into_owned())
            .await
            .map_err(ToolResult::error)?;
        return Ok(ToolResult::ok(json!({"ok": true, "savedTo": path})));
    }

    // Before a long download, not after it.
    load_song(app).map_err(ToolResult::error)?;
    let staging = api::cloud_staging_dir(app.clone()).await.map_err(ToolResult::error)?;
    let staged = Path::new(&staging).join(libretracks_cloud::portable_name(&song.file.name));
    let result = match fetch(staging).await {
        Err(error) => ToolResult::error(error),
        Ok(_) => {
            // Read now: the session may have grown while it downloaded.
            let session = load_song(app).ok().map(|(s, _)| s);
            let mut plan = plans::import_package_at(session.as_ref(), args, &staged);
            plan.info["package"] = json!(song.file.name);
            run_plan(app, role, plan, None).await
        }
    };
    let _ = api::cloud_discard_staged(app.clone(), staged.to_string_lossy().into_owned()).await;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(names: &[&str]) -> Vec<CloudSong> {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| CloudSong {
                provider: "google-drive".into(),
                file: CloudFile {
                    id: format!("id{i}"),
                    name: name.to_string(),
                    size_bytes: 1,
                    modified: None,
                },
            })
            .collect()
    }

    #[test]
    fn the_title_is_read_with_or_without_the_tempo_and_key() {
        assert_eq!(title_of("Tu hijo soy [72bpm A 4-4].ltpkg"), "Tu hijo soy");
        assert_eq!(title_of("tu-hijo-soy-barak.ltpkg"), "tu-hijo-soy-barak");
        assert_eq!(title_of("[72bpm].ltpkg"), "[72bpm]");
        assert_eq!(title_of("Canción.LTPKG"), "Canción");
    }

    #[test]
    fn an_upload_updates_only_the_file_with_its_own_name() {
        let there = songs(&["Tu hijo soy [72bpm A 4-4].ltpkg", "Otra [90bpm C 4-4].ltpkg"]);
        let target = |name, replace, as_new| upload_target(&there, name, replace, as_new);
        assert_eq!(target("Tu hijo soy [72bpm A 4-4].ltpkg", None, false).unwrap(), Some("id0".into()));
        assert_eq!(target("Nueva [80bpm D 4-4].ltpkg", None, false).unwrap(), None);
        // Another tempo may be another arrangement: ask, never overwrite.
        let asked = target("Tu hijo soy [75bpm A 4-4].ltpkg", None, false).unwrap_err();
        let text = format!("{asked:?}");
        assert!(text.contains("alreadyThere") && text.contains("id0") && !text.contains("id1"), "{text}");
        assert_eq!(target("Tu hijo soy [75bpm A 4-4].ltpkg", Some("id0"), false).unwrap(), Some("id0".into()));
        assert_eq!(target("Tu hijo soy [72bpm A 4-4].ltpkg", None, true).unwrap(), None);
        assert!(target("Nueva.ltpkg", Some("nope"), false).is_err());
    }

    #[test]
    fn two_copies_with_the_same_name_are_never_guessed() {
        let there = songs(&["Santo [70bpm G 4-4].ltpkg", "Santo [70bpm G 4-4].ltpkg"]);
        assert!(upload_target(&there, "Santo [70bpm G 4-4].ltpkg", None, false).is_err());
        assert!(pick(&there, "Santo").is_err());
        assert_eq!(pick(&there, "id1").unwrap().file.id, "id1");
    }

    #[test]
    fn a_song_is_found_by_title_without_accents_and_a_miss_suggests() {
        let there = songs(&["Canción de amor [70bpm G 4-4].ltpkg", "tu-hijo-soy-barak.ltpkg"]);
        assert_eq!(pick(&there, "cancion de amor").unwrap().file.id, "id0");
        assert_eq!(pick(&there, "tu-hijo-soy-barak").unwrap().file.id, "id1");
        let missed = format!("{:?}", pick(&there, "hijo").unwrap_err());
        assert!(missed.contains("notFound") && missed.contains("id1"), "{missed}");
    }

    #[test]
    fn only_connected_accounts_are_used() {
        let status = |provider: &str, connected| CloudStatus {
            provider: provider.into(),
            name: provider.into(),
            configured: true,
            connected,
        };
        let all = [status("google-drive", true), status("onedrive", false), status("dropbox", true)];
        assert_eq!(accounts(&all, None).unwrap(), ["google-drive", "dropbox"]);
        assert_eq!(accounts(&all, Some("dropbox")).unwrap(), ["dropbox"]);
        assert!(accounts(&all, Some("onedrive")).is_err());
        assert!(accounts(&[], None).is_err());
    }
}
