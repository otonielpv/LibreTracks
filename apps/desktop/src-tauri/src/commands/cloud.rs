//! Cloud transfer commands: sign in to the user's own Google Drive, OneDrive or
//! Dropbox and move `.ltpkg` / `.ltset` packages and `.lttemplate`
//! files in and out of it.
//!
//! LibreTracks stores nothing and hosts nothing. The files land in an account
//! the user owns, under a folder of the app's own with `Songs/`, `Sessions/` and
//! `Templates/` inside, reached with a token that never leaves this device. See
//! [`libretracks_cloud`] for the shape of all that.
//!
//! Every command but the status takes the provider's key (`google-drive`,
//! `onedrive`, `dropbox`). Several accounts can be connected at once, one per
//! provider, and each export or import says which one it is for.
//!
//! # These are explicit transfers, not sync
//!
//! Nothing here runs in the background and nothing reconciles. The user presses
//! upload or download and knows exactly what happened, which is why there are
//! no conflicts to resolve.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use libretracks_cloud::token::{TokenManager, TokenStore};
use libretracks_cloud::{CloudError, CloudProvider, CloudStorage, RemoteFolder};

use super::cloud_queue::{Direction, QueueState, TransferQueue, Turn};

const TRANSFER_PROGRESS_EVENT: &str = "cloud:transfer-progress";

/// Who is moving and who waits (`QueueState`), on every change.
const TRANSFER_QUEUE_EVENT: &str = "cloud:transfer-queue";

static NEXT_STAGING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

static TRANSFERS: OnceLock<TransferQueue> = OnceLock::new();

/// How long a sign-in may sit waiting for the browser.
///
/// Someone who closes the consent tab never comes back, and without a bound the
/// loopback listener would hold a task and a port for the life of the process.
#[cfg(not(target_os = "ios"))]
pub(crate) const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);

