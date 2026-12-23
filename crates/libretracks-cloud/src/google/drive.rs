//! The Google Drive implementation of [`CloudStorage`].
//!
//! # Everything here is scoped to `drive.file`
//!
//! Which means every query below only ever sees files this app created. That is
//! not a filter we apply — Google simply does not return the rest — so there is
//! no risk of a wrong query exposing the user's other files, and equally no way
//! to find a file the user dropped into the folder by hand until they choose it
//! in Google's picker ([`super::oauth::picker_url`]). See the module note in
//! [`super`].
//!
//! # Why the upload is a state machine and not one POST
//!
//! The files are `.ltset` packages that routinely pass a gigabyte, and the
//! common case is a phone on mobile data. A single PUT that dies at 80% and
//! starts over is not a slow feature, it is an unusable one. Drive's resumable
//! protocol lets a broken transfer ask "how much did you get?" and carry on
//! from there, which is the only reason this works outside a desk.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use async_trait::async_trait;
use serde::Deserialize;

use crate::transfer::{self, net, ChunkPolicy, UploadPacer, PLATFORM_MAX_CHUNK};
use crate::{CancelFn, CloudError, CloudStorage, ProgressFn, Quota, RemoteFile, RemoteFolder};

/// Moved to the crate root once a second provider needed it; re-exported so
/// existing callers keep compiling.
pub use crate::AccessTokens;

const PROVIDER: &str = "Google Drive";

const GOOGLE_APIS: &str = "https://www.googleapis.com";
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";

/// Chunk rules for Drive's resumable upload.
///
/// Drive requires a multiple of 256 KiB for every chunk but the last. On
/// desktop the ceiling is deliberately high: Drive documents a single content
/// request as its fastest resumable-upload path, and the initial request stays
/// small enough to calibrate progress before committing to a large retry unit.
/// The body is streamed from disk, so a large chunk does not reserve that much
/// RAM.
const CHUNKS: ChunkPolicy = ChunkPolicy {
    alignment: 256 * 1024,
    min: 4 * 1024 * 1024,
    initial: 16 * 1024 * 1024,
    max: ChunkPolicy::align_down(256 * 1024, PLATFORM_MAX_CHUNK),
};

/// Folder ids resolved this run, so a folder is looked up at most once.
///
/// # Why a cache is required, not an optimisation
///
/// Drive listings are eventually consistent: a folder that was just created
/// does not show up in a search for a short while. Without this, a second
/// caller in that window searches, finds nothing, and creates a SECOND
/// `LibreTracks` folder — which is exactly what happened when the panel
/// refreshed both folder listings in parallel.
///
/// The mutex is held across the whole resolution on purpose. Serialising
/// concurrent resolvers is the point: the second one must wait and then find
/// the id in the cache rather than race the first to create a duplicate.
static FOLDER_IDS: OnceLock<tokio::sync::Mutex<HashMap<String, String>>> = OnceLock::new();

fn folder_cache() -> &'static tokio::sync::Mutex<HashMap<String, String>> {
    FOLDER_IDS.get_or_init(|| tokio::sync::Mutex::new(HashMap::new()))
}

/// Drop every cached id.
///
/// Must be called when the account changes: folder ids belong to the Drive they
/// came from, and reusing one against a different account writes into a folder
/// that is not there, or fails outright.
pub async fn forget_cached_folders() {
    folder_cache().lock().await.clear();
}

/// The names of the files chosen in Google's picker, by what became of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PickedFiles {
    /// In the app's folders: they show in its lists from now on.
    pub added: Vec<String>,
    /// Packages in some other folder of the user's Drive.
    pub elsewhere: Vec<String>,
    /// Not something LibreTracks opens.
    pub not_packages: Vec<String>,
}

pub struct DriveClient {
    http: reqwest::Client,
    tokens: Box<dyn AccessTokens>,
    /// Google's API host. Only tests point it elsewhere.
    base: String,
}

