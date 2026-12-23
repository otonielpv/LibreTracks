//! Songs, sessions and templates in the user's own cloud, for the assistant. The accounts are the ones
//! connected in the app: it can use them, never connect or disconnect them.
//! Transfers go through the same line as the window's (`cloud_queue`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use libretracks_core::track_matching::fold_text;
use libretracks_mcp::{McpRuntime, Role, ToolResult};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use super::bridge::UiBridge;
use super::exports::{self, arg, flag};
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

/// What the cloud keeps, each in its own folder and with its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Song,
    Session,
    Template,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Song, Kind::Session, Kind::Template];

    fn from_args(args: &Value) -> Kind {
        match arg(args, "kind") {
            Some("session") => Kind::Session,
            Some("template") => Kind::Template,
            _ => Kind::Song,
        }
    }

    fn of_file(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.owns(name))
    }

    fn folder(self) -> &'static str {
        match self {
            Kind::Song => "songs",
            Kind::Session => "sessions",
            Kind::Template => "templates",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Kind::Song => ".ltpkg",
            Kind::Session => ".ltset",
            Kind::Template => ".lttemplate",
        }
    }

    fn owns(self, name: &str) -> bool {
        name.to_ascii_lowercase().ends_with(self.extension())
    }
}

/// The title in a package name: no extension and no `[120bpm Am 4-4]`, which a
/// file named by hand does not have.
fn title_of(file_name: &str) -> &str {
    let base = Kind::of_file(file_name).map_or(file_name, |kind| {
        &file_name[..file_name.len() - kind.extension().len()]
    });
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
    Err(choose("notFound", &close, "Use list_cloud_files to see what is there."))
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
                "There is no file with fileId '{id}' in that account"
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

/// The files of one kind in those accounts, newest first. One account failing does not
/// hide the others; it is reported next to them.
async fn files_in(app: &AppHandle, accounts: &[String], kind: Kind) -> (Vec<CloudSong>, Vec<String>) {
    let mut songs = Vec::new();
    let mut problems = Vec::new();
    for provider in accounts {
        match api::cloud_list(app.clone(), provider.clone(), kind.folder().into()).await {
            Ok(files) => songs.extend(files.into_iter().filter(|f| kind.owns(&f.name)).map(|file| CloudSong {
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
    if !["list_cloud_files", "upload_to_cloud", "download_from_cloud", "delete_cloud_file"].contains(&name) {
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
    if name == "upload_to_cloud" {
        return upload(app, runtime, role, args, &accounts).await;
    }

    let kind = Kind::from_args(args);
    let (songs, problems) = files_in(app, &accounts, kind).await;
    if name == "list_cloud_files" {
        if songs.is_empty() && !problems.is_empty() {
            return Err(ToolResult::error(problems.join("; ")));
        }
        return Ok(listing(&songs, &problems, args));
    }

    // Choosing from half the accounts could pick the wrong copy.
    if !problems.is_empty() {
        return Err(ToolResult::error(problems.join("; ")));
    }
    let query = arg(args, "file").ok_or_else(|| ToolResult::error("Missing required text argument 'file'"))?;
    let song = pick(&songs, query)?;
    if name == "delete_cloud_file" {
        api::trash_file(app, &song.provider, &song.file.id)
            .await
            .map_err(ToolResult::error)?;
        return Ok(ToolResult::ok(json!({"ok": true, "movedToTrash": song.to_json()})));
    }
    download(app, runtime, role, args, kind, song).await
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
        "files": page,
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
    let source = source_of(app, runtime, args).await?;
    // The name first: when it needs the user's choice, nothing is exported.
    let name = source.name.as_str();
    let kind = Kind::of_file(name).ok_or_else(|| ToolResult::error("Only .ltpkg, .ltset and .lttemplate files"))?;
    let (songs, problems) = files_in(app, accounts, kind).await;
    if !problems.is_empty() {
        return Err(ToolResult::error(problems.join("; ")));
    }
    let replace = upload_target(&songs, name, arg(args, "replaceFileId"), flag(args, "asNewFile", false))?;

    let mut videos_left_out = 0;
    let uploaded = match &source.content {
        Content::File(path) => api::upload_package(app, provider, path, replace.as_deref()).await,
        Content::Session { region_id } => {
            let region_id = region_id.as_deref();
            let videos = exports::video_count(app, role, region_id).await?;
            let choice = args.get("includeVideo").and_then(Value::as_bool);
            if videos > 0 && choice.is_none() && replace.is_some() {
                return Err(ToolResult::error(format!(
                    "Nothing was uploaded. This has {videos} video(s), and the cloud file that would be updated may carry them. Repeat with includeVideo true or false; ask the user."
                )));
            }
            if choice != Some(true) {
                videos_left_out = videos;
            }
            export_and_upload(app, role, provider, name, region_id, args, replace.as_deref()).await
        }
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
        "videosNotIncluded": videos_left_out,
    })))
}

/// What an upload takes, and the name it has in the cloud.
struct Source {
    name: String,
    content: Content,
}

enum Content {
    File(PathBuf),
    /// Exported from the open session: one song, or all of it.
    Session { region_id: Option<String> },
}

async fn source_of(app: &AppHandle, runtime: &Arc<McpRuntime>, args: &Value) -> Result<Source, ToolResult> {
    let session = flag(args, "wholeSession", false);
    match (arg(args, "song"), session, arg(args, "template"), arg(args, "path")) {
        (None, false, None, Some(path)) => file_source(runtime.paths.check(path).map_err(ToolResult::error)?),
        (None, false, Some(name), None) => {
            let known = crate::state::list_default_templates(app);
            match known.iter().find(|t| same(&t.name, name) || t.path == name) {
                Some(template) => file_source(PathBuf::from(&template.path)),
                None => Err(ToolResult::error(format!(
                    "No template '{name}'. Templates: {}",
                    known.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")
                ))),
            }
        }
        (Some(query), false, None, None) => {
            let (open, _) = load_song(app).map_err(ToolResult::error)?;
            let id = resolve_song(&open, query).map_err(resolve_failure)?.id.clone();
            session_source(app, Some(id)).await
        }
        (None, true, None, None) => {
            load_song(app).map_err(ToolResult::error)?;
            session_source(app, None).await
        }
        _ => Err(ToolResult::error("Give exactly one of 'song', wholeSession: true, 'template' or 'path'")),
    }
}

fn file_source(path: PathBuf) -> Result<Source, ToolResult> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    if Kind::of_file(&name).is_none() || !path.is_file() {
        return Err(ToolResult::error("'path' must be an existing .ltpkg, .ltset or .lttemplate file"));
    }
    Ok(Source { name, content: Content::File(path) })
}

/// Named like the app's own export does.
async fn session_source(app: &AppHandle, region_id: Option<String>) -> Result<Source, ToolResult> {
    let named = app
        .state::<UiBridge>()
        .call(app, "package_name", json!({"regionId": region_id}))
        .await
        .map_err(ToolResult::error)?;
    Ok(Source {
        name: libretracks_cloud::portable_name(named["fileName"].as_str().unwrap_or_default()),
        content: Content::Session { region_id },
    })
}

async fn export_and_upload(
    app: &AppHandle,
    role: Role,
    provider: &str,
    name: &str,
    region_id: Option<&str>,
    args: &Value,
    replace: Option<&str>,
) -> Result<CloudFile, String> {
    let staged = Path::new(&api::cloud_staging_dir(app.clone()).await?).join(name);
    // A cloud package is for another device: always with its audio.
    let mut options = args.clone();
    options["includeAudio"] = json!(true);
    let result = match exports::write_package(app, role, region_id, &staged, &options).await {
        Ok(()) => api::upload_package(app, provider, &staged, replace).await,
        Err(error) => Err(error),
    };
    let _ = api::cloud_discard_staged(app.clone(), staged.to_string_lossy().into_owned()).await;
    result
}

async fn download(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    role: Role,
    args: &Value,
    kind: Kind,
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

    let title = title_of(&song.file.name);
    // Before a long download, not after it.
    match kind {
        Kind::Song => {
            load_song(app).map_err(ToolResult::error)?;
        }
        Kind::Session => {
            exports::session_folder(app, runtime, args, title)?;
        }
        Kind::Template => {}
    }
    let staging = api::cloud_staging_dir(app.clone()).await.map_err(ToolResult::error)?;
    let staged = Path::new(&staging).join(libretracks_cloud::portable_name(&song.file.name));
    let result = match fetch(staging).await {
        Err(error) => ToolResult::error(error),
        Ok(_) => match kind {
            Kind::Song => {
                // Read now: the session may have grown while it downloaded.
                let session = load_song(app).ok().map(|(s, _)| s);
                let mut plan = plans::import_package_at(session.as_ref(), args, &staged);
                plan.info["package"] = json!(song.file.name);
                run_plan(app, role, plan, None).await
            }
            Kind::Session => exports::open_package(app, runtime, role, args, &staged, title)
                .await
                .unwrap_or_else(|failure| failure),
            Kind::Template => match exports::keep_template(app, &staged, title) {
                Ok(template) => ToolResult::ok(json!({"ok": true, "template": template})),
                Err(error) => ToolResult::error(error),
            },
        },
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
        assert_eq!(title_of("Domingo.ltset"), "Domingo");
        assert_eq!(title_of("Banda.lttemplate"), "Banda");
    }

    #[test]
    fn each_kind_keeps_to_its_own_files() {
        assert_eq!(Kind::of_file("Domingo.LTSET"), Some(Kind::Session));
        assert_eq!(Kind::of_file("mezcla.wav"), None);
        assert_eq!(Kind::from_args(&json!({"kind": "template"})), Kind::Template);
        assert_eq!(Kind::from_args(&json!({})), Kind::Song);
        // The folder of the kind is where the uploader puts that extension.
        for kind in Kind::ALL {
            let folder = libretracks_cloud::RemoteFolder::for_path(Path::new(&format!("x{}", kind.extension())));
            assert_eq!(folder.map(|f| format!("{f:?}").to_lowercase()), Some(kind.folder().to_string()));
        }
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