// ── DTOs ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudStatus {
    /// Stable key the other commands take: `google-drive`, `onedrive`, `dropbox`.
    pub provider: String,
    /// Product name, for display.
    pub name: String,
    /// Whether this build can talk to the provider at all.
    ///
    /// Separate from `connected` on purpose: a build without the OAuth client
    /// secret or id completes the whole consent screen and only then fails, so
    /// the UI must be able to hide or disable the provider up front rather
    /// than walking the user into that.
    pub configured: bool,
    pub connected: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudQuota {
    pub used_bytes: u64,
    /// `None` on an account with no ceiling.
    pub limit_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudFile {
    pub id: String,
    pub name: String,
    pub size_bytes: u64,
    pub modified: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferProgress {
    done_bytes: u64,
    total_bytes: u64,
    percent: u8,
    emitted_at_unix_ms: u128,
}

// ── Plumbing ─────────────────────────────────────────────────────────────────

fn describe(error: CloudError) -> String {
    error.to_string()
}

fn provider_from(key: &str) -> Result<CloudProvider, String> {
    CloudProvider::from_key(key).ok_or_else(|| format!("unknown cloud provider: {key}"))
}

/// The credential store for this platform.
///
/// Three different mechanisms behind one trait, because no single crate covers
/// them: `keyring` reaches Credential Manager, Keychain and Secret Service on
/// desktop but has no mobile backend at all, so Android goes through
/// `AndroidKeyStore` over JNI and iOS through its own Keychain.
///
/// A refresh token is standing authorisation to reach part of a real person's
/// cloud storage until they revoke it, which is why none of these is "a file
/// in app storage".
///
/// One entry per provider, named by its key, so disconnecting one account
/// never touches another's credentials.
fn token_store(app: &AppHandle, provider: CloudProvider) -> Result<Box<dyn TokenStore>, String> {
    token_store_for_key(app, provider.key())
}

/// The credential store entry `key` ("google-drive", "planning-center"), on
/// whatever store this platform has. Also used by the Planning Center account
/// (`commands::pco`), which is not a cloud provider but signs in the same way.
pub(crate) fn token_store_for_key(
    app: &AppHandle,
    key: &'static str,
) -> Result<Box<dyn TokenStore>, String> {
    // Only the iOS branch needs it; the others reach their store without one.
    let _ = app;
    #[cfg(target_os = "android")]
    {
        Ok(Box::new(
            crate::platform::android_token_store::AndroidTokenStore::new(key),
        ))
    }
    #[cfg(target_os = "ios")]
    {
        Ok(Box::new(crate::platform::ios_token_store::IosTokenStore::new(
            app.clone(),
            key,
        )))
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        Ok(Box::new(
            libretracks_cloud::keychain::KeychainTokenStore::new(key).map_err(describe)?,
        ))
    }
}

fn token_manager(app: &AppHandle, provider: CloudProvider) -> Result<TokenManager, String> {
    TokenManager::new(provider.oauth(), token_store(app, provider)?).map_err(describe)
}

fn storage(app: &AppHandle, provider: &str) -> Result<Box<dyn CloudStorage>, String> {
    let provider = provider_from(provider)?;
    let manager = token_manager(app, provider)?;
    provider.storage(Box::new(manager)).map_err(describe)
}

fn folder_from(name: &str) -> Result<RemoteFolder, String> {
    match name {
        "songs" => Ok(RemoteFolder::Songs),
        "sessions" => Ok(RemoteFolder::Sessions),
        "templates" => Ok(RemoteFolder::Templates),
        other => Err(format!("unknown cloud folder: {other}")),
    }
}

fn emit_progress(app: &AppHandle, done: u64, total: u64) {
    let percent = if total == 0 {
        0
    } else {
        ((done.min(total) * 100) / total) as u8
    };
    let payload = TransferProgress {
        done_bytes: done,
        total_bytes: total,
        percent,
        emitted_at_unix_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0),
    };
    if let Err(error) = app.emit(TRANSFER_PROGRESS_EVENT, payload) {
        eprintln!("[libretracks-cloud] failed to emit transfer progress: {error}");
    }
}

// ── Commands ─────────────────────────────────────────────────────────────────

/// Scratch directory for packages on their way to or from the cloud.
///
/// An upload has to be written somewhere before it can be sent, and a download
/// has to land somewhere before it can be imported. Neither is a file the user
/// ever sees or keeps, so neither is worth a location prompt in a flow they
/// experience as one step.
///
/// # Why the app cache dir and not the OS temp dir
///
/// Because on Android there is no OS temp dir to speak of: `/tmp` does not
/// exist and the root filesystem is read-only, so `temp_dir()` resolves to a
/// path the app cannot create — which is exactly how this failed on a real
/// device with `could not create the staging directory: Permission denied`.
/// The per-app cache directory is writable on every platform, and on Android
/// the system may reclaim it under pressure, which is the right behaviour for
/// files nobody keeps.
///
/// Each call gets a folder of its own: a package waiting for its turn must not
/// be overwritten by another one with the same name.
#[tauri::command]
pub async fn cloud_staging_dir(app: AppHandle) -> Result<String, String> {
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("no cache directory available: {e}"))?
        .join("cloud-staging")
        .join(format!(
            "{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos()),
            NEXT_STAGING.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ));
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not create the staging directory: {e}"))?;
    Ok(dir.to_string_lossy().into_owned())
}

/// Delete a staged package once its transfer is done.
///
/// These are whole `.ltset` packages — gigabytes, on devices that have little
/// room. Leaving them to whatever eventually clears the cache is not good
/// enough, so each flow drops its own file as soon as it is finished with it.
///
/// Refuses anything outside the staging directory: the path comes back from the
/// frontend, and a delete command that takes an arbitrary path is not something
/// to leave lying around.
#[tauri::command]
pub async fn cloud_discard_staged(app: AppHandle, path: String) -> Result<(), String> {
    let staging = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("no cache directory available: {e}"))?
        .join("cloud-staging");
    let target = PathBuf::from(&path);

    if !target.starts_with(&staging) {
        return Err("refusing to delete a file outside the staging directory".to_string());
    }
    match std::fs::remove_file(&target) {
        Ok(()) => {}
        // Already gone is the desired end state.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("could not delete the staged package: {e}")),
    }
    // Its own folder too. `remove_dir` only ever removes an empty one.
    if let Some(folder) = target.parent().filter(|folder| *folder != staging) {
        let _ = std::fs::remove_dir(folder);
    }
    Ok(())
}