impl DriveClient {
    pub fn new(tokens: Box<dyn AccessTokens>) -> Result<Self, CloudError> {
        let http = reqwest::Client::builder()
            .build()
            .map_err(|e| CloudError::Network(e.to_string()))?;
        Ok(Self {
            http,
            tokens,
            base: GOOGLE_APIS.to_string(),
        })
    }

    fn files_url(&self) -> String {
        format!("{}/drive/v3/files", self.base)
    }

    fn upload_url(&self) -> String {
        format!("{}/upload/drive/v3/files", self.base)
    }

    async fn auth(&self) -> Result<String, CloudError> {
        Ok(format!("Bearer {}", self.tokens.access_token().await?))
    }

    /// Resolve `LibreTracks/<folder>`, creating either level if missing.
    ///
    /// Always searches before creating. The second device to connect must find
    /// the folder the first one made rather than starting its own — that is the
    /// whole point of the feature, and it works because a `drive.file` grant
    /// belongs to the OAuth client and user, not to an installation.
    ///
    /// Folders are addressed by id from here on. The user is free to rename or
    /// move `LibreTracks` in their Drive and everything keeps working; only
    /// trashing it forces a fresh one.
    /// Which of the files chosen in Google's picker will show in the app. The
    /// lists read the app's own folders, so a package kept anywhere else in the
    /// Drive is reported instead of silently missing.
    pub async fn check_picked(&self, ids: &[String]) -> Result<PickedFiles, CloudError> {
        let mut picked = PickedFiles::default();
        for id in ids {
            let response = self
                .http
                .get(format!("{}/{id}", self.files_url()))
                .header(reqwest::header::AUTHORIZATION, self.auth().await?)
                .query(&[("fields", "id,name,parents")])
                .send()
                .await
                .map_err(net)?;
            let file: FileEntry = transfer::parse(PROVIDER, response).await?;
            let name = file.name.unwrap_or_default();
            match RemoteFolder::for_path(Path::new(&name)) {
                None => picked.not_packages.push(name),
                Some(folder) => {
                    let home = self.folder_id(folder).await?;
                    if file.parents.contains(&home) {
                        picked.added.push(name);
                    } else {
                        picked.elsewhere.push(name);
                    }
                }
            }
        }
        Ok(picked)
    }

    pub async fn folder_id(&self, folder: RemoteFolder) -> Result<String, CloudError> {
        let key = folder.folder_name();
        let mut cache = folder_cache().lock().await;
        if let Some(id) = cache.get(key) {
            return Ok(id.clone());
        }

        let root = match cache.get(RemoteFolder::ROOT_NAME) {
            Some(id) => id.clone(),
            None => {
                let id = self
                    .find_or_create_folder(RemoteFolder::ROOT_NAME, None)
                    .await?;
                cache.insert(RemoteFolder::ROOT_NAME.to_string(), id.clone());
                id
            }
        };

        let id = self.find_or_create_folder(key, Some(&root)).await?;
        cache.insert(key.to_string(), id.clone());
        Ok(id)
    }

    async fn find_or_create_folder(
        &self,
        name: &str,
        parent: Option<&str>,
    ) -> Result<String, CloudError> {
        if let Some(found) = self.find_folder(name, parent).await? {
            return Ok(found);
        }
        self.create_folder(name, parent).await
    }

    async fn find_folder(
        &self,
        name: &str,
        parent: Option<&str>,
    ) -> Result<Option<String>, CloudError> {
        let response = self
            .http
            .get(self.files_url())
            .header(reqwest::header::AUTHORIZATION, self.auth().await?)
            .query(&[
                ("q", folder_search_query(name, parent)),
                ("fields", "files(id,createdTime)".to_string()),
                ("orderBy", "createdTime".to_string()),
                ("pageSize", "10".to_string()),
            ])
            .send()
            .await
            .map_err(net)?;

        let listing: FileListing = transfer::parse(PROVIDER, response).await?;
        // Oldest first, so two devices that raced and each made a folder still
        // converge on the same one instead of ping-ponging between them.
        Ok(listing.files.into_iter().next().map(|f| f.id))
    }

