//! Whole-session export/import as a single portable `.ltset` archive.
//!
//! Where [`crate::package`] bundles ONE region (song) for merging into an
//! existing session, this module bundles an ENTIRE session — every region,
//! track, clip, the library manifest, automation, and (in a full package) the
//! audio used by clips — so a set built on one machine opens unchanged on
//! another. This is the "create at home, play live elsewhere" flow, modelled
//! on Ableton's "Collect All and Save" but delivered as one zip.
//!
//! Two modes mirror the `.ltpkg` chooser:
//!   - **Light**: `session.ltsession` + sidecar files + waveforms. References
//!     audio by path — only reusable on the same machine.
//!   - **Full** (`include_audio`): also bundles the audio used by clips under
//!     `audio/`, making the set self-contained.
//!
//! The archive layout:
//! ```text
//! manifest.json                  format version + title + bundledAudio flag
//! session.ltsession              the full Song document (all regions)
//! sidecars/<name>                opaque project files (library.json, automation…)
//! audio/<file_name>              full packages only — audio referenced by clips
//! video/<song>/<file_name>       only with "include videos" — videos of clips and library
//! cache/waveforms/<name>.ltpeaks waveform peaks for instant open on the target
//! ```
//!
//! Videos (video plan, paso 12) travel independently of the audio mode: a
//! Light package can still carry them, and an Optimized one ships them as they
//! are (there is no "prepared" video). Mobile imports skip `video/` — phones
//! cannot play it and low-end ones already struggle with big packages — but
//! keep the clips in the document.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

use libretracks_core::Song;
use serde::{Deserialize, Serialize};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

use crate::song_store::{ProjectError, SONG_FILE_NAME};

/// Bumped when the on-disk shape of a `.ltset` changes in a non-additive way.
/// The importer rejects versions it doesn't understand rather than guessing.
const SESSION_PACKAGE_FORMAT_VERSION: u32 = 1;

/// How a package carries its audio.
///
/// Replaces the old `include_audio: bool`; the two original modes keep their
/// exact behaviour, and `Prepared` is the third.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPackageAudio {
    /// Light: reference audio by its existing path. Only reusable on the machine
    /// that exported it.
    Referenced,
    /// Full: bundle the original files, byte for byte.
    Original,
    /// Optimized: bundle audio already decoded to 16-bit PCM, so the receiving
    /// device plays it without decoding or resampling anything. Larger to
    /// transfer, dramatically faster to open on a phone.
    Prepared,
}

impl SessionPackageAudio {
    /// Whether audio travels inside the package at all.
    fn bundles_audio(self) -> bool {
        !matches!(self, SessionPackageAudio::Referenced)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionPackageManifest {
    format_version: u32,
    session_title: String,
    /// True when the package bundles the clip audio under `audio/`, making the
    /// set self-contained and portable to another machine.
    #[serde(default)]
    bundled_audio: bool,
    /// Set only by an Optimized export: the audio inside is already decoded PCM
    /// at this rate. The importer matches the engine to it, which is what turns
    /// "decode and resample 36 stems" into "open and play".
    ///
    /// Additive and optional: an older LibreTracks ignores it and still opens
    /// the package, because the payload is ordinary WAV either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prepared_sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prepared_format: Option<String>,
    /// True when `video/` carries the session's videos (paso 12). Additive:
    /// an older reader ignores the folder, and the v8 document inside is what
    /// stops it from opening (and re-saving) the session without its videos.
    #[serde(default)]
    bundled_video: bool,
    /// Present when this is a reference package (plan `reference-mode`).
    /// Additive: an older reader ignores it and opens a normal session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reference: Option<crate::reference::ReferenceMeta>,
}

/// A project file that travels alongside the session document but whose
/// contents this crate treats as opaque bytes (e.g. `library.json`,
/// `automation.ltautomation`). The caller names them so the crate stays
/// decoupled from the desktop app's sidecar set.
#[derive(Debug, Clone)]
pub struct SidecarFile {
    /// File name as it lives in the song dir, e.g. `"library.json"`.
    pub file_name: String,
}

#[derive(Debug, Clone)]
pub struct SessionPackageExport {
    pub output_path: PathBuf,
}

/// The decompressed payload of a `.ltset`, written into a fresh destination
/// song dir by [`extract_session_package`]. The caller opens this dir as a new
/// session — no merge into an existing one.
#[derive(Debug, Clone)]
pub struct ExtractedSessionPackage {
    /// The destination song dir the package was inflated into (the `.ltsession`
    /// lives directly inside it).
    pub song_dir: PathBuf,
    /// Absolute path to the inflated `session.ltsession`.
    pub song_file: PathBuf,
    pub session_title: String,
    pub bundled_audio: bool,
    /// Set when the package carries audio already decoded to PCM (an Optimized
    /// export). The opener matches the engine to this rate, which is what turns
    /// "decode and resample every source" into "open and play". `None` for
    /// Light and Full packages, and for anything written before the mode
    /// existed.
    pub prepared_sample_rate: Option<u32>,
    /// The package carried its videos (they are under `video/` unless the
    /// import skipped them, see [`ExtractOptions::skip_video`]).
    pub bundled_video: bool,
    /// Set when this is a reference package (plan `reference-mode`). The
    /// extraction already wrote `reference.json` into `song_dir`.
    pub reference: Option<crate::reference::ReferenceMeta>,
    /// The package carried videos and this import left them in the zip on
    /// purpose (plan video-mobile, paso 08): the session must not report them
    /// as missing.
    pub videos_left_out: bool,
}

/// The videos a package carries, read from the zip's central directory
/// without inflating anything (they are stored, not compressed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageVideoPayload {
    pub count: usize,
    pub bytes: u64,
}

/// How many videos a `.ltset` or `.ltpkg` carries and their size, before
/// deciding whether to import them (plan video-mobile, paso 08 §1). Both
/// formats keep them under `video/`.
pub fn package_video_payload<R: Read + io::Seek>(reader: R) -> Result<PackageVideoPayload, ProjectError> {
    let mut archive =
        ZipArchive::new(reader).map_err(crate::song_store::zip_error)?;
    let mut payload = PackageVideoPayload::default();
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(index) else {
            continue;
        };
        let name = normalize_zip_path(entry.name());
        if name.starts_with("video/") && !name.ends_with('/') {
            payload.count += 1;
            payload.bytes += entry.size();
        }
    }
    Ok(payload)
}

/// How an import treats optional payloads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtractOptions {
    /// Leave `video/` in the zip (mobile). The video clips stay in the
    /// document with their package paths.
    pub skip_video: bool,
}

// Free space lives in `disk_space`: the prepared-render store needs the same
// answer, and two copies of a platform `unsafe` block is one too many.
use crate::disk_space::free_space_bytes;

fn normalize_zip_path(file_path: &str) -> String {
    file_path.replace('\\', "/")
}

/// Headroom demanded on top of the package's uncompressed size before we start
/// writing. Extraction is not the last thing that touches this disk — the
/// engine's PCM cache lands here too — so filling the volume to the brim counts
/// as a failure even when the extraction itself would fit.
const EXTRACTION_HEADROOM_BYTES: u64 = 1024 * 1024 * 1024;

/// Refuse an extraction that cannot fit, BEFORE the first byte is written.
///
/// Previously the import discovered this halfway through and left a corrupt
/// half-extracted project behind. A real 2 GB set on a phone with 10 GB free
/// also consumed 4.91 GB once the audio cache followed, so "it fits" has to
/// mean "it fits with room to spare".
///
/// Pure function of its inputs so the policy is testable without a filesystem.
fn check_space_for_extraction(needed_bytes: u64, free_bytes: u64) -> Result<(), ProjectError> {
    crate::disk_space::check_free_space(needed_bytes, EXTRACTION_HEADROOM_BYTES, free_bytes)
}


#[cfg(not(any(windows, unix)))]
fn free_space_of_existing_dir(_dir: &Path) -> Option<u64> {
    None
}

fn report_progress(on_progress: &mut impl FnMut(usize, usize), done: u64, total: u64) {
    // The callback signature is (done, total) in usize; report bytes scaled to
    // KiB so a multi-GB set cannot overflow usize on a 32-bit target.
    const SCALE: u64 = 1024;
    on_progress((done / SCALE) as usize, (total / SCALE).max(1) as usize);
}

/// Copy one archive entry, yielding the disk periodically on handhelds.
///
/// A straight `io::copy` writes as fast as the device accepts, which on a
/// low-end eMMC saturates the I/O queue for minutes. During the import that
/// prompted this work the SYSTEM's own SQLite commit took 44 seconds, because
/// we had the disk. Yielding costs extraction time and buys the device staying
/// responsive — the difference between "this takes a while" and "the phone
/// rebooted".
///
/// Desktop keeps the straight `io::copy`: there the queue is not the problem.
fn copy_entry_yielding<R: Read, W: Write>(reader: &mut R, writer: &mut W) -> io::Result<u64> {
    #[cfg(not(target_os = "android"))]
    {
        io::copy(reader, writer)
    }

    #[cfg(target_os = "android")]
    {
        const CHUNK: usize = 256 * 1024;
        // Yield roughly every 8 MB: often enough that the queue drains, rarely
        // enough that the sleeps don't dominate the extraction.
        const YIELD_EVERY_BYTES: u64 = 8 * 1024 * 1024;

        let mut buffer = vec![0_u8; CHUNK];
        let mut total: u64 = 0;
        let mut since_yield: u64 = 0;
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                return Ok(total);
            }
            writer.write_all(&buffer[..read])?;
            total += read as u64;
            since_yield += read as u64;
            if since_yield >= YIELD_EVERY_BYTES {
                since_yield = 0;
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }
}

/// Remove a destination dir we created and then failed to fill.
///
/// Only ever called for a dir that did not exist before this extraction (the
/// caller rejects pre-existing destinations up front), so this cannot delete a
/// user's own folder. Failures are ignored: we are already returning an error.
fn discard_failed_extraction(target_song_dir: &Path) {
    let _ = fs::remove_dir_all(target_song_dir);
}

/// Reject zip entry names that try to escape the destination dir (absolute
/// paths, `..` traversal, drive letters). A `.ltset` may come from another
/// machine or person, so the inflater must not trust entry names blindly.
fn is_safe_relative_entry(name: &str) -> bool {
    let normalized = normalize_zip_path(name);
    if normalized.is_empty() {
        return false;
    }
    if normalized.starts_with('/') {
        return false;
    }
    // Windows drive-letter or UNC-ish prefixes.
    if normalized.contains(':') {
        return false;
    }
    !normalized
        .split('/')
        .any(|segment| segment == ".." || segment.is_empty())
}

/// One distinct audio source referenced by the session's clips, mapped to the
/// unique relative path it gets inside the package.
struct PlannedAudioSource {
    /// The clip's stored path, exactly as the waveform cache keys it (relative
    /// for copied audio, absolute for referenced) — passed verbatim to
    /// `load_or_generate_global_waveform`, which resolves it against `song_dir`.
    clip_path: String,
    /// Absolute path on disk, for reading bytes and locating the cache entry.
    source_abs: PathBuf,
    /// Collision-free relative path inside the package, e.g. `audio/Bass_1.mp3`
    /// or `audio/Bass_1-1.mp3` when a basename repeats. The clip's `file_path`
    /// is rewritten to THIS so a full package opens, portably, on any machine.
    relative_path: String,
}

/// Turn a song name into a folder name a filesystem and a zip both accept.
///
/// Keeps the name READABLE — accents, spaces and case survive, because the
/// point of these folders is that a human opening `audio/` can tell whose stems
/// are whose. Only what would break a path is removed: separators, the Windows
/// reserved characters, control codes, and leading/trailing dots or spaces
/// (Windows silently strips those, which would make the folder we wrote and the
/// folder we recorded disagree). `None` when nothing usable is left.
pub fn sanitize_audio_folder_name(name: &str) -> Option<String> {
    let cleaned = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect::<String>();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        return None;
    }
    // Long names are a portability hazard on Windows (MAX_PATH) once the
    // session folder, `audio/`, and the file name are added on top.
    Some(trimmed.chars().take(64).collect::<String>().trim().to_string())
        .filter(|name| !name.is_empty())
}

/// Allocate a collision-free `audio/[<folder>/]<name>` relative path for
/// `file_name`, suffixing `-1`, `-2`… on a name (case-insensitively) already
/// reserved. Folds case so a case-insensitive filesystem on the target doesn't
/// alias two distinct sources onto one file — see the library dedup rationale.
///
/// `folder` is the song the audio belongs to. Two songs that each ship a
/// `Bass.wav` then keep their own copy under their own folder instead of
/// becoming `Bass.wav` + `Bass-1.wav` in one flat heap where nobody can tell
/// which is which.
fn allocate_audio_relative_path(
    reserved_lower: &mut HashSet<String>,
    folder: Option<&str>,
    file_name: &str,
) -> String {
    allocate_package_relative_path(reserved_lower, "audio", folder, file_name)
}