/// Every provider this app knows, in display order, with its state.
///
/// Unconfigured ones are included rather than filtered out so the frontend can
/// decide how to present them; it hides them today.
#[tauri::command]
pub async fn cloud_status(app: AppHandle) -> Result<Vec<CloudStatus>, String> {
    Ok(CloudProvider::ALL
        .into_iter()
        .map(|provider| {
            let configured = provider.is_configured();
            let connected = configured
                && token_manager(&app, provider)
                    .map(|manager| manager.is_connected())
                    .unwrap_or(false);
            CloudStatus {
                provider: provider.key().to_string(),
                name: provider.display_name().to_string(),
                configured,
                connected,
            }
        })
        .collect())
}

/// Run the sign-in: open the system browser, catch the redirect, store the
/// token in the OS credential store.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn cloud_connect(app: AppHandle, provider: String) -> Result<(), String> {
    let provider = provider_from(&provider)?;
    desktop_sign_in(&app, provider, |session| {
        provider.oauth().authorization_url(session)
    })
    .await
    .map(|_| ())
}

/// What became of the files chosen in Google's picker, by name.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedCloudFiles {
    /// They show in the lists from now on.
    pub added: Vec<String>,
    /// Packages outside the app's folders, which the lists do not show.
    pub elsewhere: Vec<String>,
    pub not_packages: Vec<String>,
}

/// Let the user choose files of their Drive that LibreTracks did not upload,
/// in Google's own picker, so the app may see them. Desktop only: Google's
/// mobile picker is another mechanism.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub async fn cloud_pick_drive_files(app: AppHandle) -> Result<PickedCloudFiles, String> {
    use libretracks_cloud::google::{drive::DriveClient, oauth::picker_url};

    let provider = CloudProvider::GoogleDrive;
    let ids = desktop_sign_in(&app, provider, picker_url).await?;
    let picked = DriveClient::new(Box::new(token_manager(&app, provider)?))
        .map_err(describe)?
        .check_picked(&ids)
        .await
        .map_err(describe)?;
    Ok(PickedCloudFiles {
        added: picked.added,
        elsewhere: picked.elsewhere,
        not_packages: picked.not_packages,
    })
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub async fn cloud_pick_drive_files() -> Result<PickedCloudFiles, String> {
    Err("choosing files of Google Drive is only available on a computer".into())
}

/// Open `url_for`'s page in the browser, wait for the redirect and keep the
/// token. Returns the files chosen on the way, if the page had a picker.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn desktop_sign_in(
    app: &AppHandle,
    provider: CloudProvider,
    url_for: impl FnOnce(&libretracks_cloud::oauth::AuthSession) -> String,
) -> Result<Vec<String>, String> {
    use tauri_plugin_opener::OpenerExt;

    use libretracks_cloud::token::exchange_code;

    // Checked before anything is opened. Failing here shows a plain "cloud not
    // configured in this build"; failing after the consent screen shows an
    // opaque OAuth error to someone who already granted access.
    if !provider.is_configured() {
        return Err(format!(
            "this build has no {} OAuth credentials configured",
            provider.display_name()
        ));
    }

    let oauth = provider.oauth();
    let listener = provider.bind_loopback().await.map_err(describe)?;
    let session = provider
        .begin_sign_in(listener.port())
        .map_err(|e| e.to_string())?;

    app.opener()
        .open_url(url_for(&session), None::<&str>)
        .map_err(|e| format!("could not open the browser: {e}"))?;

    let params = tokio::time::timeout(SIGN_IN_TIMEOUT, listener.wait_for_redirect())
        .await
        .map_err(|_| "the sign-in timed out".to_string())?
        .map_err(describe)?;

    // Never skip. Anything running on this machine can reach the loopback
    // socket; only the flow that started this sign-in knows the state value.
    session
        .verify_state(&params.state)
        .map_err(|e| e.to_string())?;

    let token = exchange_code(oauth.as_ref(), &session, &params.code)
        .await
        .map_err(describe)?;

    // Whoever signed in may be another account, with other folder ids.
    provider.forget_cached_state().await;
    token_manager(app, provider)?
        .adopt(&token)
        .map_err(describe)?;
    Ok(params.picked_file_ids)
}

/// Where a sign-in in progress is waiting for its redirect.
///
/// The deep-link handler is registered ONCE at start-up rather than per
/// attempt: `on_open_url` has no way to unregister, so installing one each time
/// someone pressed Connect would pile up handlers for the life of the process.
/// A sign-in drops its sender here, the single handler finds it, and anything
/// arriving with no sign-in in flight is discarded.
#[cfg(any(target_os = "android", target_os = "ios"))]
static PENDING_REDIRECT: std::sync::OnceLock<
    std::sync::Mutex<Option<tokio::sync::oneshot::Sender<String>>>,