    async fn create_folder(&self, name: &str, parent: Option<&str>) -> Result<String, CloudError> {
        let mut body = serde_json::json!({ "name": name, "mimeType": FOLDER_MIME });
        if let Some(parent) = parent {
            body["parents"] = serde_json::json!([parent]);
        }

        let response = self
            .http
            .post(self.files_url())
            .header(reqwest::header::AUTHORIZATION, self.auth().await?)
            .query(&[("fields", "id")])
            .json(&body)
            .send()
            .await
            .map_err(net)?;

        let created: FileEntry = transfer::parse(PROVIDER, response).await?;
        Ok(created.id)
    }

    /// Open a resumable session and return the URI its chunks go to.
    async fn begin_upload(
        &self,
        folder_id: &str,
        remote_name: &str,
        replace: Option<&str>,
        total: u64,
    ) -> Result<String, CloudError> {
        // An update keeps the file's id and folder (Drive refuses `parents`
        // there) and stores the old content as a previous version.
        let (request, body) = match replace {
            Some(id) => (
                self.http.patch(format!("{}/{id}", self.upload_url())),
                serde_json::json!({ "name": remote_name }),
            ),
            None => (
                self.http.post(self.upload_url()),
                serde_json::json!({ "name": remote_name, "parents": [folder_id] }),
            ),
        };

        let response = request
            .header(reqwest::header::AUTHORIZATION, self.auth().await?)
            .header("X-Upload-Content-Length", total.to_string())
            .query(&[("uploadType", "resumable")])
            .json(&body)
            .send()
            .await
            .map_err(net)?;

        if !response.status().is_success() {
            return Err(transfer::provider_error(PROVIDER, response).await);
        }
        response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
            .ok_or_else(|| {
                CloudError::Network("Drive opened an upload session with no Location".into())
            })
    }
}