/// [`allocate_audio_relative_path`] under any top-level folder (`audio`,
/// `video`).
pub(crate) fn allocate_package_relative_path(
    reserved_lower: &mut HashSet<String>,
    root: &str,
    folder: Option<&str>,
    file_name: &str,
) -> String {
    let path = Path::new(file_name);
    let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or("audio");
    let extension = path.extension().and_then(|v| v.to_str());

    let mut index = 0_u32;
    loop {
        let name = match (index, extension) {
            (0, Some(ext)) => format!("{stem}.{ext}"),
            (0, None) => stem.to_string(),
            (n, Some(ext)) => format!("{stem}-{n}.{ext}"),
            (n, None) => format!("{stem}-{n}"),
        };
        let candidate = match folder {
            Some(folder) => format!("{root}/{folder}/{name}"),
            None => format!("{root}/{name}"),
        };
        if reserved_lower.insert(candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

/// Every distinct audio path the session uses, once each, with the song folder
/// it belongs under: clips first (so their bundled names stay stable
/// regardless of the library), then the stored clips of arranged songs (the
/// original may use audio its current arrangement leaves out), then the
/// library — including assets no clip uses.
///
/// The library's own folder (what the user sees in the Library panel, set from
/// the region name when audio is dropped on a song) wins; a clip whose asset
/// was never filed falls back to the region it plays in.
///
/// Shared by the `.ltset` export and by collecting files into the session, so
/// both put the same audio under the same folder.
fn audio_source_entries(
    song: &Song,
    library: &[LibraryAudioEntry],
) -> Vec<(String, Option<String>)> {
    let library_folder_by_path = library_folder_by_path(library);
    let snapshot_entries = song
        .regions
        .iter()
        .filter_map(|region| region.structure.as_ref().map(|s| (region, s)))
        .flat_map(|(region, structure)| {
            structure.stored_clips().map(move |clip| {
                (
                    clip.file_path.clone(),
                    audio_folder_for_seconds(song, region.start_seconds),
                )
            })
        });
    let clip_entries = song
        .clips
        .iter()
        .map(|clip| {
            (
                clip.file_path.clone(),
                audio_folder_for_seconds(song, clip.timeline_start_seconds),
            )
        })
        .chain(snapshot_entries);
    let library_entries = library
        .iter()
        .map(|entry| (entry.path.clone(), None::<String>));
    let mut seen = HashSet::new();
    clip_entries
        .chain(library_entries)
        .filter(|(stored_path, _)| seen.insert(stored_path.clone()))
        .map(|(stored_path, region_folder)| {
            let folder = library_folder_by_path
                .get(&stored_path_key(&stored_path))
                .cloned()
                .or(region_folder);
            (stored_path, folder)
        })
        .collect()
}

/// [`audio_source_entries`] for videos: every video clip (current and stored in
/// an arrangement), then every video in the library, deduplicated by path.
fn video_source_entries(
    song: &Song,
    library: &[LibraryAudioEntry],
) -> Vec<(String, Option<String>)> {
    let library_folder_by_path = library_folder_by_path(library);
    let stored_entries = song
        .regions
        .iter()
        .filter_map(|region| region.structure.as_ref().map(|s| (region, s)))
        .flat_map(|(region, structure)| {
            structure.stored_video_clips().map(move |clip| {
                (
                    clip.file_path.clone(),
                    audio_folder_for_seconds(song, region.start_seconds),
                )
            })
        });
    let clip_entries = song
        .video_clips
        .iter()
        .map(|clip| {
            (
                clip.file_path.clone(),
                audio_folder_for_seconds(song, clip.timeline_start_seconds),
            )
        })
        .chain(stored_entries);
    let library_entries = library
        .iter()
        .map(|entry| (entry.path.clone(), None::<String>));
    let mut seen = HashSet::new();
    clip_entries
        .chain(library_entries)
        .filter(|(stored_path, _)| seen.insert(stored_path_key(stored_path)))
        .map(|(stored_path, region_folder)| {
            let folder = library_folder_by_path
                .get(&stored_path_key(&stored_path))
                .cloned()
                .or(region_folder);
            (stored_path, folder)
        })
        .collect()
}

/// [`audio_source_entries`] for the session in `song_dir`, library included.
pub(crate) fn audio_source_entries_for_session(
    song_dir: &Path,
    song: &Song,
) -> Vec<(String, Option<String>)> {
    audio_source_entries(song, &library_audio_paths(song_dir))
}

/// [`video_source_entries`] for the session in `song_dir`, library included.
pub(crate) fn video_source_entries_for_session(
    song_dir: &Path,
    song: &Song,
) -> Vec<(String, Option<String>)> {
    video_source_entries(song, &library_video_paths(song_dir))
}

fn library_folder_by_path(library: &[LibraryAudioEntry]) -> HashMap<String, String> {
    library
        .iter()
        .filter_map(|entry| {
            let folder = entry.folder.as_deref().and_then(sanitize_audio_folder_name)?;
            Some((stored_path_key(&entry.path), folder))
        })
        .collect()
}

/// Plan how each distinct audio source maps to a unique relative path inside the
/// package. Distinct sources with the same basename (common in a whole-session
/// set: several songs each with their own `Bass_1.mp3`) get suffixed so they
/// stay separate rather than colliding on one zip entry / one bundled file.
///
/// Covers the session's clips AND `library_paths` — library assets the user
/// imported but has not placed on the timeline yet. Those used to be skipped
/// (only clip audio was bundled), so a full package kept their ORIGINAL
/// absolute path and they read as missing on any other machine. Seen in the
/// field: a set built on Linux arrived on Windows with two assets still
/// pointing at `/var/home/bazzite/Descargas/...`. A "complete" package that
/// silently drops part of the library is not complete.
fn plan_audio_sources(
    song_dir: &Path,
    song: &Song,
    library: &[LibraryAudioEntry],
    audio_mode: SessionPackageAudio,
) -> Vec<PlannedAudioSource> {
    let mut reserved_lower = HashSet::new();
    let mut planned = Vec::new();

    for (stored_path, folder) in audio_source_entries(song, library) {
        // El nombre visible viene aparte del resolvedor: la ruta local de un
        // `content://` es `/proc/self/fd/7`, y usar su `file_name()` metería un
        // fichero llamado `7` dentro del paquete exportado.
        let (source_abs, resolved_name) =
            crate::asset_path::resolve_asset(song_dir, &stored_path);
        if resolved_name.is_empty() {
            continue;
        }
        let file_name = resolved_name.as_str();
        // In a Prepared package the payload is PCM, so the entry must end in
        // .wav — and the rename has to happen BEFORE the collision resolver
        // reserves the name, not after. A session holding both `Bass.mp3` and
        // `Bass.wav` (the mixed-format sets this app encourages) otherwise
        // renames the first onto the second and the zip rejects the duplicate,
        // surfacing as "could not decode this audio". This is the same
        // stem-across-extensions clash that already bit the waveform entries.
        let owned_name;
        let file_name = if matches!(audio_mode, SessionPackageAudio::Prepared) {
            owned_name = crate::prepared_audio::prepared_relative_path(file_name);
            owned_name.as_str()
        } else {
            file_name
        };
        let relative_path =
            allocate_audio_relative_path(&mut reserved_lower, folder.as_deref(), file_name);
        planned.push(PlannedAudioSource {
            clip_path: stored_path,
            source_abs,
            relative_path,
        });
    }
    planned
}

/// One distinct video (of a clip or of the library) and where it goes in the
/// package.
struct PlannedVideoSource {
    stored_path: String,
    source_abs: PathBuf,
    relative_path: String,
}

/// The videos the package carries: every video clip's file, then every video
/// in the library — including those no clip uses, the same lesson as the
/// audio ("a complete package that drops part of the library is not
/// complete"). Grouped by song like the audio; a file that does not exist is
/// left out (it stays a missing video on the other side, as it is here).
fn plan_video_sources(
    song_dir: &Path,
    song: &Song,
    library: &[LibraryAudioEntry],
) -> Vec<PlannedVideoSource> {
    let mut reserved_lower = HashSet::new();
    let mut planned = Vec::new();
    for (stored_path, folder) in video_source_entries(song, library) {
        let (source_abs, file_name) = crate::asset_path::resolve_asset(song_dir, &stored_path);
        if file_name.is_empty() || !source_abs.is_file() {
            continue;
        }
        let relative_path = allocate_package_relative_path(
            &mut reserved_lower,
            "video",
            folder.as_deref(),
            &file_name,
        );
        planned.push(PlannedVideoSource {
            stored_path,
            source_abs,
            relative_path,
        });
    }
    planned
}

/// The videos `library.json` lists (`videoAssets: [{ filePath, folderPath }]`).
fn library_video_paths(song_dir: &Path) -> Vec<LibraryAudioEntry> {
    let Ok(bytes) = fs::read(song_dir.join("library.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    value
        .get("videoAssets")
        .and_then(|assets| assets.as_array())
        .map(|assets| {
            assets
                .iter()
                .filter_map(|asset| {
                    let path = asset.get("filePath")?.as_str()?;
                    (!path.is_empty()).then(|| LibraryAudioEntry {
                        path: path.to_string(),
                        folder: asset
                            .get("folderPath")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// How many videos an export with `include_video` would carry and their size
/// in bytes, for the export dialog (a `stat` per file, nothing read).
pub fn session_video_payload(song_dir: &Path, song: &Song) -> (usize, u64) {
    let planned = plan_video_sources(song_dir, song, &library_video_paths(song_dir));
    let bytes = planned
        .iter()
        .filter_map(|source| fs::metadata(&source.source_abs).ok())
        .map(|metadata| metadata.len())
        .sum();
    (planned.len(), bytes)
}

/// Zip options for an audio or waveform entry, picked by its extension.
///
/// PCM (WAV/AIFF — and everything a Prepared export writes) is deflated: on
/// real multitrack stems it shrinks to ~60%, because silent stretches all but
/// vanish, and that is what makes a set fit in a Drive quota or on a pen drive.
/// Level 1 keeps nearly all of that (level 6 gets 57% instead of 60%) at three
/// times the speed. `.ltpeaks` deflate to ~45% too. Codecs that are already
/// compressed (mp3, m4a, ogg, flac…) are stored: deflating them only costs time.
/// Readers need nothing new — the `zip` crate inflates transparently, so
/// packages from this version open in every earlier one.
pub(crate) fn payload_entry_options(entry_name: &str) -> SimpleFileOptions {
    let extension = Path::new(entry_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let deflates = matches!(
        extension.as_deref(),
        Some("wav" | "wave" | "aif" | "aiff" | "aifc" | "ltpeaks")
    );
    if deflates {
        SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(1))
    } else {
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)
    }
}

/// Copy a (possibly multi-gigabyte) file into the zip without holding it in
/// memory, uncompressed. Zip64 when it needs it. `false` if it cannot be read.
pub(crate) fn write_file_entry<W: Write + io::Seek>(
    zip: &mut ZipWriter<W>,
    entry_name: &str,
    source: &Path,
) -> Result<bool, ProjectError> {
    let Ok(mut file) = File::open(source) else {
        return Ok(false);
    };
    let size = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(size >= u64::from(u32::MAX));
    zip.start_file(entry_name, options)
        .map_err(crate::song_store::zip_error)?;
    io::copy(&mut file, zip)?;
    Ok(true)
}

/// Comparable key for a path exactly as a clip or a library asset stores it
/// (relative or absolute): separators unified, case folded — audio lives on
/// case-insensitive filesystems in practice.
fn stored_path_key(stored_path: &str) -> String {
    normalize_zip_path(stored_path).to_lowercase()
}

/// The folder inside `audio/` that a clip's audio belongs under: the song it
/// plays in, sanitized for a filesystem. `None` when the clip sits outside
/// every region — that audio stays at the flat `audio/` root, which is also
/// what every session written before grouping existed looks like.
///
/// Shared by the package EXPORT and the `.ltpkg` IMPORT so both name the same
/// folder for the same song; two copies of this rule would drift and scatter
/// one song's stems across two folders.
pub fn audio_folder_for_seconds(song: &Song, seconds: f64) -> Option<String> {
    region_name_for_seconds(song, seconds)
        .as_deref()
        .and_then(sanitize_audio_folder_name)
}

/// Name of the song region playing at `seconds`, if any. The fallback for
/// grouping a clip whose audio was never filed into a library folder.
fn region_name_for_seconds(song: &Song, seconds: f64) -> Option<String> {
    song.regions
        .iter()
        .find(|region| seconds >= region.start_seconds && seconds < region.end_seconds)
        .map(|region| region.name.clone())
}

/// One audio path a session's `library.json` references, with the virtual
/// folder it was filed under (the song name, when the asset was dropped on one).
struct LibraryAudioEntry {
    path: String,
    folder: Option<String>,
}

/// The audio paths a session's `library.json` references, in file order.
///
/// Reads both shapes the sidecar has used: the current
/// `assets: [{ filePath, … }]` and the legacy `filePaths: ["…"]`. Best-effort —
/// a missing or unparseable sidecar yields an empty list, so the export falls
/// back to bundling clip audio only rather than failing.
fn library_audio_paths(song_dir: &Path) -> Vec<LibraryAudioEntry> {
    // The desktop crate owns LIBRARY_MANIFEST_FILE_NAME; the same name is used
    // verbatim below when the sidecar is bundled, so keep the two in step.
    let Ok(bytes) = fs::read(song_dir.join("library.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    let mut push = |path: &str, folder: Option<&str>| {
        if !path.is_empty() {
            paths.push(LibraryAudioEntry {
                path: path.to_string(),
                folder: folder.map(str::to_string),
            });
        }
    };
    if let Some(assets) = value.get("assets").and_then(|a| a.as_array()) {
        for asset in assets {
            if let Some(path) = asset.get("filePath").and_then(|v| v.as_str()) {
                push(path, asset.get("folderPath").and_then(|v| v.as_str()));
            }
        }
    }
    // Legacy shape: paths only, no folders.
    if let Some(file_paths) = value.get("filePaths").and_then(|a| a.as_array()) {
        for entry in file_paths {
            if let Some(path) = entry.as_str() {
                push(path, None);
            }
        }
    }
    paths
}

/// A comparable key for a source path: forward slashes, `\\?\`/`//?/` long-path
/// prefixes stripped, lowercased (audio libraries live on case-insensitive
/// filesystems in practice). Lets library assets match the planned clip sources
/// they came from even when the two were recorded with cosmetically different
/// spellings of the same path.
fn normalize_source_key(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('\\', "/");
    for prefix in ["//?/", "//./"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
        }
    }
    s.to_lowercase()
}

/// Rewrite a `library.json` so each asset that was bundled under `audio/` points
/// at that bundled path instead of the exporter's original (often absolute)
/// source path. Assets NOT bundled (library files no clip uses) keep their
/// original path. Returns None on parse failure so the caller falls back to the
/// verbatim bytes.
fn rewrite_library_for_package(
    bytes: &[u8],
    song_dir: &Path,
    bundled_by_source_abs: &HashMap<String, String>,
    bundled_video_by_stored_path: &HashMap<String, String>,
) -> Option<Vec<u8>> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let obj = value.as_object_mut()?;

    // Videos: `videoAssets: [{ filePath, folderPath, info }]`, keyed exactly as
    // the planner saw them.
    if let Some(videos) = obj.get_mut("videoAssets").and_then(|a| a.as_array_mut()) {
        for video in videos {
            if let Some(file_path) = video.get("filePath").and_then(|v| v.as_str()) {
                let target = bundled_video_by_stored_path
                    .get(&stored_path_key(file_path))
                    .cloned()
                    .unwrap_or_else(|| crate::package::absolute_reference(song_dir, file_path));
                video["filePath"] = serde_json::Value::String(target);
            }
        }
    }

    let remap = |file_path: &str| -> Option<String> {
        // Misma resolucion que uso el planificador, o la clave no coincide y el
        // clip se queda apuntando a un fichero que ya no esta donde dice.
        let source_abs = crate::asset_path::resolve_asset_path(song_dir, file_path);
        bundled_by_source_abs
            .get(&normalize_source_key(&source_abs))
            .cloned()
            // Not bundled: the path is all the destination gets, and one
            // relative to the exporting session points nowhere there.
            .or_else(|| Some(crate::package::absolute_reference(song_dir, file_path)))
    };

    // New-style: `assets: [{ filePath, folderPath }]`.
    if let Some(assets) = obj.get_mut("assets").and_then(|a| a.as_array_mut()) {
        for asset in assets {
            if let Some(file_path) = asset.get("filePath").and_then(|v| v.as_str()) {
                if let Some(bundled) = remap(file_path) {
                    asset["filePath"] = serde_json::Value::String(bundled);
                }
            }
        }
    }

    // Legacy: `filePaths: ["...", ...]`.
    if let Some(file_paths) = obj.get_mut("filePaths").and_then(|a| a.as_array_mut()) {
        for entry in file_paths {
            if let Some(file_path) = entry.as_str() {
                if let Some(bundled) = remap(file_path) {
                    *entry = serde_json::Value::String(bundled);
                }
            }
        }
    }

    serde_json::to_vec_pretty(&value).ok()
}

/// Export the whole session as a `.ltset` at `output_path`.
///
/// Always bundles the session document, the named sidecar files (those that
/// exist), and the waveform peaks for every clip's audio. When `include_audio`
/// is set, the audio used by clips is bundled too so the set is portable.
///
/// `cache_root` is the global decode/waveform cache; `song_dir` is the live
/// session folder; `song` is the in-memory session to serialize (so unsaved
/// edits are captured rather than whatever is on disk).
///
/// `on_progress(done, total)` fires once per processed clip audio (the bulk of
/// the work in a full package); it runs on the calling thread and must be cheap.
/// The desktop command runs this on a worker thread so it can emit live progress
/// to the UI for large sets.
pub fn export_session_as_package(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    sidecars: &[SidecarFile],
    output_path: &Path,
    include_audio: bool,
    on_progress: impl FnMut(usize, usize),
) -> Result<SessionPackageExport, ProjectError> {
    let audio_mode = if include_audio {
        SessionPackageAudio::Original
    } else {
        SessionPackageAudio::Referenced
    };
    export_session_as_package_with_audio(
        cache_root,
        song_dir,
        song,
        sidecars,
        output_path,
        audio_mode,
        on_progress,
    )
}

/// Export choosing how the audio travels. See [`SessionPackageAudio`].
pub fn export_session_as_package_with_audio(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    sidecars: &[SidecarFile],
    output_path: &Path,
    audio_mode: SessionPackageAudio,
    on_progress: impl FnMut(usize, usize),
) -> Result<SessionPackageExport, ProjectError> {
    export_session_as_package_with_options(
        cache_root,
        song_dir,
        song,
        sidecars,
        output_path,
        audio_mode,
        false,
        on_progress,
    )
}

/// Export choosing how the audio travels and whether the videos go inside
/// (`include_video`, paso 12). Without them, video paths stay as they are and
/// read as missing media on another machine, to relink there.
#[allow(clippy::too_many_arguments)]
pub fn export_session_as_package_with_options(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    sidecars: &[SidecarFile],
    output_path: &Path,
    audio_mode: SessionPackageAudio,
    include_video: bool,
    on_progress: impl FnMut(usize, usize),
) -> Result<SessionPackageExport, ProjectError> {
    export_session_as_package_with_reference(
        cache_root, song_dir, song, sidecars, output_path, audio_mode, include_video, None,
        on_progress,
    )
}

/// [`export_session_as_package_with_options`] stamping the manifest with
/// `reference` when this is a reference package.
#[allow(clippy::too_many_arguments)]
pub fn export_session_as_package_with_reference(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    sidecars: &[SidecarFile],
    output_path: &Path,
    audio_mode: SessionPackageAudio,
    include_video: bool,
    reference: Option<&crate::reference::ReferenceMeta>,
    on_progress: impl FnMut(usize, usize),
) -> Result<SessionPackageExport, ProjectError> {
    let result = write_session_package(
        cache_root,
        song_dir,
        song,
        sidecars,
        output_path,
        audio_mode,
        include_video,
        reference,
        on_progress,
    );
    remove_partial_output_on_error(&result, output_path);
    result
}

/// A failed export leaves no half-written package behind. On a phone the
/// output is a temp file the user never sees, and a 2 GB leftover from a
/// disk-full failure made every retry fail too.
pub(crate) fn remove_partial_output_on_error<T>(result: &Result<T, ProjectError>, output_path: &Path) {
    if result.is_err() {
        let _ = fs::remove_file(output_path);
    }
}

/// Headroom an export leaves on top of what it writes, so it does not fill the
/// volume to the last byte (the app keeps writing caches and autosaves).
const EXPORT_HEADROOM_BYTES: u64 = 256 * 1024 * 1024;

/// Roughly what bundling `source` costs in the package, BEFORE writing it.
///
/// Original ships the bytes as they are. Prepared ships 16-bit PCM: never more
/// than a 16/24/32-bit WAV or AIFF source, about twice a FLAC, and around five
/// times a lossy file at the bitrates people use for stems (256-320 kbps; lower
/// bitrates expand more, so this stays on the low side and only refuses what
/// clearly cannot fit). Deflate is ignored: PCM barely shrinks.
pub(crate) fn estimated_bundle_bytes(source: &Path, audio_mode: SessionPackageAudio) -> u64 {
    let size = fs::metadata(source).map(|metadata| metadata.len()).unwrap_or(0);
    match audio_mode {
        SessionPackageAudio::Referenced => 0,
        SessionPackageAudio::Original => size,
        SessionPackageAudio::Prepared => {
            let extension = source
                .extension()
                .and_then(|value| value.to_str())
                .map(str::to_ascii_lowercase);
            match extension.as_deref() {
                Some("wav" | "wave" | "aif" | "aiff" | "aifc") => size,
                Some("flac") => size.saturating_mul(2),
                _ => size.saturating_mul(5),
            }
        }
    }
}

/// Refuse an export that clearly will not fit where it is written.
///
/// `payload_bytes` is what goes into the package. A Prepared export also
/// stages each decoded source in the temp folder while it zips it, so the
/// largest one counts on top.
pub(crate) fn ensure_space_for_export(
    output_path: &Path,
    payload_bytes: u64,
    largest_staged_bytes: u64,
) -> Result<(), ProjectError> {
    // A pendrive in FAT cannot hold a package over 4 GiB however much room it
    // has; Windows reports that as "disk full", which sent users hunting for
    // space they already had.
    crate::disk_space::ensure_file_fits_volume(output_path, payload_bytes)?;
    crate::disk_space::ensure_free_space(
        output_path,
        payload_bytes.saturating_add(largest_staged_bytes),
        EXPORT_HEADROOM_BYTES,
    )
}

fn write_session_package(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    sidecars: &[SidecarFile],
    output_path: &Path,
    audio_mode: SessionPackageAudio,
    include_video: bool,
    reference: Option<&crate::reference::ReferenceMeta>,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<SessionPackageExport, ProjectError> {
    let include_audio = audio_mode.bundles_audio();
    // Filled in as sources are prepared; every source in a session shares one
    // rate in practice, and the first one decides what the manifest declares.
    let mut prepared_sample_rate: Option<u32> = None;


    // The manifest is written LAST: an Optimized export only learns the rate it
    // is carrying once it has decoded a source, and the importer needs that
    // rate to be honest. Entry order in a zip does not matter to readers.

    // Plan a unique in-package path for each distinct clip audio (resolving
    // basename collisions across songs). In a FULL package we rewrite the clips'
    // file_path to these relative paths so the set opens portably on any machine
    // — the audio is shipped under the same names. A LIGHT package keeps the
    // original (often absolute) paths and bundles no audio.
    // A FULL package must carry the library too, not just clip audio: an asset
    // the user imported but hasn't placed yet would otherwise keep its original
    // absolute path and read as missing on the target machine. A light package
    // bundles nothing, so there is no point planning library paths for it.
    let library_paths = if include_audio {
        library_audio_paths(song_dir)
    } else {
        Vec::new()
    };
    let planned = plan_audio_sources(song_dir, song, &library_paths, audio_mode);
    let relative_by_clip_path: HashMap<String, String> = planned
        .iter()
        .map(|source| (source.clip_path.clone(), source.relative_path.clone()))
        .collect();

    // The session document — serialized from the in-memory song via the same
    // versioned writer the app uses, so a freshly exported set is byte-for-byte
    // a valid session on open. For full packages we serialize a copy whose clips
    // point at the bundled `audio/<unique>` paths.
    let planned_videos = if include_video {
        plan_video_sources(song_dir, song, &library_video_paths(song_dir))
    } else {
        Vec::new()
    };
    let bundled_video_by_stored_path: HashMap<String, String> = planned_videos
        .iter()
        .map(|source| {
            (
                stored_path_key(&source.stored_path),
                source.relative_path.clone(),
            )
        })
        .collect();

    // Check the space BEFORE creating the file: a 3 GB song on a phone with
    // "8 GB free" used to run into the OS's raw "No space left on device"
    // halfway through.
    let mut payload_bytes: u64 = planned_videos
        .iter()
        .map(|video| fs::metadata(&video.source_abs).map(|m| m.len()).unwrap_or(0))
        .sum();
    let mut largest_staged_bytes: u64 = 0;
    for source in &planned {
        let bytes = estimated_bundle_bytes(&source.source_abs, audio_mode);
        payload_bytes = payload_bytes.saturating_add(bytes);
        if matches!(audio_mode, SessionPackageAudio::Prepared) {
            largest_staged_bytes = largest_staged_bytes.max(bytes);
        }
    }
    ensure_space_for_export(output_path, payload_bytes, largest_staged_bytes)?;

    let file = File::create(output_path)?;
    let mut zip = ZipWriter::new(file);
    let deflated =
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    // Audio and waveforms pick their own method by extension — see
    // `payload_entry_options`.

    // A light package references audio by path; a path relative to THIS
    // session (`audio/Bass.wav`) would be read against the destination folder
    // and every file would show as missing there. Point it at the source.
    let light_reference = |path: &str| crate::package::absolute_reference(song_dir, path);
    let session_json = {
        let mut portable = song.clone();
        if !include_audio {
            for clip in &mut portable.clips {
                clip.file_path = light_reference(&clip.file_path);
            }
            for structure in portable.structures_mut() {
                for clip in structure.stored_clips_mut() {
                    clip.file_path = light_reference(&clip.file_path);
                }
            }
        }
        if include_audio {
            for clip in &mut portable.clips {
                if let Some(relative_path) = relative_by_clip_path.get(&clip.file_path) {
                    clip.file_path = relative_path.clone();
                }
            }
            for structure in portable.structures_mut() {
                for clip in structure.stored_clips_mut() {
                    if let Some(relative_path) = relative_by_clip_path.get(&clip.file_path) {
                        clip.file_path = relative_path.clone();
                    }
                }
            }
        }
        for clip in &mut portable.video_clips {
            if let Some(relative_path) =
                bundled_video_by_stored_path.get(&stored_path_key(&clip.file_path))
            {
                clip.file_path = relative_path.clone();
            } else {
                clip.file_path = light_reference(&clip.file_path);
            }
        }
        for structure in portable.structures_mut() {
            for clip in structure.stored_video_clips_mut() {
                if let Some(relative_path) =
                    bundled_video_by_stored_path.get(&stored_path_key(&clip.file_path))
                {
                    clip.file_path = relative_path.clone();
                } else {
                    clip.file_path = light_reference(&clip.file_path);
                }
            }
        }
        crate::song_store::serialize_song_document(&portable)?
    };
    zip.start_file(SONG_FILE_NAME, deflated)
        .map_err(crate::song_store::zip_error)?;
    zip.write_all(session_json.as_bytes())?;

    // In a full package the library.json's asset paths must be rewritten to the
    // bundled `audio/<name>` paths too — otherwise the library keeps the
    // exporter's (often absolute, Windows) source paths and every asset reads as
    // "missing" on another machine even though the audio is right there in the
    // set. Keyed by the resolved source path, so an asset used by a clip maps to
    // the same bundled file the clip now points at.
    let bundled_by_source_abs: HashMap<String, String> = planned
        .iter()
        .map(|source| {
            (
                normalize_source_key(&source.source_abs),
                source.relative_path.clone(),
            )
        })
        .collect();

    // Opaque project sidecars (library.json, automation…). Missing ones are
    // simply skipped — a session may not have automation, for instance.
    for sidecar in sidecars {
        let source = song_dir.join(&sidecar.file_name);
        let Ok(bytes) = fs::read(&source) else {
            continue;
        };
        let bytes = if sidecar.file_name == "library.json" {
            let audio_map = if include_audio {
                bundled_by_source_abs.clone()
            } else {
                HashMap::new()
            };
            rewrite_library_for_package(
                &bytes,
                song_dir,
                &audio_map,
                &bundled_video_by_stored_path,
            )
            .unwrap_or(bytes)
        } else {
            bytes
        };
        zip.start_file(format!("sidecars/{}", sidecar.file_name), deflated)
            .map_err(crate::song_store::zip_error)?;
        zip.write_all(&bytes)?;
    }

    let mut written_waveform_entries = HashSet::new();
    // Videos count in the progress too: they are usually most of the bytes.
    let planned_total = planned.len() + planned_videos.len();
    for (index, video) in planned_videos.iter().enumerate() {
        on_progress(planned.len() + index + 1, planned_total);
        write_file_entry(&mut zip, &video.relative_path, &video.source_abs)?;
    }
    for (index, source) in planned.iter().enumerate() {
        // Report progress per source up front so every iteration counts, even
        // the ones that `continue` past a missing file or waveform below.
        on_progress(index + 1, planned_total);
        let PlannedAudioSource {
            clip_path,
            source_abs,
            relative_path,
        } = source;

        // Each planned source has a unique relative_path, so the audio entry
        // below can't collide (the `zip` crate rejects duplicate names as
        // "Duplicate filename"). The waveform entry needs its own care — see below.

        // Full packages bundle the source audio under its unique path so the set
        // opens on another machine without the originals. Independent of the
        // waveform below — a source we can't analyse for peaks should still ship.
        match audio_mode {
            SessionPackageAudio::Referenced => {}
            SessionPackageAudio::Original => {
                if let Ok(audio_bytes) = fs::read(source_abs) {
                    zip.start_file(relative_path.clone(), payload_entry_options(relative_path))
                        .map_err(crate::song_store::zip_error)?;
                    zip.write_all(&audio_bytes)?;
                }
            }
            SessionPackageAudio::Prepared => {
                // Decode once, here, so the receiving device never has to. A
                // source we cannot decode is skipped rather than failing the
                // whole export — same tolerance the Original path has for an
                // unreadable file.
                // Unique per CALL, not just per process+index: two exports
                // running at once (two tests in one binary, or a user exporting
                // while a background export finishes) otherwise pick the same
                // staging name, and the one that finishes first deletes the
                // other's file — the audio then silently never makes it into
                // the package.
                static STAGING_SEQUENCE: std::sync::atomic::AtomicU64 =
                    std::sync::atomic::AtomicU64::new(0);
                let staging = std::env::temp_dir().join(format!(
                    "libretracks-prepare-{}-{}-{}.wav",
                    std::process::id(),
                    STAGING_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    index
                ));
                let prepared = crate::prepared_audio::prepare_audio_to_wav(source_abs, &staging);
                // A full disk is not "this source is unreadable": skipping it
                // would ship a package with the audio silently missing.
                if let Err(ProjectError::Io(error)) = &prepared {
                    if crate::disk_space::is_disk_full(error) {
                        let _ = fs::remove_file(&staging);
                        return Err(prepared.unwrap_err());
                    }
                }
                if let Ok(info) = prepared {
                    prepared_sample_rate.get_or_insert(info.sample_rate);
                    if let Ok(prepared_bytes) = fs::read(&staging) {
                        zip.start_file(relative_path.clone(), payload_entry_options(relative_path))
                            .map_err(crate::song_store::zip_error)?;
                        zip.write_all(&prepared_bytes)?;
                    }
                }
                let _ = fs::remove_file(&staging);
            }
        }

        // Bundle the waveform so the set opens instantly on the target. Name the
        // `.ltpeaks` entry exactly as the loader will look for it on import — by
        // `waveform_cache_file_stem` of the clip's FINAL path (the rewritten
        // `relative_path` in a full package, the original path in a light one).
        // That stem already disambiguates: relative paths are unique here, and
        // absolute paths get a path-hash suffix. We must NOT name it by bare
        // `file_stem` — two distinct sources sharing a stem but differing only by
        // extension (e.g. `Guide.mp3` and `Guide.wav`) would both map to
        // `Guide.waveform.ltpeaks` and collide. The guard is belt-and-braces.
        let final_path = if include_audio {
            relative_path.clone()
        } else {
            light_reference(clip_path)
        };
        let waveform_stem = crate::waveform::waveform_cache_file_stem(Path::new(&final_path));
        let waveform_entry = format!("cache/waveforms/{waveform_stem}.waveform.ltpeaks");
        if !written_waveform_entries.insert(waveform_entry.clone()) {
            continue;
        }
        if crate::load_or_generate_global_waveform(cache_root, song_dir, Path::new(clip_path))
            .is_err()
        {
            continue;
        }
        let waveform_path = crate::global_waveform_file_path(cache_root, source_abs);
        let Ok(waveform_bytes) = fs::read(&waveform_path) else {
            continue;
        };
        let waveform_options = payload_entry_options(&waveform_entry);
        zip.start_file(waveform_entry, waveform_options)
            .map_err(crate::song_store::zip_error)?;
        zip.write_all(&waveform_bytes)?;
    }

    // Now that any preparation has happened, the manifest can state the truth
    // about what this package carries.
    let manifest = SessionPackageManifest {
        format_version: SESSION_PACKAGE_FORMAT_VERSION,
        session_title: song.title.clone(),
        bundled_audio: include_audio,
        prepared_sample_rate: match audio_mode {
            SessionPackageAudio::Prepared => prepared_sample_rate,
            _ => None,
        },
        prepared_format: match audio_mode {
            SessionPackageAudio::Prepared if prepared_sample_rate.is_some() => {
                Some("pcm_s16".to_string())
            }
            _ => None,
        },
        bundled_video: !planned_videos.is_empty(),
        reference: reference.cloned(),
    };
    zip.start_file("manifest.json", deflated)
        .map_err(crate::song_store::zip_error)?;
    zip.write_all(serde_json::to_vec_pretty(&manifest)?.as_slice())?;

    zip.finish()
        .map_err(crate::song_store::zip_error)?;
    Ok(SessionPackageExport {
        output_path: output_path.to_path_buf(),
    })
}

/// Inflate a `.ltset` into `target_song_dir` (which must not already exist as a
/// session — the caller creates a fresh project folder). Validates the manifest,
/// writes the session document, sidecars, bundled audio (full packages) and
/// waveform cache, then returns where everything landed so the caller can open
/// it as a new session.
///
/// `on_progress(done, total)` fires once per zip entry as it inflates; it runs
/// on the calling thread and must be cheap. The caller runs this WITHOUT the
/// session lock so the UI stays responsive while a large set decompresses.
pub fn extract_session_package(
    target_song_dir: &Path,
    package_path: &Path,
    on_progress: impl FnMut(usize, usize),
) -> Result<ExtractedSessionPackage, ProjectError> {
    let file = File::open(package_path)?;
    extract_session_package_from_reader(target_song_dir, file, on_progress)
}

/// Same extraction, from any seekable reader rather than a path.
///
/// Android hands us a `content://` URI, not a filesystem path, and the only
/// reason the import used to copy the whole `.ltset` into private storage first
/// was to produce something `File::open` would accept. For the set that
/// prompted this work that copy was 2.02 GiB written before extraction had
/// even started — half the I/O of the entire import, spent purely to satisfy an
/// argument type. See docs/plans/completed/android-low-end/04-import-sin-staging.md.
pub fn extract_session_package_from_reader<R: Read + io::Seek>(
    target_song_dir: &Path,
    reader: R,
    on_progress: impl FnMut(usize, usize),
) -> Result<ExtractedSessionPackage, ProjectError> {
    extract_session_package_from_reader_with_options(
        target_song_dir,
        reader,
        ExtractOptions::default(),
        on_progress,
    )
}

/// Extraction with [`ExtractOptions`] (mobile skips the videos).
pub fn extract_session_package_from_reader_with_options<R: Read + io::Seek>(
    target_song_dir: &Path,
    reader: R,
    options: ExtractOptions,
    on_progress: impl FnMut(usize, usize),
) -> Result<ExtractedSessionPackage, ProjectError> {
    // The destination is created by this call, so on failure it is ours to
    // remove: a half-extracted project is worse than none, because the user can
    // try to open it. `extract_session_package_off_lock` rejects a destination
    // that already exists, so nothing here can delete a folder of the user's.
    let existed_before = target_song_dir.exists();
    let result = extract_session_package_inner(target_song_dir, reader, options, on_progress);
    if result.is_err() && !existed_before {
        discard_failed_extraction(target_song_dir);
    }
    result
}

fn extract_session_package_inner<R: Read + io::Seek>(
    target_song_dir: &Path,
    reader: R,
    options: ExtractOptions,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<ExtractedSessionPackage, ProjectError> {
    let mut archive =
        ZipArchive::new(reader).map_err(crate::song_store::zip_error)?;

    let mut manifest_json = String::new();
    archive
        .by_name("manifest.json")
        .map_err(crate::song_store::zip_error)?
        .read_to_string(&mut manifest_json)?;
    let manifest: SessionPackageManifest = serde_json::from_str(&manifest_json)?;
    if manifest.format_version > SESSION_PACKAGE_FORMAT_VERSION {
        // A newer app wrote it: "update the app" is the actionable message.
        return Err(ProjectError::UnsupportedVersion(manifest.format_version));
    }

    fs::create_dir_all(target_song_dir.join("audio"))?;
    fs::create_dir_all(target_song_dir.join("cache").join("waveforms"))?;

    // The archive always carries the session under the canonical `session.ltsession`
    // entry, but on disk a project names its document after its folder (see
    // `create_song_at_path` / `save_project_as_to_path`). Inflate it under the
    // folder's name so an imported set is indistinguishable from one created
    // here; fall back to the canonical name if the folder has no usable name.
    let session_file_name = target_song_dir
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| format!("{name}.ltsession"))
        .unwrap_or_else(|| SONG_FILE_NAME.to_string());

    // Total uncompressed size, from the central directory — no decompression.
    // Checked against free space BEFORE the first byte is written: a set that
    // does not fit used to be discovered halfway through, leaving a corrupt
    // half-extracted project behind.
    let skipped_entry =
        |name: &str| options.skip_video && normalize_zip_path(name).starts_with("video/");
    let mut uncompressed_total: u64 = 0;
    let mut videos_left_out = false;
    for index in 0..archive.len() {
        if let Ok(entry) = archive.by_index_raw(index) {
            if !skipped_entry(entry.name()) {
                uncompressed_total += entry.size();
            } else if !entry.name().ends_with('/') {
                videos_left_out = true;
            }
        }
    }
    if let Some(free_bytes) = free_space_bytes(target_song_dir) {
        check_space_for_extraction(uncompressed_total, free_bytes)?;
    }

    let entry_total = archive.len();
    let mut found_session = false;
    // Progress is reported in BYTES, not entries: a set with 24 stems of 76 MB
    // and 30 sidecars of 1.4 MB makes an entry-counted percentage jump around
    // uselessly.
    let mut bytes_done: u64 = 0;
    for index in 0..entry_total {
        let mut zip_file = archive
            .by_index(index)
            .map_err(crate::song_store::zip_error)?;
        let entry_name = normalize_zip_path(zip_file.name());

        let entry_size = zip_file.size();

        // Mobile: videos stay in the zip (not counted in the total either).
        if skipped_entry(&entry_name) {
            continue;
        }

        // The manifest is already consumed; skip directory entries.
        if entry_name == "manifest.json" || entry_name.ends_with('/') {
            bytes_done += entry_size;
            report_progress(&mut on_progress, bytes_done, uncompressed_total);
            continue;
        }

        if !is_safe_relative_entry(&entry_name) {
            return Err(ProjectError::InvalidPackage(format!(
                "entrada de paquete no segura: {entry_name}"
            )));
        }

        // Map the archive path to its destination inside the new song dir.
        let destination = if entry_name == SONG_FILE_NAME {
            found_session = true;
            target_song_dir.join(&session_file_name)
        } else if let Some(name) = entry_name.strip_prefix("sidecars/") {
            target_song_dir.join(name)
        } else if let Some(name) = entry_name.strip_prefix("audio/") {
            target_song_dir.join("audio").join(name)
        } else if let Some(name) = entry_name.strip_prefix("video/") {
            target_song_dir.join("video").join(name)
        } else if let Some(name) = entry_name.strip_prefix("cache/waveforms/") {
            target_song_dir.join("cache").join("waveforms").join(name)
        } else {
            // Unknown top-level entry from a future/foreign writer — ignore it
            // rather than scattering files into the project root.
            bytes_done += entry_size;
            report_progress(&mut on_progress, bytes_done, uncompressed_total);
            continue;
        };

        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        // Stream the entry to disk instead of materializing it in a Vec: a
        // bundled stem can be hundreds of MB, and a full set holds dozens.
        let mut writer = BufWriter::new(File::create(&destination)?);
        copy_entry_yielding(&mut zip_file, &mut writer)?;
        writer.flush()?;
        bytes_done += entry_size;
        report_progress(&mut on_progress, bytes_done, uncompressed_total);
    }

    if !found_session {
        return Err(ProjectError::InvalidPackage(
            "el archivo .ltset no contiene una sesion (session.ltsession)".into(),
        ));
    }

    // A reference package turns the mode on in the session it becomes. A
    // sidecar `reference.json` (a reference session exported again) already did.
    if let Some(reference) = &manifest.reference {
        crate::reference::write_reference_file(target_song_dir, reference)?;
    }

    let song_file = target_song_dir.join(&session_file_name);
    // Validate the session document loads before we report success — a corrupt
    // set should fail here, not halfway through opening.
    let song = crate::load_song_from_file(&song_file)?;

    Ok(ExtractedSessionPackage {
        song_dir: target_song_dir.to_path_buf(),
        song_file,
        session_title: if manifest.session_title.is_empty() {
            song.title
        } else {
            manifest.session_title
        },
        bundled_audio: manifest.bundled_audio,
        // Only honour the declared rate when the package actually says it
        // carries PCM: a rate without a format is a package we do not
        // understand, and guessing would cost the user a needless conversion.
        prepared_sample_rate: match manifest.prepared_format.as_deref() {
            Some("pcm_s16") => manifest.prepared_sample_rate,
            _ => None,
        },
        bundled_video: manifest.bundled_video,
        reference: manifest.reference,
        videos_left_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::{Clip, Song, SongRegion, Track, TrackKind};

    fn track(id: &str, name: &str) -> Track {
        Track {
            eq: None,
            id: id.into(),
            name: name.into(),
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

    fn clip(id: &str, track_id: &str, file_path: &str, start: f64, duration: f64) -> Clip {
        Clip { owner_region_id: None,
            id: id.into(),
            track_id: track_id.into(),
            file_path: file_path.into(),
            timeline_start_seconds: start,
            source_start_seconds: 0.0,
            duration_seconds: duration,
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

    /// A two-song session so we can prove every region survives the round trip.
    /// Plan crossfade, paso 10 (C6): un `.ltset` de un medley con crossfade lo
    /// conserva y, al reimportarlo, la sesión es idéntica (forma de trabajo).
    #[test]
    fn a_set_package_keeps_the_crossfade_of_its_internal_joins() {
        let dir = tempfile::tempdir().expect("dir");
        let mut song = session();
        song.regions[0].medley = Some("M".into());
        song.regions[1].medley = Some("M".into());
        song.regions[1].crossfade_seconds = Some(4.0);
        libretracks_core::crossfade::expand_crossfades(&mut song);
        assert!(song.regions[1].start_seconds < song.regions[0].end_seconds);

        let package_path = dir.path().join("set.ltset");
        export_session_as_package_with_audio(
            dir.path(),
            dir.path(),
            &song,
            &[],
            &package_path,
            SessionPackageAudio::Referenced,
            |_, _| {},
        )
        .expect("export");
        let target = tempfile::tempdir().expect("target");
        let extracted =
            extract_session_package(&target.path().join("Set"), &package_path, |_, _| {})
                .expect("extract");
        let json = fs::read_to_string(&extracted.song_file).expect("session file");
        assert!(json.contains("crossfadeSeconds"), "la unión viaja");
        let loaded = crate::load_song_from_file(&extracted.song_file).expect("load");
        let spans = |s: &Song| {
            s.regions
                .iter()
                .map(|r| (r.id.clone(), r.start_seconds, r.end_seconds, r.crossfade_seconds))
                .collect::<Vec<_>>()
        };
        assert_eq!(spans(&loaded), spans(&song));
    }

    fn session() -> Song {
        Song {
            id: "set".into(),
            title: "Mi Set".into(),
            artist: None,
            key: None,
            bpm: 120.0,
            time_signature: "4/4".into(),
            duration_seconds: 60.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions: vec![
                region("r1", "Cancion 1", 0.0, 30.0),
                region("r2", "Cancion 2", 30.0, 60.0),
            ],
            tracks: vec![track("t1", "Click")],
            clips: vec![
                clip("c1", "t1", "audio/one.wav", 0.0, 10.0),
                clip("c2", "t1", "audio/two.wav", 30.0, 10.0),
            ],
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![],
        }
    }

    fn write_session_dir(dir: &Path) {
        fs::create_dir_all(dir.join("audio")).expect("audio dir");
        fs::write(dir.join("audio").join("one.wav"), b"RIFF....one").expect("one");
        fs::write(dir.join("audio").join("two.wav"), b"RIFF....two").expect("two");
        // Opaque sidecars the package must carry verbatim.
        fs::write(dir.join("library.json"), br#"{"assets":[]}"#).expect("library");
        fs::write(dir.join("automation.ltautomation"), b"AUTO").expect("automation");
    }

    /// Like [`write_session_dir`], but the audio is REAL WAV rather than the
    /// `b"RIFF....one"` placeholder. The Optimized export decodes what it
    /// bundles, so it needs something a decoder will accept.
    fn write_session_dir_with_real_audio(dir: &Path) {
        write_session_dir(dir);
        for name in ["one.wav", "two.wav"] {
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 44_100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let path = dir.join("audio").join(name);
            let mut writer = hound::WavWriter::create(&path, spec).expect("create wav");
            for frame in 0..256 {
                writer.write_sample((frame % 500) as i16).expect("l");
                writer.write_sample((frame % 300) as i16).expect("r");
            }
            writer.finalize().expect("finalize");
        }
    }

    fn sidecars() -> Vec<SidecarFile> {
        vec![
            SidecarFile {
                file_name: "library.json".into(),
            },
            SidecarFile {
                file_name: "automation.ltautomation".into(),
            },
        ]
    }

    /// A full package must bundle library assets that NO clip uses, and rewrite
    /// their paths — otherwise they keep the exporter's absolute path and read
    /// as missing on any other machine.
    ///
    /// Reproduces a real report: a set exported on Linux arrived on Windows with
    /// two library assets still pointing at
    /// `/var/home/bazzite/Descargas/MULTITRACKS/...`. Only clip audio was
    /// planned for bundling, so a library file the user had imported but not yet
    /// placed on the timeline was silently left out of a package the UI calls
    /// "Complete".
    #[test]
    fn full_export_bundles_library_assets_no_clip_uses() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);

        // A library asset OUTSIDE the session folder, referenced by an absolute
        // path and used by no clip — exactly the shape that went missing.
        let outside = tempfile::tempdir().expect("outside");
        let orphan = outside.path().join("Alto.mp3");
        fs::write(&orphan, b"ID3....alto").expect("orphan asset");
        let orphan_abs = orphan.to_string_lossy().replace('\\', "/");
        fs::write(
            song_dir.join("library.json"),
            serde_json::to_vec(&serde_json::json!({
                "assets": [{ "filePath": orphan_abs, "folderPath": "Reckless" }],
                "filePaths": [orphan_abs],
            }))
            .expect("library json"),
        )
        .expect("library");

        let song = session();
        let package_path = song_dir.join("set.ltset");
        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            true,
            |_, _| {},
        )
        .expect("export full");

        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Imported");
        extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");

        // The asset travelled — under the folder it was filed in, so the
        // package says which song it belongs to.
        let bundled = dest_dir.join("audio").join("Reckless").join("Alto.mp3");
        assert!(
            bundled.exists(),
            "a library asset no clip uses must still be bundled in a full package"
        );

        // ...and library.json points at the bundled copy, not the exporter's
        // absolute path (which does not exist on the target machine).
        let library: serde_json::Value =
            serde_json::from_slice(&fs::read(dest_dir.join("library.json")).expect("library"))
                .expect("library json");
        let asset_path = library["assets"][0]["filePath"]
            .as_str()
            .expect("asset path");
        assert_eq!(asset_path, "audio/Reckless/Alto.mp3");
        assert_eq!(
            library["filePaths"][0].as_str().expect("legacy path"),
            "audio/Reckless/Alto.mp3"
        );
    }

    #[test]
    fn audio_folder_follows_the_song_the_clip_plays_in() {
        let song = session();

        assert_eq!(
            audio_folder_for_seconds(&song, 0.0).as_deref(),
            Some("Cancion 1")
        );
        // The boundary belongs to the song that starts there, not the one that
        // ends there — a clip at 30.0 is song 2's.
        assert_eq!(
            audio_folder_for_seconds(&song, 30.0).as_deref(),
            Some("Cancion 2")
        );
        // Audio parked outside every region keeps the flat root, which is what
        // every session written before grouping existed looks like.
        assert_eq!(audio_folder_for_seconds(&song, 90.0), None);
    }

    #[test]
    fn folder_names_survive_accents_but_not_path_characters() {
        // Readability is the point: accents, spaces and case stay.
        assert_eq!(
            sanitize_audio_folder_name("Poema de Salvación").as_deref(),
            Some("Poema de Salvación")
        );
        // Anything that would break a path is dropped, not escaped.
        assert_eq!(
            sanitize_audio_folder_name("AC/DC: Live?").as_deref(),
            Some("ACDC Live")
        );
        // Windows strips trailing dots and spaces, so the folder we write and
        // the one we record would disagree; trim them ourselves.
        assert_eq!(
            sanitize_audio_folder_name(" Intro. ").as_deref(),
            Some("Intro")
        );
        // Nothing usable left -> no folder, audio stays at the root.
        assert_eq!(sanitize_audio_folder_name("///"), None);
        assert_eq!(sanitize_audio_folder_name("   "), None);
    }

    /// Every song's audio ships under a folder named after the song, so two
    /// songs that each have a `Bajo.wav` stay apart AND stay identifiable.
    ///
    /// Flat `audio/` made them `Bajo.wav` + `Bajo-1.wav`, and nothing on disk
    /// said which was whose — the state a user hit after importing a set and
    /// then trying to clean up one song's files.
    #[test]
    fn full_export_groups_each_songs_audio_under_its_own_folder() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);

        // Two DIFFERENT files that share a basename, one per song.
        let stems = tempfile::tempdir().expect("stems");
        let first = stems.path().join("uno").join("Bajo.wav");
        let second = stems.path().join("dos").join("Bajo.wav");
        for (path, bytes) in [(&first, b"RIFF....bajo-uno"), (&second, b"RIFF....bajo-dos")] {
            fs::create_dir_all(path.parent().expect("parent")).expect("stem dir");
            fs::write(path, bytes).expect("stem");
        }

        let mut song = session();
        song.clips = vec![
            clip(
                "c1",
                "t1",
                &first.to_string_lossy().replace(char::from(92u8), "/"),
                0.0,
                10.0,
            ),
            clip(
                "c2",
                "t1",
                &second.to_string_lossy().replace(char::from(92u8), "/"),
                30.0,
                10.0,
            ),
        ];

        let package_path = song_dir.join("set.ltset");
        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            true,
            |_, _| {},
        )
        .expect("export full");

        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Imported");
        extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");

        let from_first = dest_dir.join("audio").join("Cancion 1").join("Bajo.wav");
        let from_second = dest_dir.join("audio").join("Cancion 2").join("Bajo.wav");
        assert!(from_first.is_file(), "song 1 audio must live under its own folder");
        assert!(from_second.is_file(), "song 2 audio must live under its own folder");
        // Each folder holds ITS song's bytes — not one copy shared by both.
        assert_eq!(fs::read(&from_first).expect("read"), b"RIFF....bajo-uno");
        assert_eq!(fs::read(&from_second).expect("read"), b"RIFF....bajo-dos");
        // And nothing was left flat at the root.
        assert!(!dest_dir.join("audio").join("Bajo.wav").exists());

        // The extracted session's clips point at the grouped copies.
        let session_file = dest_dir.join("Imported.ltsession");
        let document = fs::read_to_string(&session_file).expect("session document");
        assert!(document.contains("audio/Cancion 1/Bajo.wav"), "{document}");
        assert!(document.contains("audio/Cancion 2/Bajo.wav"), "{document}");
    }

    /// Extraction must stay usable from a worker thread while another thread
    /// holds unrelated shared state — i.e. it must not need the session lock
    /// itself. A 2.17 GB `.ltset` once froze the app because decompression ran
    /// with `state.session.lock()` held, so every UI command queued behind it.
    ///
    /// WHAT ACTUALLY GUARANTEES THE PROPERTY IS THE TYPE, NOT THIS TEST.
    /// `SessionState::extract_session_package_off_lock` is an associated
    /// function with no `&self`, so calling it while holding the lock does not
    /// compile. This test covers the layer below: that extraction completes
    /// correctly while another thread is actively using unrelated shared state,
    /// and never touches that state itself.
    ///
    /// Deliberately NOT asserted: how many times the reader got scheduled
    /// during the extraction window. Two earlier versions of this test tried
    /// exactly that and both were flaky on CI — this fixture extracts in
    /// microseconds, so on a loaded/low-core runner the reader can legitimately
    /// not be scheduled inside the window even with zero contention. It failed
    /// on macOS, and the "fix" (counting only in-window acquisitions) then
    /// failed on Ubuntu too. A wall-clock race against a microsecond operation
    /// cannot be made reliable; asserting it buys nothing the compiler is not
    /// already enforcing, and costs a red release pipeline.
    #[test]
    fn extraction_does_not_block_a_concurrent_lock_holder() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        let song = session();
        let package_path = song_dir.join("set.ltset");
        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            true,
            |_, _| {},
        )
        .expect("export full");

        // Stands in for the session state a UI command would lock. Extraction
        // takes no `&self` and never sees it — that is exactly the point.
        let shared_state = Arc::new(Mutex::new(0_u64));
        let extraction_done = Arc::new(AtomicBool::new(false));

        // Hold the shared state for the WHOLE extraction, from another thread.
        // If extraction ever needed that state it would deadlock here (the test
        // would hang and time out) instead of quietly serialising. This is
        // deterministic: it does not depend on the scheduler interleaving them.
        let holder_state = Arc::clone(&shared_state);
        let release_holder = Arc::clone(&extraction_done);
        let holder_ready = Arc::new(AtomicBool::new(false));
        let ready_flag = Arc::clone(&holder_ready);
        let holder = std::thread::spawn(move || {
            let mut guard = holder_state.lock().expect("holder lock");
            *guard += 1;
            ready_flag.store(true, Ordering::Release);
            while !release_holder.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            drop(guard);
        });

        while !holder_ready.load(Ordering::Acquire) {
            std::thread::yield_now();
        }

        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Mi Set");
        let extracted =
            extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");
        extraction_done.store(true, Ordering::Release);
        holder.join().expect("holder thread");

        // Extraction ran to completion with the unrelated lock held throughout,
        // and left that state exactly as the holder set it — it never took it.
        assert!(extracted.bundled_audio);
        assert!(extracted.song_file.is_file());
        assert_eq!(*shared_state.lock().expect("final state"), 1);
    }

    #[test]
    fn space_check_refuses_a_package_that_does_not_fit() {
        const GB: u64 = 1024 * 1024 * 1024;

        // Fits with room to spare.
        assert!(check_space_for_extraction(2 * GB, 10 * GB).is_ok());
        // Exactly the package plus the headroom is still fine.
        assert!(check_space_for_extraction(2 * GB, 3 * GB).is_ok());

        // The package alone fits, but leaves no headroom for the audio cache
        // that follows — the real 2 GB set consumed 4.91 GB in total.
        let error = check_space_for_extraction(2 * GB, 2 * GB + 1).expect_err("should refuse");
        // Its own variant, not `AudioDecode`: the UI used to show this as
        // "could not decode this audio". Both figures travel so the user can
        // act on them, and the needed one includes the headroom, or the
        // message would read "needs 2.0 GB, 2.0 GB available".
        match error {
            ProjectError::InsufficientSpace { needed_bytes, free_bytes } => {
                assert_eq!(needed_bytes, 3 * GB);
                assert_eq!(free_bytes, 2 * GB + 1);
            }
            other => panic!("expected InsufficientSpace, got {other:?}"),
        }
    }

    #[test]
    fn extraction_reports_progress_by_bytes_and_reaches_the_end() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        let song = session();
        let package_path = song_dir.join("set.ltset");
        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            true,
            |_, _| {},
        )
        .expect("export full");

        let target = tempfile::tempdir().expect("target");
        let mut samples: Vec<(usize, usize)> = Vec::new();
        extract_session_package(&target.path().join("Set"), &package_path, |done, total| {
            samples.push((done, total));
        })
        .expect("extract");

        assert!(!samples.is_empty(), "no progress was reported");
        // Monotonic: a progress bar must never go backwards.
        for pair in samples.windows(2) {
            assert!(
                pair[1].0 >= pair[0].0,
                "progress went backwards: {:?} -> {:?}",
                pair[0],
                pair[1]
            );
        }
        let (done, total) = *samples.last().expect("last sample");
        assert!(total > 0, "total should be known up front");
        assert_eq!(done, total, "progress should finish at 100%");
    }

    #[test]
    fn a_failed_extraction_leaves_no_half_written_project() {
        // The failure has to happen AFTER files start landing on disk, or the
        // test proves nothing about cleanup. A zip whose central directory is
        // intact but which carries no session document gets all the way to the
        // final validation — directories created, entries written — and only
        // then fails.
        let target = tempfile::tempdir().expect("target");
        let dest = target.path().join("Set");

        let mut buffer = std::io::Cursor::new(Vec::<u8>::new());
        {
            let mut writer = ZipWriter::new(&mut buffer);
            let options = SimpleFileOptions::default();
            let manifest = serde_json::to_vec(&SessionPackageManifest {
                format_version: SESSION_PACKAGE_FORMAT_VERSION,
                session_title: "Sin sesion".into(),
                bundled_audio: true,
                prepared_sample_rate: None,
                prepared_format: None,
                bundled_video: false,
                reference: None,
            })
            .expect("manifest");
            writer.start_file("manifest.json", options).expect("start");
            writer.write_all(&manifest).expect("write manifest");
            // Real payload, so the destination genuinely gets written into...
            writer.start_file("audio/stem.wav", options).expect("start");
            writer.write_all(&vec![0_u8; 4096]).expect("write audio");
            // ...but no session.ltsession, so extraction fails at the end.
            writer.finish().expect("finish");
        }

        let result = extract_session_package_from_reader(
            &dest,
            std::io::Cursor::new(buffer.into_inner()),
            |_, _| {},
        );

        assert!(result.is_err(), "a package without a session must not extract");
        assert!(
            !dest.exists(),
            "a failed extraction must not leave a half-written project behind"
        );
    }

    #[test]
    fn a_failed_extraction_never_deletes_a_preexisting_folder() {
        // The destination already exists and holds the user's own file. Even
        // when extraction fails, that folder must survive: deleting a user's
        // data to tidy up after ourselves is never acceptable.
        let target = tempfile::tempdir().expect("target");
        let dest = target.path().join("Existing");
        fs::create_dir_all(&dest).expect("create dest");
        let precious = dest.join("no-me-borres.txt");
        fs::write(&precious, b"user data").expect("write precious");

        let result =
            extract_session_package_from_reader(&dest, std::io::Cursor::new(vec![0_u8; 64]), |_, _| {});

        assert!(result.is_err(), "garbage should not extract");
        assert!(dest.exists(), "a pre-existing folder must survive");
        assert_eq!(
            fs::read(&precious).expect("precious survives"),
            b"user data",
            "pre-existing contents must be untouched"
        );
    }

    /// Extraction works from a reader that is not a file, which is what lets
    /// the Android import read the SAF handle directly instead of copying the
    /// whole package into private storage first (2 GB of pure waste for a real
    /// set). Same package, same bytes, no `File` anywhere.
    #[test]
    fn extraction_from_a_reader_matches_extraction_from_a_path() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        let song = session();
        let package_path = song_dir.join("set.ltset");

        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            true,
            |_, _| {},
        )
        .expect("export full");

        let from_path_dir = tempfile::tempdir().expect("from path");
        let from_path = extract_session_package(
            &from_path_dir.path().join("Set"),
            &package_path,
            |_, _| {},
        )
        .expect("extract from path");

        // The same archive, held entirely in memory: no filesystem path exists
        // for this reader, so nothing here can fall back to opening one.
        let bytes = fs::read(&package_path).expect("read package");
        let reader_dir = tempfile::tempdir().expect("from reader");
        let from_reader = extract_session_package_from_reader(
            &reader_dir.path().join("Set"),
            std::io::Cursor::new(bytes),
            |_, _| {},
        )
        .expect("extract from reader");

        assert_eq!(from_reader.session_title, from_path.session_title);
        assert_eq!(from_reader.bundled_audio, from_path.bundled_audio);

        // ...and the extracted trees are byte-identical, not merely both valid.
        let loaded_path = crate::load_song_from_file(&from_path.song_file).expect("load path");
        let loaded_reader =
            crate::load_song_from_file(&from_reader.song_file).expect("load reader");
        assert_eq!(loaded_reader.tracks.len(), loaded_path.tracks.len());

        for clip in loaded_reader.clips.iter() {
            let reader_file = from_reader.song_dir.join(&clip.file_path);
            let path_file = from_path.song_dir.join(&clip.file_path);
            assert!(reader_file.is_file(), "missing {}", clip.file_path);
            assert_eq!(
                fs::read(&reader_file).expect("reader bytes"),
                fs::read(&path_file).expect("path bytes"),
                "clip {} differs between the two extraction routes",
                clip.file_path
            );
        }
    }

    /// The user's real session: 39 audio files including eight `X.mp3` +
    /// `X.wav` pairs. Renaming every prepared entry to `.wav` AFTER the
    /// collision resolver had run made `Bass.mp3` land on the already-taken
    /// `Bass.wav`, the zip writer rejected the duplicate, and the app reported
    /// "could not decode this audio". Same stem-across-extensions clash that
    /// already bit the waveform entries once.
    #[test]
    fn optimized_export_survives_sources_sharing_a_stem_across_extensions() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        fs::create_dir_all(song_dir.join("audio")).expect("audio dir");

        // Both members of the pair are real, decodable audio at the same rate.
        for name in ["Bass.wav", "Bass.mp3", "Guide.wav", "Guide.mp3"] {
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 44_100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writer =
                hound::WavWriter::create(song_dir.join("audio").join(name), spec).expect("wav");
            for frame in 0..128 {
                writer.write_sample((frame % 400) as i16).expect("l");
                writer.write_sample((frame % 200) as i16).expect("r");
            }
            writer.finalize().expect("finalize");
        }
        fs::write(song_dir.join("library.json"), br#"{"assets":[]}"#).expect("library");

        let mut song = session();
        song.clips = vec![
            clip("c1", "t1", "audio/Bass.wav", 0.0, 1.0),
            clip("c2", "t1", "audio/Bass.mp3", 1.0, 1.0),
            clip("c3", "t1", "audio/Guide.wav", 2.0, 1.0),
            clip("c4", "t1", "audio/Guide.mp3", 3.0, 1.0),
        ];

        let package_path = song_dir.join("set.ltset");
        export_session_as_package_with_audio(
            song_dir,
            song_dir,
            &song,
            &[],
            &package_path,
            SessionPackageAudio::Prepared,
            |_, _| {},
        )
        .expect("export must not fail on a stem collision");

        // Every clip resolves to its OWN file, and no two clips share one.
        let target = tempfile::tempdir().expect("target");
        let extracted =
            extract_session_package(&target.path().join("Set"), &package_path, |_, _| {})
                .expect("extract");
        let loaded = crate::load_song_from_file(&extracted.song_file).expect("load");

        let mut seen = HashSet::new();
        for clip in &loaded.clips {
            assert!(
                clip.file_path.ends_with(".wav"),
                "prepared clip {} must be named as PCM",
                clip.file_path
            );
            assert!(
                seen.insert(clip.file_path.clone()),
                "two clips collapsed onto {}",
                clip.file_path
            );
            assert!(
                extracted.song_dir.join(&clip.file_path).is_file(),
                "clip {} is missing from the package",
                clip.file_path
            );
        }
        assert_eq!(seen.len(), 4, "all four distinct sources must survive");
    }

    #[test]
    fn optimized_export_ships_pcm_and_declares_its_rate() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir_with_real_audio(song_dir);
        let song = session();
        let package_path = song_dir.join("set.ltset");

        export_session_as_package_with_audio(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            SessionPackageAudio::Prepared,
            |_, _| {},
        )
        .expect("export optimized");

        // The manifest must declare what it carries: the importer matches the
        // engine to this rate, which is the whole point of the mode.
        let file = fs::File::open(&package_path).expect("open package");
        let mut archive = ZipArchive::new(file).expect("read zip");
        let mut manifest_json = String::new();
        archive
            .by_name("manifest.json")
            .expect("manifest")
            .read_to_string(&mut manifest_json)
            .expect("read manifest");
        let manifest: SessionPackageManifest =
            serde_json::from_str(&manifest_json).expect("parse manifest");

        assert!(manifest.bundled_audio);
        assert_eq!(manifest.prepared_format.as_deref(), Some("pcm_s16"));
        assert_eq!(
            manifest.prepared_sample_rate,
            Some(44_100),
            "the fixture audio is 44.1 kHz and the package must say so"
        );

        // Every bundled entry is WAV, whatever the source extension was: the
        // engine picks its decoder by extension, so an .mp3 holding PCM would
        // fail to open.
        let names: Vec<String> = (0..archive.len())
            .filter_map(|index| archive.by_index(index).ok().map(|e| e.name().to_string()))
            .filter(|name| name.starts_with("audio/"))
            .collect();
        assert!(!names.is_empty(), "an optimized package must bundle audio");
        for name in &names {
            assert!(name.ends_with(".wav"), "bundled {name} is not PCM-named");
        }
    }

    #[test]
    fn an_optimized_package_opens_like_any_other() {
        // Backward/forward compatibility: the payload is ordinary WAV, so the
        // existing importer handles it without knowing the mode exists.
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir_with_real_audio(song_dir);
        let package_path = song_dir.join("set.ltset");

        export_session_as_package_with_audio(
            song_dir,
            song_dir,
            &session(),
            &sidecars(),
            &package_path,
            SessionPackageAudio::Prepared,
            |_, _| {},
        )
        .expect("export optimized");

        let target = tempfile::tempdir().expect("target");
        let extracted =
            extract_session_package(&target.path().join("Set"), &package_path, |_, _| {})
                .expect("extract");

        assert!(extracted.bundled_audio);
        let loaded = crate::load_song_from_file(&extracted.song_file).expect("load session");

        // Every clip resolves to a file that is actually there, and it is PCM.
        for clip in &loaded.clips {
            let resolved = extracted.song_dir.join(&clip.file_path);
            assert!(resolved.is_file(), "clip {} is missing", clip.file_path);
            assert!(
                clip.file_path.ends_with(".wav"),
                "clip {} should point at prepared PCM",
                clip.file_path
            );
            let reader = hound::WavReader::open(&resolved).expect("clip is readable WAV");
            assert_eq!(reader.spec().bits_per_sample, 16);
        }
    }

    #[test]
    fn the_two_original_modes_are_untouched_by_the_new_one() {
        // Regression guard: Light and Full must behave exactly as before, and
        // must not start declaring a prepared rate.
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);

        for (mode, expect_bundled) in [
            (SessionPackageAudio::Referenced, false),
            (SessionPackageAudio::Original, true),
        ] {
            let package_path = song_dir.join(format!("set-{expect_bundled}.ltset"));
            export_session_as_package_with_audio(
                song_dir,
                song_dir,
                &session(),
                &sidecars(),
                &package_path,
                mode,
                |_, _| {},
            )
            .expect("export");

            let file = fs::File::open(&package_path).expect("open");
            let mut archive = ZipArchive::new(file).expect("zip");
            let mut json = String::new();
            archive
                .by_name("manifest.json")
                .expect("manifest")
                .read_to_string(&mut json)
                .expect("read");
            let manifest: SessionPackageManifest = serde_json::from_str(&json).expect("parse");

            assert_eq!(manifest.bundled_audio, expect_bundled);
            assert_eq!(manifest.prepared_sample_rate, None);
            assert_eq!(manifest.prepared_format, None);
        }
    }

    #[test]
    fn full_export_deflates_pcm_and_stores_compressed_codecs() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        // A stem that is silent most of the song — what deflate is here for —
        // next to an mp3, which must travel as is.
        let mut silent_wav = b"RIFF....WAVE".to_vec();
        silent_wav.resize(1 << 20, 0);
        fs::write(song_dir.join("audio").join("one.wav"), &silent_wav).expect("one");
        let mp3: Vec<u8> = (0..4096u32).map(|index| (index * 31 % 251) as u8).collect();
        fs::write(song_dir.join("audio").join("two.mp3"), &mp3).expect("two");
        let mut song = session();
        song.clips[1].file_path = "audio/two.mp3".into();
        let package_path = song_dir.join("set.ltset");

        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            true,
            |_, _| {},
        )
        .expect("export full");

        let mut archive = ZipArchive::new(File::open(&package_path).expect("open")).expect("zip");
        let mut seen = (false, false);
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index).expect("entry");
            let name = entry.name().to_string();
            if name.ends_with("one.wav") {
                seen.0 = true;
                assert_eq!(entry.compression(), zip::CompressionMethod::Deflated);
                assert!(
                    entry.compressed_size() < entry.size() / 10,
                    "silent WAV barely shrank: {} of {}",
                    entry.compressed_size(),
                    entry.size()
                );
            } else if name.ends_with("two.mp3") {
                seen.1 = true;
                assert_eq!(entry.compression(), zip::CompressionMethod::Stored);
            }
        }
        assert_eq!(seen, (true, true), "both sources should be bundled");

        // And the deflated audio comes back byte for byte.
        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Mi Set");
        let extracted =
            extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");
        let loaded = crate::load_song_from_file(&extracted.song_file).expect("load session");
        let wav_clip = loaded
            .clips
            .iter()
            .find(|clip| clip.file_path.ends_with("one.wav"))
            .expect("wav clip");
        assert_eq!(fs::read(dest_dir.join(&wav_clip.file_path)).expect("wav"), silent_wav);
    }

    #[test]
    fn full_export_round_trips_into_a_new_session_dir() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        let mut song = session();
        // A warped song at -1 st must come back warped (field report on .ltpkg).
        song.regions[1].warp_enabled = true;
        song.regions[1].warp_source_bpm = Some(70.0);
        song.regions[1].transpose_semitones = -1;
        song.regions[1].master.gain = 0.5;
        song.regions[1].cover_image = Some("data:image/jpeg;base64,Y292ZXI=".into());
        let package_path = song_dir.join("set.ltset");

        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            true,
            |_, _| {},
        )
        .expect("export full");
        assert!(package_path.exists());

        // Inflate into a brand-new project dir (the live import flow).
        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Mi Set");
        let extracted =
            extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");

        assert_eq!(extracted.session_title, "Mi Set");
        assert!(extracted.bundled_audio);
        // Session document landed and loads with BOTH regions intact.
        let loaded = crate::load_song_from_file(&extracted.song_file).expect("load session");
        assert_eq!(loaded.regions.len(), 2);
        assert_eq!(loaded.regions, song.regions, "warp, transpose and master travel");
        assert_eq!(loaded.clips.len(), 2);
        // Full package bundled the clip audio AND every clip points at a bundled
        // copy that exists in the new project — the portability guarantee.
        for clip in &loaded.clips {
            assert!(
                clip.file_path.starts_with("audio/"),
                "full-package clip should reference bundled audio, got {}",
                clip.file_path
            );
            assert!(
                dest_dir.join(&clip.file_path).exists(),
                "bundled audio missing for {}",
                clip.file_path
            );
        }
        // Sidecars came across verbatim.
        assert_eq!(
            fs::read(dest_dir.join("automation.ltautomation")).expect("auto"),
            b"AUTO"
        );
        assert!(dest_dir.join("library.json").exists());
    }

    /// Plan track-eq 05-C4: el EQ de una pista hace ida y vuelta en el .ltset.
    #[test]
    fn the_track_eq_round_trips_through_a_session_package() {
        for full in [false, true] {
            let src = tempfile::tempdir().expect("src");
            let song_dir = src.path();
            write_session_dir(song_dir);
            let mut song = session();
            let mut eq = libretracks_core::TrackEq::default();
            eq.bands[1].gain_db = -4.0;
            eq.bands[5].enabled = true;
            eq.enabled = false;
            song.tracks[0].eq = Some(eq.clone());
            let package_path = song_dir.join("set.ltset");
            export_session_as_package(
                song_dir,
                song_dir,
                &song,
                &sidecars(),
                &package_path,
                full,
                |_, _| {},
            )
            .expect("export");
            let target = tempfile::tempdir().expect("target");
            let dest_dir = target.path().join("Mi Set");
            let extracted =
                extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");
            let loaded = crate::load_song_from_file(&extracted.song_file).expect("load");
            assert_eq!(loaded.tracks[0].eq, Some(eq), "full={full}");
        }
    }

    #[test]
    fn full_export_rewrites_library_paths_to_bundled_audio() {
        // The library.json ships the exporter's original (often absolute) source
        // paths. A full package must rewrite the assets that were bundled to the
        // `audio/<name>` paths, or every asset reads as "missing" on another
        // machine even though the audio is right there in the set.
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        let mut song = session();
        // Clips reference the audio by absolute source path (as after an import
        // from an external folder), matching how the library records them.
        let abs_one = song_dir
            .join("audio")
            .join("one.wav")
            .to_string_lossy()
            .replace('\\', "/");
        let abs_two = song_dir
            .join("audio")
            .join("two.wav")
            .to_string_lossy()
            .replace('\\', "/");
        song.clips = vec![
            clip("c1", "t1", &abs_one, 0.0, 10.0),
            clip("c2", "t1", &abs_two, 30.0, 10.0),
        ];
        // Library lists the same two assets by their absolute source path, in a
        // per-song folder — exactly the shape that read as "missing" on import.
        let library = format!(
            r#"{{"assets":[{{"filePath":"{abs_one}","folderPath":"Song A"}},{{"filePath":"{abs_two}","folderPath":"Song A"}}]}}"#
        );
        fs::write(song_dir.join("library.json"), library).expect("library");

        let package_path = song_dir.join("set.ltset");
        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            true,
            |_, _| {},
        )
        .expect("export full");

        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Mi Set");
        extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");

        // The imported library must point at bundled audio that exists, and keep
        // the per-song folder assignment.
        let library_bytes = fs::read(dest_dir.join("library.json")).expect("library");
        let library: serde_json::Value =
            serde_json::from_slice(&library_bytes).expect("library json");
        let assets = library["assets"].as_array().expect("assets");
        assert_eq!(assets.len(), 2);
        for asset in assets {
            let file_path = asset["filePath"].as_str().expect("filePath");
            assert!(
                file_path.starts_with("audio/"),
                "library asset should point at bundled audio, got {file_path}"
            );
            assert!(
                dest_dir.join(file_path).exists(),
                "bundled audio missing for library asset {file_path}"
            );
            assert_eq!(asset["folderPath"].as_str(), Some("Song A"));
        }
    }

    #[test]
    fn full_export_separates_distinct_sources_that_share_a_basename() {
        // The real-world crash: a whole-session set where two songs each
        // reference a DIFFERENT audio file that happens to share a basename
        // (e.g. each song's own `LOOP_1.mp3`). They must not collide on one zip
        // entry ("Duplicate filename") nor on one bundled file — each clip has
        // to keep its own audio.
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        let one = src.path().join("song-a");
        let two = src.path().join("song-b");
        fs::create_dir_all(&one).expect("a");
        fs::create_dir_all(&two).expect("b");
        // Two DISTINCT files, same basename, different absolute folders.
        fs::write(one.join("LOOP_1.mp3"), b"AAAA-distinct-a").expect("loop a");
        fs::write(two.join("LOOP_1.mp3"), b"BBBB-distinct-b").expect("loop b");
        fs::write(song_dir.join("library.json"), b"{}").expect("library");

        let path_a = one.join("LOOP_1.mp3").to_string_lossy().replace('\\', "/");
        let path_b = two.join("LOOP_1.mp3").to_string_lossy().replace('\\', "/");
        let mut song = session();
        song.clips = vec![
            clip("c1", "t1", &path_a, 0.0, 10.0),
            clip("c2", "t1", &path_b, 30.0, 10.0),
        ];

        let package_path = song_dir.join("set.ltset");
        // Must not error with "Duplicate filename".
        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            true,
            |_, _| {},
        )
        .expect("export full with colliding basenames");

        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Mi Set");
        let extracted =
            extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");
        let loaded = crate::load_song_from_file(&extracted.song_file).expect("load session");

        // Both clips kept distinct bundled audio paths...
        let paths: HashSet<&str> = loaded.clips.iter().map(|c| c.file_path.as_str()).collect();
        assert_eq!(
            paths.len(),
            2,
            "colliding basenames collapsed onto one path"
        );
        // ...and each resolves to the ORIGINAL bytes, not a shared copy.
        let bytes: HashSet<Vec<u8>> = loaded
            .clips
            .iter()
            .map(|c| fs::read(dest_dir.join(&c.file_path)).expect("bundled audio"))
            .collect();
        assert_eq!(bytes.len(), 2, "distinct sources collapsed to one file");
    }

    #[test]
    fn light_export_handles_sources_that_share_a_stem_across_extensions() {
        // The actual user crash, in LIGHT mode: distinct absolute sources whose
        // basenames share a STEM but differ by extension (`Guide.mp3` vs
        // `Guide.wav`), and case-only variants (`Bass.mp3` vs `BASS.mp3`). The
        // waveform entry was named by bare stem → both produced
        // `cache/waveforms/Guide.waveform.ltpeaks` → "Duplicate filename".
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        let a = src.path().join("song-a");
        let b = src.path().join("song-b");
        fs::create_dir_all(&a).expect("a");
        fs::create_dir_all(&b).expect("b");
        fs::write(a.join("Guide.mp3"), b"guide-mp3").expect("g1");
        fs::write(b.join("Guide.wav"), b"guide-wav").expect("g2");
        fs::write(a.join("Bass.mp3"), b"bass-1").expect("ba");
        fs::write(b.join("BASS.mp3"), b"bass-2").expect("bb");
        fs::write(song_dir.join("library.json"), b"{}").expect("library");

        let p = |path: std::path::PathBuf| path.to_string_lossy().replace('\\', "/");
        let mut song = session();
        song.regions = vec![region("r1", "C1", 0.0, 80.0)];
        song.clips = vec![
            clip("c1", "t1", &p(a.join("Guide.mp3")), 0.0, 10.0),
            clip("c2", "t1", &p(b.join("Guide.wav")), 20.0, 10.0),
            clip("c3", "t1", &p(a.join("Bass.mp3")), 40.0, 10.0),
            clip("c4", "t1", &p(b.join("BASS.mp3")), 60.0, 10.0),
        ];

        let package_path = song_dir.join("set.ltset");
        // Must not error with "Duplicate filename" in light mode.
        export_session_as_package(
            song_dir,
            song_dir,
            &song,
            &sidecars(),
            &package_path,
            false,
            |_, _| {},
        )
        .expect("light export with stem/extension collisions");

        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Mi Set");
        let extracted =
            extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");
        // Light package references audio by original (absolute) path — unchanged.
        let loaded = crate::load_song_from_file(&extracted.song_file).expect("load session");
        assert_eq!(loaded.clips.len(), 4);
        assert!(loaded
            .clips
            .iter()
            .all(|c| Path::new(&c.file_path).is_absolute()));
    }

    #[test]
    fn light_export_omits_audio_but_keeps_session_and_sidecars() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        let package_path = song_dir.join("set.ltset");

        export_session_as_package(
            song_dir,
            song_dir,
            &session(),
            &sidecars(),
            &package_path,
            false,
            |_, _| {},
        )
        .expect("export light");

        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Mi Set");
        let extracted =
            extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");

        assert!(!extracted.bundled_audio);
        assert!(extracted.song_file.exists());
        // Light package references audio by path → no bundled bytes.
        assert!(!dest_dir.join("audio").join("one.wav").exists());
        // Sidecars still travel in a light package.
        assert!(dest_dir.join("library.json").exists());
    }

    /// Caso real (.ltpkg, mismo fallo aquí): la sesión guarda `audio/one.wav`
    /// relativo a SU carpeta; extraído en otra, ese relativo apunta a la
    /// carpeta destino, vacía, y todo sale como archivo que falta. Un paquete
    /// ligero tiene que apuntar al audio de la sesión de origen.
    #[test]
    fn light_export_points_relative_paths_at_the_source_session() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        fs::write(
            song_dir.join("library.json"),
            br#"{"assets":[{"filePath":"audio/one.wav","folderPath":"Cancion 1"}],"filePaths":["audio/one.wav"]}"#,
        )
        .expect("library");
        let package_path = song_dir.join("set.ltset");
        export_session_as_package(
            song_dir,
            song_dir,
            &session(),
            &sidecars(),
            &package_path,
            false,
            |_, _| {},
        )
        .expect("export light");

        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Mi Set");
        let extracted =
            extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");

        let loaded = crate::load_song_from_file(&extracted.song_file).expect("load session");
        for clip in &loaded.clips {
            assert!(Path::new(&clip.file_path).is_absolute(), "{}", clip.file_path);
            assert!(Path::new(&clip.file_path).exists(), "{}", clip.file_path);
        }
        let library: serde_json::Value =
            serde_json::from_slice(&fs::read(dest_dir.join("library.json")).expect("library"))
                .expect("library json");
        let expected = crate::package::absolute_reference(song_dir, "audio/one.wav");
        assert_eq!(library["assets"][0]["filePath"].as_str(), Some(expected.as_str()));
        assert_eq!(library["filePaths"][0].as_str(), Some(expected.as_str()));
    }

    #[test]
    fn extract_names_the_session_file_after_the_destination_folder() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        let package_path = song_dir.join("set.ltset");

        export_session_as_package(
            song_dir,
            song_dir,
            &session(),
            &sidecars(),
            &package_path,
            false,
            |_, _| {},
        )
        .expect("export light");

        let target = tempfile::tempdir().expect("target");
        let dest_dir = target.path().join("Mi Set");
        let extracted =
            extract_session_package(&dest_dir, &package_path, |_, _| {}).expect("extract");

        // An imported set must look like a project created here: the document is
        // named after its folder, NOT left as the archive's canonical entry name.
        assert_eq!(
            extracted.song_file,
            dest_dir.join("Mi Set.ltsession"),
            "the inflated session must be named after the destination folder"
        );
        assert!(extracted.song_file.exists());
        assert!(
            !dest_dir.join(SONG_FILE_NAME).exists(),
            "the canonical archive name must not be left on disk"
        );
    }

    #[test]
    fn extract_rejects_a_package_without_a_session() {
        let src = tempfile::tempdir().expect("src");
        let package_path = src.path().join("empty.ltset");
        // Hand-roll a zip with only a manifest, no session.ltsession.
        let file = File::create(&package_path).expect("create");
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        zip.start_file("manifest.json", options).expect("manifest");
        let manifest = SessionPackageManifest {
            format_version: SESSION_PACKAGE_FORMAT_VERSION,
            session_title: "x".into(),
            bundled_audio: false,
            prepared_sample_rate: None,
            prepared_format: None,
            bundled_video: false,
            reference: None,
};
        zip.write_all(&serde_json::to_vec(&manifest).unwrap())
            .expect("write");
        zip.finish().expect("finish");

        let target = tempfile::tempdir().expect("target");
        let result = extract_session_package(&target.path().join("x"), &package_path, |_, _| {});
        assert!(result.is_err());
    }

    #[test]
    fn extract_rejects_a_newer_format_version() {
        let src = tempfile::tempdir().expect("src");
        let package_path = src.path().join("future.ltset");
        let file = File::create(&package_path).expect("create");
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        zip.start_file("manifest.json", options).expect("manifest");
        let manifest = SessionPackageManifest {
            format_version: SESSION_PACKAGE_FORMAT_VERSION + 99,
            session_title: "x".into(),
            bundled_audio: false,
            prepared_sample_rate: None,
            prepared_format: None,
            bundled_video: false,
            reference: None,
};
        zip.write_all(&serde_json::to_vec(&manifest).unwrap())
            .expect("write");
        zip.finish().expect("finish");

        let target = tempfile::tempdir().expect("target");
        let result = extract_session_package(&target.path().join("x"), &package_path, |_, _| {});
        assert!(result.is_err());
    }

    #[test]
    fn is_safe_relative_entry_blocks_traversal_and_absolute_paths() {
        assert!(is_safe_relative_entry("audio/one.wav"));
        assert!(is_safe_relative_entry("session.ltsession"));
        assert!(!is_safe_relative_entry("../escape.wav"));
        assert!(!is_safe_relative_entry("/etc/passwd"));
        assert!(!is_safe_relative_entry("C:/Windows/system32"));
        assert!(!is_safe_relative_entry("audio/../../escape.wav"));
    }

    // -----------------------------------------------------------------------
    // Videos (video plan, paso 12).
    // -----------------------------------------------------------------------

    fn video_clip(id: &str, file_path: &str, start: f64) -> libretracks_core::VideoClip {
        libretracks_core::VideoClip {
            id: id.into(),
            track_id: "tv".into(),
            file_path: file_path.into(),
            timeline_start_seconds: start,
            source_start_seconds: 0.0,
            duration_seconds: 5.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fit: None,
            color: None,
        }
    }

    /// A session with one video on a clip in song 1, and a second video that
    /// only sits in the library (the shape that went missing for audio). Both
    /// outside the session folder, by absolute path.
    fn video_session(song_dir: &Path, videos_dir: &Path) -> (Song, String, String) {
        write_session_dir(song_dir);
        let on_clip = videos_dir.join("Letras.mp4");
        let library_only = videos_dir.join("Fondo.mov");
        fs::write(&on_clip, vec![7_u8; 4096]).expect("video 1");
        fs::write(&library_only, vec![9_u8; 2048]).expect("video 2");
        let on_clip = on_clip.to_string_lossy().replace('\\', "/");
        let library_only = library_only.to_string_lossy().replace('\\', "/");
        fs::write(
            song_dir.join("library.json"),
            serde_json::to_vec(&serde_json::json!({
                "assets": [],
                "videoAssets": [
                    { "filePath": on_clip, "info": { "durationSeconds": 5.0 } },
                    { "filePath": library_only, "folderPath": "Cancion 2", "info": { "durationSeconds": 3.0 } },
                ],
            }))
            .expect("library json"),
        )
        .expect("library");
        let mut song = session();
        song.tracks.push(Track {
            kind: TrackKind::Video,
            ..track("tv", "Video")
        });
        song.video_clips = vec![video_clip("vc1", &on_clip, 2.0)];
        (song, on_clip, library_only)
    }

    fn export_with_video(song_dir: &Path, song: &Song, include_video: bool) -> PathBuf {
        let package_path = song_dir.join("set.ltset");
        export_session_as_package_with_options(
            song_dir,
            song_dir,
            song,
            &sidecars(),
            &package_path,
            SessionPackageAudio::Referenced,
            include_video,
            |_, _| {},
        )
        .expect("export");
        package_path
    }

    fn zip_entries(package_path: &Path) -> Vec<String> {
        let archive = ZipArchive::new(File::open(package_path).expect("open")).expect("zip");
        archive.file_names().map(str::to_string).collect()
    }

    #[test]
    fn included_videos_travel_with_relative_paths_and_nothing_is_missing() {
        let src = tempfile::tempdir().expect("src");
        let videos = tempfile::tempdir().expect("videos");
        let (song, _, _) = video_session(src.path(), videos.path());
        let package_path = export_with_video(src.path(), &song, true);

        let entries = zip_entries(&package_path);
        assert!(entries.contains(&"video/Cancion 1/Letras.mp4".to_string()), "{entries:?}");
        assert!(entries.contains(&"video/Cancion 2/Fondo.mov".to_string()), "{entries:?}");

        let target = tempfile::tempdir().expect("target");
        let dest = target.path().join("Imported");
        let extracted = extract_session_package(&dest, &package_path, |_, _| {}).expect("extract");
        assert!(extracted.bundled_video);

        // The document's clip and BOTH library entries point inside the set…
        let imported = crate::load_song_from_file(&extracted.song_file).expect("load");
        assert_eq!(imported.video_clips[0].file_path, "video/Cancion 1/Letras.mp4");
        let library: serde_json::Value =
            serde_json::from_slice(&fs::read(dest.join("library.json")).expect("library"))
                .expect("json");
        let library_paths: Vec<&str> = library["videoAssets"]
            .as_array()
            .expect("videoAssets")
            .iter()
            .map(|video| video["filePath"].as_str().expect("path"))
            .collect();
        assert_eq!(
            library_paths,
            vec!["video/Cancion 1/Letras.mp4", "video/Cancion 2/Fondo.mov"]
        );
        // …and every one of them exists there: no video reads as missing.
        for path in library_paths.iter().chain([imported.video_clips[0].file_path.as_str()].iter()) {
            assert!(dest.join(path).is_file(), "{path} missing after import");
        }
        assert_eq!(fs::read(dest.join("video/Cancion 1/Letras.mp4")).unwrap(), vec![7_u8; 4096]);
    }

    #[test]
    fn without_videos_the_paths_stay_and_no_video_folder_travels() {
        let src = tempfile::tempdir().expect("src");
        let videos = tempfile::tempdir().expect("videos");
        let (song, on_clip, library_only) = video_session(src.path(), videos.path());
        let package_path = export_with_video(src.path(), &song, false);

        assert!(!zip_entries(&package_path).iter().any(|entry| entry.starts_with("video/")));
        let target = tempfile::tempdir().expect("target");
        let dest = target.path().join("Imported");
        let extracted = extract_session_package(&dest, &package_path, |_, _| {}).expect("extract");
        assert!(!extracted.bundled_video);
        let imported = crate::load_song_from_file(&extracted.song_file).expect("load");
        assert_eq!(imported.video_clips[0].file_path, on_clip);
        let library: serde_json::Value =
            serde_json::from_slice(&fs::read(dest.join("library.json")).expect("library"))
                .expect("json");
        assert_eq!(library["videoAssets"][1]["filePath"].as_str(), Some(library_only.as_str()));
    }

    #[test]
    fn a_session_without_video_exports_exactly_as_before() {
        let src = tempfile::tempdir().expect("src");
        let song_dir = src.path();
        write_session_dir(song_dir);
        let song = session();
        let before = song_dir.join("before.ltset");
        export_session_as_package_with_audio(
            song_dir, song_dir, &song, &sidecars(), &before, SessionPackageAudio::Referenced, |_, _| {},
        )
        .expect("export before");
        let after = song_dir.join("after.ltset");
        export_session_as_package_with_options(
            song_dir, song_dir, &song, &sidecars(), &after, SessionPackageAudio::Referenced, true, |_, _| {},
        )
        .expect("export with include_video");

        let read_all = |path: &Path| {
            let mut archive = ZipArchive::new(File::open(path).expect("open")).expect("zip");
            let mut entries = Vec::new();
            for index in 0..archive.len() {
                let mut entry = archive.by_index(index).expect("entry");
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).expect("read");
                entries.push((entry.name().to_string(), bytes));
            }
            entries
        };
        let (before, after) = (read_all(&before), read_all(&after));
        assert_eq!(before, after, "include_video on a session without video changes nothing");
        let manifest = after.iter().find(|(name, _)| name == "manifest.json").expect("manifest");
        let manifest: serde_json::Value = serde_json::from_slice(&manifest.1).expect("json");
        assert_eq!(manifest["bundledVideo"], serde_json::Value::Bool(false));
    }

    #[test]
    fn a_mobile_import_leaves_the_videos_out_but_keeps_the_clips() {
        let src = tempfile::tempdir().expect("src");
        let videos = tempfile::tempdir().expect("videos");
        let (song, _, _) = video_session(src.path(), videos.path());
        let package_path = export_with_video(src.path(), &song, true);

        let target = tempfile::tempdir().expect("target");
        let dest = target.path().join("Imported");
        let extracted = extract_session_package_from_reader_with_options(
            &dest,
            File::open(&package_path).expect("open"),
            ExtractOptions { skip_video: true },
            |_, _| {},
        )
        .expect("extract");
        assert!(!dest.join("video").exists(), "no video written on mobile");
        let imported = crate::load_song_from_file(&extracted.song_file).expect("load");
        assert_eq!(imported.video_clips.len(), 1);
        assert_eq!(imported.video_clips[0].file_path, "video/Cancion 1/Letras.mp4");
        assert!(extracted.videos_left_out);
    }

    /// Plan video-mobile, paso 08 C1: a phone that chose to bring the videos
    /// extracts them under `video/` with relative paths, like the desktop.
    #[test]
    fn a_mobile_import_that_keeps_the_videos_extracts_them_relative() {
        let src = tempfile::tempdir().expect("src");
        let videos = tempfile::tempdir().expect("videos");
        let (song, _, _) = video_session(src.path(), videos.path());
        let package_path = export_with_video(src.path(), &song, true);

        let payload = package_video_payload(File::open(&package_path).expect("open")).expect("payload");
        // The clip's video (4096 bytes) and the library-only one (2048).
        assert_eq!(payload, PackageVideoPayload { count: 2, bytes: 6144 });

        let target = tempfile::tempdir().expect("target");
        let dest = target.path().join("Imported");
        let extracted = extract_session_package_from_reader_with_options(
            &dest,
            File::open(&package_path).expect("open"),
            ExtractOptions { skip_video: false },
            |_, _| {},
        )
        .expect("extract");
        assert!(!extracted.videos_left_out);
        let imported = crate::load_song_from_file(&extracted.song_file).expect("load");
        let relative = &imported.video_clips[0].file_path;
        assert_eq!(relative, "video/Cancion 1/Letras.mp4");
        assert!(dest.join(relative).is_file(), "the video is on disk where the clip says");
        assert_eq!(std::fs::metadata(dest.join(relative)).unwrap().len(), 4096);
    }

    #[test]
    fn a_package_without_videos_has_an_empty_video_payload() {
        let src = tempfile::tempdir().expect("src");
        let videos = tempfile::tempdir().expect("videos");
        let (song, _, _) = video_session(src.path(), videos.path());
        let package_path = export_with_video(src.path(), &song, false);
        assert_eq!(
            package_video_payload(File::open(&package_path).expect("open")).expect("payload"),
            PackageVideoPayload::default()
        );
    }

    #[test]
    fn a_session_with_video_is_a_document_an_older_reader_refuses() {
        let src = tempfile::tempdir().expect("src");
        let videos = tempfile::tempdir().expect("videos");
        let (song, _, _) = video_session(src.path(), videos.path());
        let package_path = export_with_video(src.path(), &song, true);

        let mut archive = ZipArchive::new(File::open(&package_path).expect("open")).expect("zip");
        let mut document = String::new();
        archive
            .by_name(SONG_FILE_NAME)
            .expect("document")
            .read_to_string(&mut document)
            .expect("read");
        // A reader that only knows v7 refuses it instead of dropping the videos.
        assert!(crate::song_store::parse_song_document(&document, 7).is_err());
        assert!(crate::song_store::parse_song_document(&document, 8).is_ok());
    }

    #[test]
    fn a_truncated_package_is_reported_as_damaged_not_as_undecodable_audio() {
        // A .ltset whose cloud download did not finish: the old code sent this
        // through `AudioDecode` and the UI said "could not decode this audio".
        let target = tempfile::tempdir().expect("target");
        let truncated = io::Cursor::new(b"PK not really a zip".to_vec());
        let error = extract_session_package_from_reader(&target.path().join("set"), truncated, |_, _| {})
            .expect_err("a truncated archive cannot import");
        assert!(
            matches!(error, ProjectError::InvalidPackage(_)),
            "expected InvalidPackage, got {error:?}"
        );
    }

    #[test]
    fn export_estimate_follows_what_each_mode_writes() {
        let dir = tempfile::tempdir().expect("dir");
        let wav = dir.path().join("a.wav");
        let mp3 = dir.path().join("a.mp3");
        let flac = dir.path().join("a.FLAC");
        for path in [&wav, &mp3, &flac] {
            fs::write(path, vec![0u8; 1000]).expect("write");
        }
        use SessionPackageAudio::*;
        assert_eq!(estimated_bundle_bytes(&wav, Referenced), 0);
        assert_eq!(estimated_bundle_bytes(&mp3, Original), 1000);
        // Prepared writes 16-bit PCM: never more than a PCM source, more than
        // a compressed one.
        assert_eq!(estimated_bundle_bytes(&wav, Prepared), 1000);
        assert_eq!(estimated_bundle_bytes(&flac, Prepared), 2000);
        assert_eq!(estimated_bundle_bytes(&mp3, Prepared), 5000);
        // A missing source costs nothing rather than blocking the export.
        assert_eq!(estimated_bundle_bytes(&dir.path().join("gone.wav"), Original), 0);
    }

    #[test]
    fn a_failed_export_leaves_no_partial_file() {
        let dir = tempfile::tempdir().expect("dir");
        let output = dir.path().join("half.ltset");
        fs::write(&output, b"half written").expect("write");
        let ok: Result<(), ProjectError> = Ok(());
        remove_partial_output_on_error(&ok, &output);
        assert!(output.exists(), "a successful export keeps its file");
        let failed: Result<(), ProjectError> =
            Err(ProjectError::Io(io::Error::from(io::ErrorKind::StorageFull)));
        remove_partial_output_on_error(&failed, &output);
        assert!(!output.exists(), "a failed export must not leave its half behind");
    }
}
