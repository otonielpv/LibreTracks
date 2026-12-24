//! Languages that do not ship with the app: interface texts and voice-guide
//! recordings, downloaded on demand like the ambient pads.
//!
//! The app bundles English, Spanish and Portuguese. Everything else lives in
//! the public `libretracks-languages` repo, so adding or correcting a language
//! never needs an app release (docs/TRANSLATING.md). `LANGUAGES_MANIFEST_URL`
//! lists what there is; each entry carries its own URLs and SHA-256.
//!
//! On disk, under `app_local_data_dir()/languages`:
//! - `texts/<code>.json`: one pack with the app, remote and EQ texts.
//! - `voices/<code>/{sections,cues,counts}/*.wav` plus `pack.json`.
//!
//! Commands are `async` so nothing here runs on the main thread (see pads.rs).

use std::{
    fs,
    path::{Path, PathBuf},
};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

use crate::infra::settings::AppSettingsStore;
use crate::infra::ui_text;
use crate::state::DesktopState;

const LANGUAGES_MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/otonielpv/libretracks-languages/main/manifest.json";

const LANGUAGE_DOWNLOAD_PROGRESS_EVENT: &str = "language:download-progress";

/// Upper bounds for what a pack may weigh; the real ones are far below.
const MAX_TEXTS_BYTES: u64 = 8 * 1024 * 1024;
const MAX_VOICE_BYTES: u64 = 300 * 1024 * 1024;
const VOICE_SPACE_HEADROOM: u64 = 64 * 1024 * 1024;

/// Voice spoken when the chosen language has no recordings on this device
/// (a session from another computer): announcements beat silence on stage.
const FALLBACK_VOICE: &str = "en";