#[async_trait]
impl CloudStorage for DriveClient {
    fn provider_name(&self) -> &'static str {
        PROVIDER
    }

    async fn list(&self, folder: RemoteFolder) -> Result<Vec<RemoteFile>, CloudError> {
        let folder_id = self.folder_id(folder).await?;
        let mut files = Vec::new();
        let mut page_token: Option<String> = None;
        // Drive may cut a page short whatever the size asked for, so the only
        // sign of the end is a page with no token.
        loop {
            let mut query = vec![
                ("q", children_query(&folder_id)),
                (
                    "fields",
                    "nextPageToken,files(id,name,size,modifiedTime)".to_string(),
                ),
                ("orderBy", "modifiedTime desc".to_string()),
                ("pageSize", "1000".to_string()),
            ];
            if let Some(token) = page_token.take() {
                query.push(("pageToken", token));
            }
            let response = self
                .http
                .get(self.files_url())
                .header(reqwest::header::AUTHORIZATION, self.auth().await?)
                .query(&query)
                .send()
                .await
                .map_err(net)?;

            let listing: FileListing = transfer::parse(PROVIDER, response).await?;
            files.extend(listing.files.into_iter().map(|f| RemoteFile {
                id: f.id,
                name: f.name.unwrap_or_default(),
                // Drive reports size as a string, and omits it entirely for
                // folders and Google-native documents. Neither belongs here,
                // but defaulting to 0 keeps one odd entry from failing a list.
                size_bytes: f.size.and_then(|s| s.parse().ok()).unwrap_or(0),
                modified: f.modified_time,
            }));
            page_token = listing.next_page_token;
            if page_token.is_none() {
                return Ok(files);
            }
        }
    }

    async fn quota(&self) -> Result<Quota, CloudError> {
        let response = self
            .http
            .get(format!("{}/drive/v3/about", self.base))
            .header(reqwest::header::AUTHORIZATION, self.auth().await?)
            .query(&[("fields", "storageQuota")])
            .send()
            .await
            .map_err(net)?;

        let about: AboutResponse = transfer::parse(PROVIDER, response).await?;
        Ok(Quota {
            used_bytes: about.storage_quota.usage.and_then(|s| s.parse().ok()).unwrap_or(0),
            // Absent means an unlimited account; Drive omits the field rather
            // than sending a sentinel.
            limit_bytes: about.storage_quota.limit.and_then(|s| s.parse().ok()),
        })
    }

    async fn upload(
        &self,
        folder: RemoteFolder,
        local_path: &Path,
        remote_name: &str,
        replace: Option<&str>,
        progress: &ProgressFn,
        cancelled: &CancelFn,
    ) -> Result<RemoteFile, CloudError> {
        if cancelled() {
            return Err(CloudError::Cancelled);
        }
        let total = tokio::fs::metadata(local_path).await?.len();

        // Ask before spending an hour uploading. Drive counts Gmail and Photos
        // against the same allowance, so "it did not fit" is a routine answer
        // and the user deserves it up front rather than at 97%.
        let quota = self.quota().await?;
        if !quota.fits(total) {
            return Err(CloudError::QuotaExceeded {
                needed: total,
                free: quota.free_bytes().unwrap_or(0),
            });
        }

        let folder_id = self.folder_id(folder).await?;
        let session_uri = self
            .begin_upload(&folder_id, remote_name, replace, total)
            .await?;

        let mut offset: u64 = 0;
        let mut pacer = UploadPacer::new(CHUNKS);
        progress(0, total);

        loop {
            if cancelled() {
                return Err(CloudError::Cancelled);
            }
            let end = (offset + pacer.chunk_size()).min(total);
            let request = self
                .http
                .put(&session_uri)
                .header(
                    reqwest::header::CONTENT_RANGE,
                    content_range(offset, end, total),
                );
            let (response, request_elapsed) = transfer::send_chunk(
                request,
                local_path,
                offset,
                end - offset,
                total,
                &pacer,
                progress,
                cancelled,
            )
            .await?;

            let status = response.status().as_u16();
            match status {
                // 308: Drive has the chunk and wants the next one. It reports
                // how much it actually holds, which is authoritative — trusting
                // our own counter here is how a resumed upload silently
                // corrupts a file.
                308 => {
                    let next_offset = resume_offset(
                        response
                            .headers()
                            .get(reqwest::header::RANGE)
                            .and_then(|v| v.to_str().ok()),
                    )
                    .unwrap_or(end);
                    pacer.record(next_offset.saturating_sub(offset), request_elapsed);
                    offset = next_offset;
                    progress(offset, total);
                }
                200 | 201 => {
                    progress(total, total);
                    let done: FileEntry = transfer::parse(PROVIDER, response).await?;
                    return Ok(RemoteFile {
                        id: done.id,
                        name: remote_name.to_string(),
                        size_bytes: total,
                        modified: done.modified_time,
                    });
                }
                _ => return Err(transfer::provider_error(PROVIDER, response).await),
            }

            if offset >= total {
                // Every byte is up but Drive never answered 200. Rather than
                // loop forever, let the caller retry the whole upload.
                return Err(CloudError::Network(
                    "the upload finished without Drive confirming the file".into(),
                ));
            }
        }
    }

    async fn download(
        &self,
        file_id: &str,
        dest_path: &Path,
        progress: &ProgressFn,
        cancelled: &CancelFn,
    ) -> Result<(), CloudError> {
        let request = self
            .http
            .get(format!("{}/{file_id}", self.files_url()))
            .header(reqwest::header::AUTHORIZATION, self.auth().await?)
            .query(&[("alt", "media")]);
        let response = transfer::send_cancellable(request, cancelled).await?;
        if !response.status().is_success() {
            return Err(transfer::provider_error(PROVIDER, response).await);
        }
        transfer::stream_to_file(response, dest_path, progress, cancelled).await
    }

    async fn delete(&self, file_id: &str) -> Result<(), CloudError> {
        let response = self
            .http
            .delete(format!("{}/{file_id}", self.files_url()))
            .header(reqwest::header::AUTHORIZATION, self.auth().await?)
            .send()
            .await
            .map_err(net)?;

        if response.status().is_success() {
            Ok(())
        } else {
            Err(transfer::provider_error(PROVIDER, response).await)
        }
    }

    async fn trash(&self, file_id: &str) -> Result<(), CloudError> {
        let response = self
            .http
            .patch(format!("{}/{file_id}", self.files_url()))
            .header(reqwest::header::AUTHORIZATION, self.auth().await?)
            .json(&serde_json::json!({ "trashed": true }))
            .send()
            .await
            .map_err(net)?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(transfer::provider_error(PROVIDER, response).await)
        }
    }
}