> = std::sync::OnceLock::new();

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn pending_redirect() -> &'static std::sync::Mutex<Option<tokio::sync::oneshot::Sender<String>>> {
    PENDING_REDIRECT.get_or_init(|| std::sync::Mutex::new(None))
}

/// Route OAuth redirects to whichever sign-in is waiting, and the network
/// session's QR link to `link::join_link`. Call once, at setup.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn register_deep_link_handler(app: &AppHandle) {
    use tauri_plugin_deep_link::DeepLinkExt;

    let handle = app.clone();
    app.deep_link().on_open_url(move |event| {
        let Some(url) = event.urls().first().map(|url| url.to_string()) else {
            return;
        };
        // The network session's QR shares this one handler (it cannot be
        // registered twice); it is not a redirect and must not consume one.
        if crate::link::join_link::offer(&handle, &url) {
            return;
        }
        // Taken, not cloned: a redirect is consumed once. A second link arriving
        // with nothing waiting is dropped, which is what should happen to a
        // stale one the system replays after the app was killed.
        if let Some(sender) = pending_redirect().lock().ok().and_then(|mut slot| slot.take()) {
            let _ = sender.send(url);
        }
    });
}

/// Show the consent page and wait for the redirect, as a raw URL. Shared by the
/// clouds and Planning Center.
///
/// iOS uses its own sign-in sheet over the app: App Review rejects sending the
/// user out to Safari (guideline 4, 1.20.0). The sheet hands the redirect back
/// itself, so neither the deep link nor a timeout is involved: it always ends,
/// at the latest when the user closes it.
#[cfg(target_os = "ios")]
pub(crate) async fn authorize_on_mobile(
    app: &AppHandle,
    authorization_url: String,
    redirect_uri: &str,
) -> Result<String, CloudError> {
    let scheme = redirect_uri.split(':').next().unwrap_or_default().to_string();
    libretracks_ios_folder_picker::web_auth(app.clone(), authorization_url, scheme)
        .await
        .map_err(CloudError::Network)?
        .ok_or(CloudError::Cancelled)
}

/// Android shows the page in a Custom Tab, the browser's own tab over the app
/// (not a WebView, so Google accepts it), and the redirect comes back as a deep
/// link, which also closes the tab. Without a browser that can do it, the page
/// opens in the system browser.
#[cfg(target_os = "android")]
pub(crate) async fn authorize_on_mobile(
    app: &AppHandle,
    authorization_url: String,
    _redirect_uri: &str,
) -> Result<String, CloudError> {
    use tauri_plugin_opener::OpenerExt;

    let (sender, receiver) = tokio::sync::oneshot::channel();
    // Replaces any abandoned attempt: the old receiver is gone, so its sender
    // would fail anyway, and leaving it would make THIS sign-in the one that
    // never receives anything.
    *pending_redirect()
        .lock()
        .map_err(|_| CloudError::Network("the deep link slot is poisoned".into()))? = Some(sender);

    let in_app = app
        .opener()
        .open_url(authorization_url.clone(), Some("inAppBrowser"))
        .is_ok();
    if !in_app {
        app.opener()
            .open_url(authorization_url, None::<&str>)
            .map_err(|e| CloudError::Network(format!("could not open the browser: {e}")))?;
    }

    let redirect = async {
        tokio::time::timeout(SIGN_IN_TIMEOUT, receiver)
            .await
            .map_err(|_| CloudError::Network("the sign-in timed out".into()))?
            .map_err(|_| CloudError::Network("the sign-in was interrupted".into()))
    };
    if !in_app {
        return redirect.await;
    }
    // `biased`: a redirect that arrived together with the return wins.
    tokio::select! {
        biased;
        result = redirect => result,
        _ = tab_closed() => Err(CloudError::Cancelled),
    }
}