// ── Manifest / catalog shapes ────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFile {
    url: String,
    sha256: String,
    revision: String,
    #[serde(default)]
    size_bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestLanguage {
    code: String,
    #[serde(default)]
    progress: u8,
    #[serde(default)]
    texts: Option<ManifestFile>,
    #[serde(default)]
    voice: Option<ManifestFile>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct LanguagesManifest {
    #[serde(default)]
    languages: Vec<ManifestLanguage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguagePackKind {
    Texts,
    Voice,
}

/// One half (texts or voice) of a language in the catalog.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguagePackState {
    /// The manifest offers it.
    pub available: bool,
    pub installed: bool,
    /// Installed, and the manifest has another revision.
    pub outdated: bool,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageCatalogEntry {
    pub code: String,
    /// Translated share of the app's texts, 0..100.
    pub progress: u8,
    pub texts: LanguagePackState,
    pub voice: LanguagePackState,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguagesCatalog {
    pub languages: Vec<LanguageCatalogEntry>,
    /// The manifest could not be read: only what is installed is listed.
    pub offline: bool,
}

/// What the frontend loads at startup: the text packs as they are on disk and
/// the codes with recordings.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledLanguages {
    pub texts: Vec<Value>,
    pub voices: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LanguageDownloadProgressEvent<'a> {
    code: &'a str,
    kind: LanguagePackKind,
    percent: u8,
}

// ── Codes and paths ──────────────────────────────────────────────────────────

/// A language code safe to use as a file name: `uk`, `pt-BR`, `zh-Hans`.
pub(crate) fn is_language_code(code: &str) -> bool {
    let mut parts = code.split('-');
    let base = parts.next().unwrap_or_default();
    (2..=3).contains(&base.len())
        && base.bytes().all(|byte| byte.is_ascii_lowercase())
        && parts.all(|part| {
            (2..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

fn check_code(code: &str) -> Result<(), String> {
    is_language_code(code)
        .then_some(())
        .ok_or_else(|| format!("invalid language code: {code}"))
}

fn languages_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_local_data_dir()
        .or_else(|_| app.path().app_data_dir())
        .ok()
        .map(|base| base.join("languages"))
}

fn require_languages_dir(app: &AppHandle) -> Result<PathBuf, String> {
    languages_dir(app).ok_or_else(|| "no app data dir".to_string())
}

/// Where voice recordings may be: the bundled bank and the downloaded ones.
#[derive(Debug, Clone, Default)]
pub(crate) struct VoiceBanks {
    bundled: Option<PathBuf>,
    downloaded: Option<PathBuf>,
}

impl VoiceBanks {
    pub(crate) fn for_app(app: &AppHandle) -> Self {
        Self {
            bundled: super::settings::voice_guide_voices_dir(app).map(PathBuf::from),
            downloaded: languages_dir(app).map(|dir| dir.join("voices")),
        }
    }

    /// Every folder that holds `<lang>/…` banks.
    pub(crate) fn roots(&self) -> Vec<PathBuf> {
        [&self.bundled, &self.downloaded].into_iter().flatten().cloned().collect()
    }

    /// `(voices_dir, lang)` for the engine: the bundled bank, else the
    /// downloaded one, else English.
    pub(crate) fn resolve(&self, lang: &str) -> Option<(String, String)> {
        let find = |lang: &str| {
            if !is_language_code(lang) {
                return None;
            }
            self.roots()
                .into_iter()
                .find(|root| root.join(lang).join("sections").is_dir())
                .and_then(|root| Some((root.to_str()?.to_string(), lang.to_string())))
        };
        find(lang).or_else(|| find(FALLBACK_VOICE))
    }
}

// ── What is installed ────────────────────────────────────────────────────────

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// The text packs on disk, sorted by code. A broken file is skipped.
fn installed_text_packs(languages: &Path) -> Vec<(String, Value)> {
    let mut packs: Vec<(String, Value)> = fs::read_dir(languages.join("texts"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let code = path.file_stem()?.to_str()?.to_string();
            let pack = (path.extension()? == "json" && is_language_code(&code))
                .then(|| read_json(&path))??;
            pack.get("app")?.is_object().then_some((code, pack))
        })
        .collect();
    packs.sort_by(|a, b| a.0.cmp(&b.0));
    packs
}

/// The downloaded voices on disk with their revision, sorted by code.
fn installed_voices(languages: &Path) -> Vec<(String, String)> {
    let mut voices: Vec<(String, String)> = fs::read_dir(languages.join("voices"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let code = entry.file_name().to_str()?.to_string();
            let pack = is_language_code(&code)
                .then(|| read_json(&entry.path().join("pack.json")))??;
            Some((code, pack["revision"].as_str().unwrap_or_default().to_string()))
        })
        .collect();
    voices.sort();
    voices
}

fn bundled_voice(app: &AppHandle, code: &str) -> bool {
    super::settings::voice_guide_voices_dir(app)
        .is_some_and(|dir| Path::new(&dir).join(code).is_dir())
}

fn pack_state(remote: Option<&ManifestFile>, installed: Option<&str>) -> LanguagePackState {
    LanguagePackState {
        available: remote.is_some(),
        installed: installed.is_some(),
        outdated: matches!((remote, installed), (Some(file), Some(have)) if file.revision != have),
        size_bytes: remote.map_or(0, |file| file.size_bytes),
    }
}

/// The manifest joined with the disk. Halves the app bundles are dropped, and
/// an installed language the manifest no longer lists stays removable.
fn build_catalog(
    manifest: &LanguagesManifest,
    texts: &[(String, String)],
    voices: &[(String, String)],
    text_is_bundled: impl Fn(&str) -> bool,
    voice_is_bundled: impl Fn(&str) -> bool,
) -> Vec<LanguageCatalogEntry> {
    let revision = |list: &[(String, String)], code: &str| {
        list.iter().find(|(have, _)| have == code).map(|(_, revision)| revision.clone())
    };
    let mut codes: Vec<&str> = manifest
        .languages
        .iter()
        .map(|language| language.code.as_str())
        .chain(texts.iter().chain(voices).map(|(code, _)| code.as_str()))
        .filter(|code| is_language_code(code))
        .collect();
    codes.sort_unstable();
    codes.dedup();
    codes
        .into_iter()
        .filter_map(|code| {
            let remote = manifest.languages.iter().find(|language| language.code == code);
            let remote_texts =
                remote.and_then(|r| r.texts.as_ref()).filter(|_| !text_is_bundled(code));
            let remote_voice =
                remote.and_then(|r| r.voice.as_ref()).filter(|_| !voice_is_bundled(code));
            let entry = LanguageCatalogEntry {
                code: code.to_string(),
                progress: remote.map_or(0, |language| language.progress.min(100)),
                texts: pack_state(remote_texts, revision(texts, code).as_deref()),
                voice: pack_state(remote_voice, revision(voices, code).as_deref()),
            };
            let useful = entry.texts.available
                || entry.texts.installed
                || entry.voice.available
                || entry.voice.installed;
            useful.then_some(entry)
        })
        .collect()
}

// ── Download ─────────────────────────────────────────────────────────────────

fn http_client(timeout_seconds: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(format!("LibreTracks/{}", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(timeout_seconds))
        .build()
        .map_err(|error| format!("http client build failed: {error}"))
}

async fn fetch_manifest() -> Result<LanguagesManifest, String> {
    let response = http_client(15)?
        .get(LANGUAGES_MANIFEST_URL)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| format!("manifest request failed: {error}"))?;
    response.json().await.map_err(|error| format!("manifest parse failed: {error}"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Streams `file` to `target`, refusing anything over `max_bytes` or whose
/// SHA-256 is not the manifest's.
async fn download_verified(
    file: &ManifestFile,
    target: &Path,
    max_bytes: u64,
    on_progress: &(dyn Fn(u8) + Send + Sync),
) -> Result<(), String> {
    use std::io::Write;

    let response = http_client(60 * 15)?
        .get(&file.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| format!("download request failed: {error}"))?;
    let total = response.content_length().unwrap_or(file.size_bytes).max(1);
    if total > max_bytes {
        return Err("language pack is too large".into());
    }
    libretracks_project::ensure_free_space(target, total, VOICE_SPACE_HEADROOM)
        .map_err(|error| error.to_string())?;

    let mut out = fs::File::create(target).map_err(|error| format!("create file: {error}"))?;
    let mut hasher = Sha256::new();
    let mut done: u64 = 0;
    let mut last = u8::MAX;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| format!("download stream error: {error}"))?;
        done += chunk.len() as u64;
        if done > max_bytes {
            return Err("language pack is too large".into());
        }
        hasher.update(&chunk);
        out.write_all(&chunk).map_err(|error| format!("write file: {error}"))?;
        let percent = (done.min(total) * 95 / total) as u8;
        if percent != last {
            last = percent;
            on_progress(percent);
        }
    }
    out.flush().map_err(|error| format!("write file: {error}"))?;
    if !hex(&hasher.finalize()).eq_ignore_ascii_case(&file.sha256) {
        return Err("language pack is damaged (checksum mismatch)".into());
    }
    Ok(())
}

/// The path inside the bank for a zip entry: `sections/verse.wav`, with or
/// without a wrapping folder. Anything else in the zip is ignored.
fn voice_entry_path(name: &str) -> Option<PathBuf> {
    let safe = super::pads::sanitized_entry_path(name)?;
    let parts: Vec<&str> = safe.iter().map(|part| part.to_str()).collect::<Option<_>>()?;
    let [.., folder, file] = parts.as_slice() else {
        return None;
    };
    (parts.len() <= 3
        && ["sections", "cues", "counts"].contains(folder)
        && !file.starts_with('.')
        && file.to_ascii_lowercase().ends_with(".wav"))
    .then(|| Path::new(folder).join(file))
}

/// Unpacks a voice zip into `target`. Every folder must have at least a clip.
fn extract_voice_zip(zip_path: &Path, target: &Path) -> Result<(), String> {
    let file = fs::File::open(zip_path).map_err(|error| format!("open zip: {error}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| format!("read zip: {error}"))?;
    let mut needed: u64 = 0;
    for index in 0..archive.len() {
        needed = needed.saturating_add(archive.by_index_raw(index).map_or(0, |entry| entry.size()));
    }
    if needed > MAX_VOICE_BYTES {
        return Err("language pack is too large".into());
    }
    libretracks_project::ensure_free_space(target, needed, VOICE_SPACE_HEADROOM)
        .map_err(|error| error.to_string())?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| format!("zip entry: {error}"))?;
        let Some(path) = voice_entry_path(entry.name()) else {
            continue;
        };
        let out_path = target.join(path);
        fs::create_dir_all(out_path.parent().unwrap_or(target))
            .map_err(|error| format!("create folder: {error}"))?;
        let mut out =
            fs::File::create(&out_path).map_err(|error| format!("create clip: {error}"))?;
        std::io::copy(&mut entry, &mut out).map_err(|error| format!("extract clip: {error}"))?;
    }
    if ["sections", "cues", "counts"].iter().any(|folder| !target.join(folder).is_dir()) {
        return Err("voice pack is incomplete".into());
    }
    Ok(())
}

/// Puts `from` where `to` is, keeping the old one until the new one is in.
fn replace_dir(from: &Path, to: &Path) -> Result<(), String> {
    let old = to.with_extension("old");
    let _ = fs::remove_dir_all(&old);
    let had_old = to.exists();
    if had_old {
        fs::rename(to, &old).map_err(|error| format!("replace voice: {error}"))?;
    }
    if let Err(error) = fs::rename(from, to) {
        if had_old {
            let _ = fs::rename(&old, to);
        }
        return Err(format!("install voice: {error}"));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

async fn install_texts(
    dir: &Path,
    code: &str,
    file: &ManifestFile,
    on_progress: &(dyn Fn(u8) + Send + Sync),
) -> Result<(), String> {
    let texts = dir.join("texts");
    fs::create_dir_all(&texts).map_err(|error| format!("create folder: {error}"))?;
    let partial = texts.join(format!("{code}.partial"));
    let result = async {
        download_verified(file, &partial, MAX_TEXTS_BYTES, on_progress).await?;
        let mut pack = read_json(&partial).ok_or("language pack is not valid JSON")?;
        if !pack.get("app").is_some_and(Value::is_object) {
            return Err("language pack has no texts".to_string());
        }
        // The disk is the authority on what is installed: stamp it here.
        pack["code"] = json!(code);
        pack["revision"] = json!(file.revision);
        fs::write(&partial, pack.to_string()).map_err(|error| format!("write texts: {error}"))?;
        fs::rename(&partial, texts.join(format!("{code}.json")))
            .map_err(|error| format!("install texts: {error}"))
    }
    .await;
    let _ = fs::remove_file(&partial);
    result
}

async fn install_voice(
    dir: &Path,
    code: &str,
    file: &ManifestFile,
    on_progress: &(dyn Fn(u8) + Send + Sync),
) -> Result<(), String> {
    let voices = dir.join("voices");
    let staging = voices.join(format!(".{code}.tmp"));
    let _ = fs::remove_dir_all(&staging);
    let bank = staging.join("bank");
    fs::create_dir_all(&bank).map_err(|error| format!("create folder: {error}"))?;
    let result = async {
        let zip = staging.join("voice.zip");
        download_verified(file, &zip, MAX_VOICE_BYTES, on_progress).await?;
        let target = voices.join(code);
        let revision = file.revision.clone();
        tauri::async_runtime::spawn_blocking(move || {
            extract_voice_zip(&zip, &bank)?;
            fs::write(bank.join("pack.json"), json!({ "revision": revision }).to_string())
                .map_err(|error| format!("write voice pack: {error}"))?;
            replace_dir(&bank, &target)
        })
        .await
        .map_err(|error| format!("unzip task failed: {error}"))?
    }
    .await;
    let _ = fs::remove_dir_all(&staging);
    result
}

// ── Keeping the rest of the app in step ──────────────────────────────────────

/// Hands the downloaded languages to a remote server that has just started.
pub(crate) fn publish_to_remote(app: &AppHandle, handle: &libretracks_remote::RemoteServerHandle) {
    if let Some(dir) = languages_dir(app) {
        handle.publish_languages(&remote_payload(
            &installed_text_packs(&dir),
            &installed_voices(&dir),
        ));
    }
}

/// Texts the backend shows itself (file dialogs) and what the remote serves.
/// Runs at startup and after every install or removal.
pub(crate) fn sync_installed(app: &AppHandle) {
    let Some(dir) = languages_dir(app) else {
        return;
    };
    if let Some(handle) = crate::remote::remote_handle(app) {
        publish_to_remote(app, &handle);
    }
    let packs = installed_text_packs(&dir);
    libretracks_core::guide_languages::set_downloaded(&guide_vocabulary(&packs).to_string());
    ui_text::set_downloaded_locales(
        packs.into_iter().map(|(code, mut pack)| (code, pack["app"].take())).collect(),
    );
}

/// What each downloaded language adds to "Analizar canción": the names it gives
/// the markers, which are what a guide says, plus its own `guide` words and
/// numbers if the pack has them (`guide_languages::set_downloaded`).
fn guide_vocabulary(packs: &[(String, Value)]) -> Value {
    let languages = packs.iter().map(|(code, pack)| {
        let mut words = serde_json::Map::new();
        let names = pack["app"]["transport"]["markerKind"].as_object();
        for (kind, name) in names.into_iter().flatten() {
            // Not said by a guide: a count is its numbers.
            if name.is_string() && !kind.starts_with("custom") && !kind.starts_with("count") {
                words.insert(kind.clone(), json!([name]));
            }
        }
        for (kind, said) in pack["guide"]["words"].as_object().into_iter().flatten() {
            let list = words.entry(kind.clone()).or_insert_with(|| json!([]));
            if let (Some(list), Some(said)) = (list.as_array_mut(), said.as_array()) {
                list.extend(said.iter().filter(|word| word.is_string()).cloned());
            }
        }
        let counts: Vec<&Value> = pack["guide"]["counts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|count| count.is_string())
            .collect();
        (code.clone(), json!({ "counts": counts, "words": words }))
    });
    Value::Object(languages.collect())
}

/// `GET /api/languages`: only what the remote needs, not the app's texts.
fn remote_payload(packs: &[(String, Value)], voices: &[(String, String)]) -> Value {
    json!({
        "languages": packs
            .iter()
            .map(|(code, pack)| json!({ "code": code, "remote": pack["remote"], "eq": pack["eq"] }))
            .collect::<Vec<_>>(),
        "voices": voices.iter().map(|(code, _)| code).collect::<Vec<_>>(),
    })
}

/// The recordings of the language in use changed on disk: load them again.
fn reload_voice_if_active(app: &AppHandle, code: &str) {
    let Ok(settings) = app.state::<AppSettingsStore>().current() else {
        return;
    };
    if settings.voice_guide_language != code {
        return;
    }
    if let Some((dir, lang)) = VoiceBanks::for_app(app).resolve(code) {
        let _ = app.state::<DesktopState>().audio.load_voice_guide_bank(&dir, &lang);
    }
}

// ── Commands ─────────────────────────────────────────────────────────────────

#[tauri::command]
pub async fn get_languages_catalog(app: AppHandle) -> Result<LanguagesCatalog, String> {
    let dir = require_languages_dir(&app)?;
    let manifest = fetch_manifest().await;
    let offline = manifest.is_err();
    let texts: Vec<(String, String)> = installed_text_packs(&dir)
        .into_iter()
        .map(|(code, pack)| {
            (code, pack["revision"].as_str().unwrap_or_default().to_string())
        })
        .collect();
    Ok(LanguagesCatalog {
        languages: build_catalog(
            &manifest.unwrap_or_default(),
            &texts,
            &installed_voices(&dir),
            ui_text::is_bundled_locale,
            |code| bundled_voice(&app, code),
        ),
        offline,
    })
}

#[tauri::command(async)]
pub fn get_installed_languages(app: AppHandle) -> InstalledLanguages {
    let Some(dir) = languages_dir(&app) else {
        return InstalledLanguages::default();
    };
    InstalledLanguages {
        texts: installed_text_packs(&dir).into_iter().map(|(_, pack)| pack).collect(),
        voices: installed_voices(&dir).into_iter().map(|(code, _)| code).collect(),
    }
}

/// Downloads (or updates) one half of a language and returns what is now
/// installed, so the frontend can start using it at once.
#[tauri::command]
pub async fn download_language(
    app: AppHandle,
    code: String,
    kind: LanguagePackKind,
) -> Result<InstalledLanguages, String> {
    check_code(&code)?;
    let dir = require_languages_dir(&app)?;
    let language = fetch_manifest()
        .await?
        .languages
        .into_iter()
        .find(|language| language.code == code)
        .ok_or_else(|| format!("language '{code}' not found in manifest"))?;
    let missing = || format!("language '{code}' not found in manifest");
    let on_progress = |percent| {
        let _ = app.emit(
            LANGUAGE_DOWNLOAD_PROGRESS_EVENT,
            LanguageDownloadProgressEvent { code: &code, kind, percent },
        );
    };
    match kind {
        LanguagePackKind::Texts => {
            install_texts(&dir, &code, &language.texts.ok_or_else(missing)?, &on_progress).await?;
        }
        LanguagePackKind::Voice => {
            install_voice(&dir, &code, &language.voice.ok_or_else(missing)?, &on_progress).await?;
            reload_voice_if_active(&app, &code);
        }
    }
    sync_installed(&app);
    Ok(get_installed_languages(app))
}

#[tauri::command(async)]
pub fn delete_language(
    app: AppHandle,
    code: String,
    kind: LanguagePackKind,
) -> Result<InstalledLanguages, String> {
    check_code(&code)?;
    let dir = require_languages_dir(&app)?;
    let removed = match kind {
        LanguagePackKind::Texts => fs::remove_file(dir.join("texts").join(format!("{code}.json"))),
        LanguagePackKind::Voice => fs::remove_dir_all(dir.join("voices").join(&code)),
    };
    match removed {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("remove language: {error}"));
        }
        _ => {}
    }
    if kind == LanguagePackKind::Voice {
        reload_voice_if_active(&app, &code);
    }
    sync_installed(&app);
    Ok(get_installed_languages(app))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn file(revision: &str) -> ManifestFile {
        ManifestFile {
            url: "https://example.test/x".into(),
            sha256: String::new(),
            revision: revision.into(),
            size_bytes: 10,
        }
    }

    fn owned(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn only_plain_language_codes_become_paths() {
        for code in ["uk", "pt-BR", "zh-Hans", "es-419", "fil"] {
            assert!(is_language_code(code), "{code}");
        }
        for code in ["", "u", "UK", "../uk", "uk/..", "uk\\x", "uk-", "uk.json", "C:"] {
            assert!(!is_language_code(code), "{code}");
        }
    }

    #[test]
    fn the_catalog_joins_the_manifest_with_the_disk() {
        let manifest = LanguagesManifest {
            languages: vec![
                ManifestLanguage { code: "uk".into(), progress: 100, texts: Some(file("2")), voice: Some(file("1")) },
                ManifestLanguage { code: "pt".into(), progress: 0, texts: None, voice: Some(file("1")) },
                ManifestLanguage { code: "../x".into(), progress: 100, texts: Some(file("1")), voice: None },
            ],
        };
        let catalog = build_catalog(
            &manifest,
            &owned(&[("uk", "1"), ("ru", "1")]),
            &[],
            |_| false,
            |code| code == "pt",
        );
        let codes: Vec<&str> = catalog.iter().map(|entry| entry.code.as_str()).collect();
        // `pt` is bundled, `../x` is not a code, `ru` left the manifest.
        assert_eq!(codes, ["ru", "uk"]);
        assert!(catalog[0].texts.installed && !catalog[0].texts.available);
        assert!(catalog[1].texts.outdated, "another revision is published");
        assert!(catalog[1].voice.available && !catalog[1].voice.installed);
    }

    #[test]
    fn a_text_pack_teaches_the_analysis_its_words() {
        let packs = vec![
            ("uk".to_string(), json!({ "app": {} })),
            (
                "fi".to_string(),
                json!({
                    "app": { "transport": { "markerKind": {
                        "chorus": "Kertosäe", "custom": "Oma", "count": "Laskenta"
                    } } },
                    "guide": { "counts": ["yksi", 2], "words": { "chorus": ["kertsi"] } },
                }),
            ),
        ];
        assert_eq!(
            guide_vocabulary(&packs),
            json!({
                "uk": { "counts": [], "words": {} },
                "fi": { "counts": ["yksi"], "words": { "chorus": ["Kertosäe", "kertsi"] } },
            })
        );
    }

    #[test]
    fn a_missing_voice_falls_back_to_english() {
        let temp = tempfile::tempdir().unwrap();
        let (bundled, downloaded) = (temp.path().join("bundled"), temp.path().join("downloaded"));
        for dir in [bundled.join("en"), bundled.join("es"), downloaded.join("uk")] {
            fs::create_dir_all(dir.join("sections")).unwrap();
        }
        let banks = VoiceBanks { bundled: Some(bundled.clone()), downloaded: Some(downloaded.clone()) };
        let at = |root: &Path, lang: &str| Some((root.to_str().unwrap().to_string(), lang.to_string()));
        assert_eq!(banks.resolve("es"), at(&bundled, "es"));
        assert_eq!(banks.resolve("uk"), at(&downloaded, "uk"));
        assert_eq!(banks.resolve("ko"), at(&bundled, "en"));
        assert_eq!(banks.resolve("../bundled/es"), at(&bundled, "en"));
    }

    #[test]
    fn a_voice_zip_only_leaves_its_clips_and_must_be_complete() {
        let temp = tempfile::tempdir().unwrap();
        let build = |names: &[&str]| {
            let path = temp.path().join("voice.zip");
            let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            for name in names {
                zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                zip.write_all(b"RIFF").unwrap();
            }
            zip.finish().unwrap();
            path
        };
        let target = temp.path().join("bank");
        let zip = build(&["uk/sections/verse.wav", "cues/build.wav", "uk\\counts\\1.wav", "README.md", "uk/evil/x.wav", "../sections/out.wav"]);
        extract_voice_zip(&zip, &target).unwrap();
        assert!(target.join("sections/verse.wav").is_file());
        assert!(target.join("cues/build.wav").is_file());
        assert!(target.join("counts/1.wav").is_file());
        assert!(!target.join("README.md").exists() && !target.join("evil").exists());
        assert!(!temp.path().join("sections").exists());

        let half = build(&["sections/verse.wav"]);
        assert!(extract_voice_zip(&half, &temp.path().join("half")).is_err());
    }

    /// A file served over HTTP, as the release assets are.
    async fn served(body: Vec<u8>, revision: &str) -> ManifestFile {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let sha256 = hex(&Sha256::digest(&body));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/pack", listener.local_addr().unwrap());
        let size_bytes = body.len() as u64;
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            }
        });
        ManifestFile { url, sha256, revision: revision.into(), size_bytes }
    }

    fn voice_zip(clip: &[u8]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for name in ["sections/verse.wav", "cues/build.wav", "counts/1.wav"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(clip).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn packs_download_update_and_reject_a_wrong_checksum() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let quiet = |_: u8| {};
        let verse = dir.join("voices/uk/sections/verse.wav");

        let texts = served(br#"{"app":{"a":"b"}}"#.to_vec(), "t1").await;
        install_texts(dir, "uk", &texts, &quiet).await.unwrap();
        let packs = installed_text_packs(dir);
        assert_eq!(packs[0].1["revision"], "t1");
        assert_eq!(packs[0].1["code"], "uk");

        install_voice(dir, "uk", &served(voice_zip(b"one"), "v1").await, &quiet).await.unwrap();
        install_voice(dir, "uk", &served(voice_zip(b"two"), "v2").await, &quiet).await.unwrap();
        assert_eq!(fs::read(&verse).unwrap(), b"two");
        assert_eq!(installed_voices(dir), owned(&[("uk", "v2")]));

        let mut damaged = served(voice_zip(b"three"), "v3").await;
        damaged.sha256 = "00".into();
        assert!(install_voice(dir, "uk", &damaged, &quiet).await.is_err());
        assert_eq!(fs::read(&verse).unwrap(), b"two", "the working voice stays");
        assert_eq!(fs::read_dir(dir.join("voices")).unwrap().count(), 1, "nothing left behind");
    }

    #[test]
    fn installed_packs_are_read_back_and_broken_ones_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let texts = temp.path().join("texts");
        fs::create_dir_all(&texts).unwrap();
        fs::write(texts.join("uk.json"), r#"{"code":"uk","revision":"1","app":{"a":"б"},"remote":{},"eq":{}}"#).unwrap();
        fs::write(texts.join("ru.json"), "{").unwrap();
        fs::write(texts.join("ko.partial"), "{}").unwrap();
        fs::create_dir_all(temp.path().join("voices/uk")).unwrap();
        fs::write(temp.path().join("voices/uk/pack.json"), r#"{"revision":"7"}"#).unwrap();
        fs::create_dir_all(temp.path().join("voices/.ko.tmp")).unwrap();

        let packs = installed_text_packs(temp.path());
        assert_eq!(packs.len(), 1);
        let voices = installed_voices(temp.path());
        assert_eq!(voices, owned(&[("uk", "7")]));
        let payload = remote_payload(&packs, &voices);
        assert_eq!(payload["voices"], json!(["uk"]));
        assert!(payload["languages"][0].get("app").is_none());
    }
}