// ---------------------------------------------------------------------------
// Pure helpers. Kept free of I/O so the fiddly parts are unit-testable: a
// malformed query or an off-by-one in a Content-Range is invisible until it
// corrupts a gigabyte upload.
// ---------------------------------------------------------------------------

/// Escape a value for Drive's query language, which delimits strings with
/// single quotes and escapes them with a backslash.
///
/// The folder names this crate uses contain nothing exotic, but a query built
/// by concatenation is a bug waiting for the first user-supplied name.
pub(crate) fn escape_query_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

/// Search for a folder by name, optionally within a parent.
pub(crate) fn folder_search_query(name: &str, parent: Option<&str>) -> String {
    let mut q = format!(
        "name = '{}' and mimeType = '{}' and trashed = false",
        escape_query_value(name),
        FOLDER_MIME
    );
    if let Some(parent) = parent {
        q.push_str(&format!(" and '{}' in parents", escape_query_value(parent)));
    }
    q
}

/// Everything inside a folder that has not been trashed.
pub(crate) fn children_query(folder_id: &str) -> String {
    format!(
        "'{}' in parents and trashed = false",
        escape_query_value(folder_id)
    )
}

/// `Content-Range` for a chunk covering `[start, end)` of `total` bytes.
///
/// The header is inclusive on both ends, so the last byte is `end - 1`. Getting
/// this wrong shifts every subsequent chunk and produces a file that uploads
/// "successfully" and is corrupt.
pub(crate) fn content_range(start: u64, end: u64, total: u64) -> String {
    format!("bytes {}-{}/{}", start, end - 1, total)
}