/// Resolves once the app is back on screen after the Custom Tab covered it.
///
/// Closing the tab sends nothing, and without this the button would keep
/// waiting for [`SIGN_IN_TIMEOUT`]. The redirect also brings the app back, so
/// it gets a moment to arrive first.
#[cfg(target_os = "android")]
async fn tab_closed() {
    use crate::platform::android_visibility::app_in_background;

    const POLL: Duration = Duration::from_millis(250);
    const REDIRECT_GRACE: Duration = Duration::from_secs(3);
    while !app_in_background() {
        tokio::time::sleep(POLL).await;
    }
    while app_in_background() {
        tokio::time::sleep(POLL).await;
    }
    tokio::time::sleep(REDIRECT_GRACE).await;
}

/// Mobile signs in through a private URI scheme rather than a loopback socket,
/// which Google deprecated for the Android and iOS client types.
///
/// Never an embedded WebView: Google rejects one outright with
/// `disallowed_useragent`. See [`authorize_on_mobile`].
#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub async fn cloud_connect(app: AppHandle, provider: String) -> Result<(), String> {
    use libretracks_cloud::redirect::parse_redirect_str;
    use libretracks_cloud::token::exchange_code;

    let provider = provider_from(&provider)?;
    if !provider.is_configured() {
        return Err(format!(
            "this build has no {} OAuth credentials configured",
            provider.display_name()
        ));
    }
    let oauth = provider.oauth();
    // Port is ignored on mobile: the redirect is a private URI scheme, not a
    // socket. Passing 0 keeps one signature for every platform.
    let session = provider.begin_sign_in(0).map_err(|e| e.to_string())?;

    let raw = authorize_on_mobile(&app, oauth.authorization_url(&session), session.redirect_uri())
        .await
        .map_err(describe)?;

    let params = parse_redirect_str(&raw).map_err(describe)?;
    // Never skip. Only the flow that started this sign-in knows the state.
    session
        .verify_state(&params.state)
        .map_err(|e| e.to_string())?;

    let token = exchange_code(oauth.as_ref(), &session, &params.code)
        .await
        .map_err(describe)?;

    token_manager(&app, provider)?
        .adopt(&token)
        .map_err(describe)
}

/// Forget one provider's account. The others stay connected.
#[tauri::command]
pub async fn cloud_disconnect(app: AppHandle, provider: String) -> Result<(), String> {
    let provider = provider_from(&provider)?;
    // Drive's folder ids belong to the account they came from. Keeping them
    // across a sign-out would have the next account writing into ids that are
    // not its own.
    provider.forget_cached_state().await;
    token_manager(&app, provider)?
        .disconnect()
        .map_err(describe)
}

#[tauri::command]
pub async fn cloud_quota(app: AppHandle, provider: String) -> Result<CloudQuota, String> {
    let quota = storage(&app, &provider)?.quota().await.map_err(describe)?;
    Ok(CloudQuota {
        used_bytes: quota.used_bytes,
        limit_bytes: quota.limit_bytes,
        free_bytes: quota.free_bytes(),
    })
}

#[tauri::command]
pub async fn cloud_list(
    app: AppHandle,
    provider: String,
    folder: String,
) -> Result<Vec<CloudFile>, String> {
    let files = storage(&app, &provider)?
        .list(folder_from(&folder)?)
        .await
        .map_err(describe)?;
    Ok(files
        .into_iter()
        .map(|f| CloudFile {
            id: f.id,
            name: f.name,
            size_bytes: f.size_bytes,
            modified: f.modified,
        })
        .collect())
}

/// A transfer's turn in the line, telling the window what moves and what waits.
async fn transfer_turn(app: &AppHandle, name: &str, direction: Direction) -> Turn {
    let handle = app.clone();
    let notify = Arc::new(move |state: QueueState| {
        if let Err(error) = handle.emit(TRANSFER_QUEUE_EVENT, state) {
            eprintln!("[libretracks-cloud] failed to emit the transfer queue: {error}");
        }
    });
    TRANSFERS
        .get_or_init(TransferQueue::new)
        .turn(name, direction, notify)
        .await
}

/// Upload a local package, routed to `Songs`, `Sessions` or `Templates` by its extension.
#[tauri::command]
pub async fn cloud_upload(
    app: AppHandle,
    provider: String,
    local_path: String,
) -> Result<CloudFile, String> {
    upload_package(&app, &provider, &PathBuf::from(local_path), None).await
}

/// Upload a package after the transfers already in line. `replace` is the id
/// of the file it updates in place; `None` makes a new one.
pub(crate) async fn upload_package(
    app: &AppHandle,
    provider: &str,
    path: &Path,
    replace: Option<&str>,
) -> Result<CloudFile, String> {
    let folder = RemoteFolder::for_path(path)
        .ok_or_else(|| "only .ltpkg, .ltset and .lttemplate files can be uploaded".to_string())?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "the file has no usable name".to_string())?;

    let turn = Arc::new(transfer_turn(app, name, Direction::Upload).await);
    let cancelled = Arc::clone(&turn);
    let handle = app.clone();
    let uploaded = storage(app, provider)?
        .upload(
            folder,
            path,
            name,
            replace,
            &move |done, total| emit_progress(&handle, done, total),
            &move || cancelled.is_cancelled(),
        )
        .await
        .map_err(describe)?;

    Ok(CloudFile {
        id: uploaded.id,
        name: uploaded.name,
        size_bytes: uploaded.size_bytes,
        modified: uploaded.modified,
    })
}

/// Delete a file so that the user can still get it back from the provider's
/// website.
pub(crate) async fn trash_file(app: &AppHandle, provider: &str, file_id: &str) -> Result<(), String> {
    storage(app, provider)?.trash(file_id).await.map_err(describe)
}

/// Download a package into `dest_dir`, after the transfers already in line,
/// returning the local path it landed on.
#[tauri::command]
pub async fn cloud_download(
    app: AppHandle,
    provider: String,
    file_id: String,
    file_name: String,
    dest_dir: String,
    size_bytes: Option<u64>,
) -> Result<String, String> {
    // The name comes from the cloud, where it may hold a `/`: it must not be
    // able to choose the folder.
    let dest = PathBuf::from(dest_dir).join(libretracks_cloud::portable_name(&file_name));
    let turn = Arc::new(transfer_turn(&app, &file_name, Direction::Download).await);
    let cancelled = Arc::clone(&turn);
    // A set is often gigabytes: refuse up front rather than at 90% with the
    // OS's raw "No space left on device". The import that follows checks its
    // own extraction against what is left after this. Asked at its turn: the
    // transfers before it used up space too.
    if let Some(size) = size_bytes.filter(|size| *size > 0) {
        libretracks_project::ensure_file_fits_volume(&dest, size)
            .and_then(|()| libretracks_project::ensure_free_space(&dest, size, 64 * 1024 * 1024))
            .map_err(|error| error.to_string())?;
    }
    let handle = app.clone();
    storage(&app, &provider)?
        .download(
            &file_id,
            &dest,
            &move |done, total| emit_progress(&handle, done, total),
            &move || cancelled.is_cancelled(),
        )
        .await
        .map_err(describe)?;
    Ok(dest.to_string_lossy().into_owned())
}

/// Ask the active upload/download to abort; the next in line starts. It is
/// intentionally idempotent so a double-click or a completion racing the click
/// is harmless: the id keeps a late click from stopping the next one in line.
/// `async` keeps even this tiny mutex acquisition off the webview/main thread,
/// matching the invariant enforced for every non-dialog command in this app.
#[tauri::command(async)]
pub fn cloud_cancel_transfer(transfer_id: u64) -> Result<(), String> {
    if let Some(queue) = TRANSFERS.get() {
        queue.cancel(transfer_id);
    }
    Ok(())
}

#[tauri::command]
pub async fn cloud_delete(app: AppHandle, provider: String, file_id: String) -> Result<(), String> {
    storage(&app, &provider)?
        .delete(&file_id)
        .await
        .map_err(describe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_from_the_frontend_map_to_the_three_folders() {
        assert_eq!(folder_from("songs").unwrap(), RemoteFolder::Songs);
        assert_eq!(folder_from("sessions").unwrap(), RemoteFolder::Sessions);
        assert_eq!(folder_from("templates").unwrap(), RemoteFolder::Templates);
        assert!(folder_from("plantillas").is_err());
        assert!(folder_from("").is_err());
    }

    #[test]
    fn provider_keys_from_the_frontend_resolve() {
        assert_eq!(provider_from("google-drive").unwrap(), CloudProvider::GoogleDrive);
        assert_eq!(provider_from("onedrive").unwrap(), CloudProvider::OneDrive);
        assert_eq!(provider_from("dropbox").unwrap(), CloudProvider::Dropbox);
        assert!(provider_from("Google Drive").is_err());
    }
}