/// Read Drive's `Range: bytes=0-N` acknowledgement into the next write offset.
///
/// `N` is the last byte *stored*, so the next chunk starts at `N + 1`. A
/// missing or unparsable header yields `None` and the caller falls back to its
/// own position.
pub(crate) fn resume_offset(range_header: Option<&str>) -> Option<u64> {
    let raw = range_header?;
    let last = raw.rsplit('-').next()?.trim();
    last.parse::<u64>().ok().map(|n| n + 1)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileListing {
    #[serde(default)]
    next_page_token: Option<String>,
    #[serde(default)]
    files: Vec<FileEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileEntry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    modified_time: Option<String>,
    #[serde(default)]
    parents: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AboutResponse {
    storage_quota: StorageQuota,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StorageQuota {
    #[serde(default)]
    limit: Option<String>,
    #[serde(default)]
    usage: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_sizes_are_multiples_of_256_kib() {
        // Drive rejects any non-final chunk that is not, and the rejection is a
        // generic 400 that says nothing about why.
        assert_eq!(CHUNKS.min % CHUNKS.alignment, 0);
        assert_eq!(CHUNKS.initial % CHUNKS.alignment, 0);
        assert_eq!(CHUNKS.max % CHUNKS.alignment, 0);
    }

    #[test]
    fn content_range_is_inclusive_at_both_ends() {
        assert_eq!(content_range(0, 8_388_608, 20_000_000), "bytes 0-8388607/20000000");
        assert_eq!(
            content_range(8_388_608, 16_777_216, 20_000_000),
            "bytes 8388608-16777215/20000000"
        );
    }

    #[test]
    fn the_last_chunk_reaches_the_final_byte() {
        let total = 20_000_000;
        assert_eq!(content_range(16_777_216, total, total), "bytes 16777216-19999999/20000000");
    }

    #[test]
    fn a_single_byte_file_is_a_valid_range() {
        assert_eq!(content_range(0, 1, 1), "bytes 0-0/1");
    }

    #[test]
    fn resume_offset_is_the_byte_after_the_last_one_stored() {
        assert_eq!(resume_offset(Some("bytes=0-8388607")), Some(8_388_608));
        assert_eq!(resume_offset(Some("0-42")), Some(43));
    }

    #[test]
    fn a_missing_or_junk_range_header_yields_nothing() {
        assert_eq!(resume_offset(None), None);
        assert_eq!(resume_offset(Some("bytes=*/20000000")), None);
        assert_eq!(resume_offset(Some("")), None);
    }

    #[test]
    fn folder_search_scopes_to_folders_and_skips_the_trash() {
        let q = folder_search_query("LibreTracks", None);
        assert!(q.contains("name = 'LibreTracks'"));
        assert!(q.contains("mimeType = 'application/vnd.google-apps.folder'"));
        assert!(q.contains("trashed = false"));
        assert!(!q.contains("in parents"));
    }

    #[test]
    fn a_child_folder_search_is_scoped_to_its_parent() {
        let q = folder_search_query("Sessions", Some("root-id"));
        assert!(q.contains("name = 'Sessions'"));
        assert!(q.contains("'root-id' in parents"));
    }

    /// A quote in a name would otherwise close the string early and turn the
    /// rest into syntax, which Drive answers with an opaque 400.
    #[test]
    fn quotes_and_backslashes_are_escaped() {
        assert_eq!(escape_query_value("Rock'n'Roll"), "Rock\\'n\\'Roll");
        assert_eq!(escape_query_value("a\\b"), "a\\\\b");
        let q = folder_search_query("Rock'n'Roll", None);
        assert!(q.contains("name = 'Rock\\'n\\'Roll'"));
    }

    #[test]
    fn children_query_lists_only_live_files() {
        let q = children_query("folder-123");
        assert_eq!(q, "'folder-123' in parents and trashed = false");
    }

    /// Drive sends numbers as strings and omits `size` for folders. Both shapes
    /// have to survive, or one stray entry fails a whole listing.
    #[test]
    fn drive_string_numbers_and_absent_fields_parse() {
        let listing: FileListing = serde_json::from_str(
            r#"{"files":[
                {"id":"a","name":"Set.ltset","size":"1048576","modifiedTime":"2026-09-02T10:00:00Z"},
                {"id":"b","name":"Carpeta"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(listing.files.len(), 2);
        assert_eq!(listing.files[0].size.as_deref(), Some("1048576"));
        assert!(listing.files[1].size.is_none());
        assert!(listing.files[1].modified_time.is_none());
    }

    #[test]
    fn an_unlimited_account_has_no_limit_field() {
        let about: AboutResponse =
            serde_json::from_str(r#"{"storageQuota":{"usage":"12345"}}"#).unwrap();
        assert_eq!(about.storage_quota.usage.as_deref(), Some("12345"));
        assert!(about.storage_quota.limit.is_none());
    }

    // ── Against a fake Drive ────────────────────────────────────────────────

    use crate::test_server::{self, Response};

    struct FixedToken;

    #[async_trait]
    impl AccessTokens for FixedToken {
        async fn access_token(&self) -> Result<String, CloudError> {
            Ok("token".into())
        }
    }

    /// The folder ids are cached for the whole process, so every fake Drive
    /// here answers the same one to every folder search.
    async fn client_at(base: String) -> DriveClient {
        let mut client = DriveClient::new(Box::new(FixedToken)).unwrap();
        client.base = base;
        client
    }

    fn is_folder_search(target: &str) -> bool {
        target.starts_with("/drive/v3/files?") && target.contains("mimeType")
    }

    /// Only the first page used to be read: with enough songs the oldest ones
    /// vanished from the list.
    #[tokio::test]
    async fn a_listing_reads_every_page() {
        let base = test_server::serve(|req, _| match req.target.as_str() {
            t if is_folder_search(t) => Response::json(200, r#"{"files":[{"id":"folder"}]}"#),
            t if t.contains("pageToken=second") => {
                Response::json(200, r#"{"files":[{"id":"b","name":"Vieja.ltpkg","size":"2"}]}"#)
            }
            _ => Response::json(
                200,
                r#"{"nextPageToken":"second","files":[{"id":"a","name":"Nueva.ltpkg","size":"1"}]}"#,
            ),
        })
        .await;
        let files = client_at(base).await.list(RemoteFolder::Songs).await.unwrap();
        let ids: Vec<&str> = files.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
    }

    /// Updating keeps the id: a PATCH to that file, never a second one.
    #[tokio::test]
    async fn replacing_updates_the_same_file_and_a_plain_upload_makes_a_new_one() {
        let (local, _) = test_server::sample_file(1000);
        let base = test_server::serve(|req, base| match (req.method.as_str(), req.target.as_str()) {
            ("GET", t) if is_folder_search(t) => Response::json(200, r#"{"files":[{"id":"folder"}]}"#),
            ("GET", t) if t.starts_with("/drive/v3/about") => {
                Response::json(200, r#"{"storageQuota":{"usage":"0"}}"#)
            }
            ("PATCH", t) if t.starts_with("/upload/drive/v3/files/old?") => {
                let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                assert_eq!(body, serde_json::json!({ "name": "Song.ltpkg" }));
                Response::with_headers(200, "", &[("Location", &format!("{base}/session/old"))])
            }
            ("POST", t) if t.starts_with("/upload/drive/v3/files?") => {
                Response::with_headers(200, "", &[("Location", &format!("{base}/session/new"))])
            }
            ("PUT", t) if t.starts_with("/session/") => {
                Response::json(200, format!(r#"{{"id":"{}"}}"#, t.trim_start_matches("/session/")))
            }
            _ => Response::json(404, "{}"),
        })
        .await;
        let client = client_at(base).await;
        for (replace, id) in [(Some("old"), "old"), (None, "new")] {
            let done = client
                .upload(RemoteFolder::Songs, &local.0, "Song.ltpkg", replace, &|_, _| {}, &|| false)
                .await
                .unwrap();
            assert_eq!(done.id, id);
        }
    }

    #[tokio::test]
    async fn picked_files_are_told_apart_by_where_they_are() {
        let base = test_server::serve(|req, _| match req.target.split('?').next().unwrap() {
            "/drive/v3/files/in" => {
                Response::json(200, r#"{"id":"in","name":"tu-hijo-soy.ltpkg","parents":["folder"]}"#)
            }
            "/drive/v3/files/out" => {
                Response::json(200, r#"{"id":"out","name":"Otra.ltpkg","parents":["root"]}"#)
            }
            "/drive/v3/files/pdf" => {
                Response::json(200, r#"{"id":"pdf","name":"letra.pdf","parents":["folder"]}"#)
            }
            _ => Response::json(200, r#"{"files":[{"id":"folder"}]}"#),
        })
        .await;
        let ids = ["in", "out", "pdf"].map(String::from);
        let picked = client_at(base).await.check_picked(&ids).await.unwrap();
        assert_eq!(picked.added, ["tu-hijo-soy.ltpkg"]);
        assert_eq!(picked.elsewhere, ["Otra.ltpkg"]);
        assert_eq!(picked.not_packages, ["letra.pdf"]);
    }

    #[tokio::test]
    async fn trashing_never_deletes_for_good() {
        let base = test_server::serve(|req, _| match (req.method.as_str(), req.target.as_str()) {
            ("PATCH", "/drive/v3/files/x") if req.body == br#"{"trashed":true}"# => Response::json(200, "{}"),
            _ => Response::json(500, "{}"),
        })
        .await;
        client_at(base).await.trash("x").await.unwrap();
    }
}
