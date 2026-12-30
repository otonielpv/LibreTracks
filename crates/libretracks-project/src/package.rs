use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use libretracks_core::{
    marker_ids, Clip, MidiClip, Song, SongRegion, TempoMarker, TimeSignatureMarker, Track, VideoClip,
};
use serde::{Deserialize, Serialize};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

use crate::song_store::ProjectError;

fn timestamp_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn song_bpm_at(song: &Song, position_seconds: f64) -> f64 {
    song.tempo_markers
        .iter()
        .filter(|marker| marker.start_seconds <= position_seconds + 0.001)
        .max_by(|a, b| {
            a.start_seconds
                .partial_cmp(&b.start_seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|marker| marker.bpm)
        .unwrap_or(song.bpm)
}

fn song_time_signature_at(song: &Song, position_seconds: f64) -> String {
    song.time_signature_markers
        .iter()
        .filter(|marker| marker.start_seconds <= position_seconds + 0.001)
        .max_by(|a, b| {
            a.start_seconds
                .partial_cmp(&b.start_seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|marker| marker.signature.clone())
        .unwrap_or(song.time_signature.clone())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibraryManifest {
    #[serde(default)]
    file_paths: Vec<String>,
    #[serde(default)]
    assets: Vec<PackageLibraryAssetEntry>,
}

fn normalize_package_file_path(file_path: &str) -> String {
    file_path.replace('\\', "/")
}

/// A stored asset path as an absolute one, for a package that references the
/// file instead of carrying it. Relative paths are relative to the exporting
/// session and mean nothing in the destination. URIs (`content://` on Android)
/// and absolute paths are left as they are.
pub(crate) fn absolute_reference(song_dir: &Path, stored_path: &str) -> String {
    if stored_path.is_empty() || stored_path.contains("://") || Path::new(stored_path).is_absolute()
    {
        return stored_path.to_string();
    }
    normalize_package_file_path(&song_dir.join(stored_path).to_string_lossy())
}

fn read_library_meta(song_dir: &Path) -> Result<Vec<PackageLibraryAssetEntry>, ProjectError> {
    let manifest_path = song_dir.join("library.json");
    if !manifest_path.exists() {
        return Ok(Vec::new());
    }

    let manifest = serde_json::from_slice::<LibraryManifest>(&fs::read(manifest_path)?)
        .map_err(ProjectError::from)?;
    if !manifest.assets.is_empty() {
        return Ok(manifest
            .assets
            .into_iter()
            .map(|mut entry| {
                entry.file_path = normalize_package_file_path(&entry.file_path);
                entry.folder_path = entry
                    .folder_path
                    .map(|folder_path| folder_path.replace('\\', "/"));
                entry
            })
            .collect());
    }

    Ok(manifest
        .file_paths
        .into_iter()
        .map(|file_path| PackageLibraryAssetEntry {
            file_path: normalize_package_file_path(&file_path),
            folder_path: None,
        })
        .collect())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageLibraryAssetEntry {
    pub file_path: String,
    #[serde(default)]
    pub folder_path: Option<String>,
}

/// A video the package's clips use (paso 12): where it was on the exporting
/// machine, its analysis (so the importer registers it without probing), and
/// the `video/<name>` entry that carries it when videos were included.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageVideoEntry {
    pub file_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundled_entry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<libretracks_core::VideoAssetInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SongPackageManifest {
    song_title: String,
    base_bpm: f64,
    base_time_signature: String,
    duration_seconds: f64,
    #[serde(default)]
    region_transpose_semitones: i32,
    /// The exported song's original key (e.g. `"Dm"`). Absent in packages made
    /// before the per-song key feature → `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region_key: Option<String>,
    /// The song's key changes, relative to its start (which is the package's
    /// zero). Absent in older packages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    region_key_changes: Vec<libretracks_core::KeyChange>,
    /// The song's warp, its master and its voice-guide count style. Absent in
    /// older packages, which imported every song unwarped.
    #[serde(default)]
    region_warp_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region_warp_source_bpm: Option<f64>,
    #[serde(default)]
    region_master: libretracks_core::SongMaster,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region_voice_guide_count_style: Option<libretracks_core::VoiceGuideCountStyle>,
    #[serde(default)]
    tracks: Vec<Track>,
    #[serde(default)]
    clips: Vec<Clip>,
    /// MIDI remains independent from regions in the song model. A region
    /// package only carries the events whose trigger falls inside the exported
    /// interval, rebased so the package starts at zero.
    #[serde(default)]
    midi_clips: Vec<MidiClip>,
    #[serde(default)]
    section_markers: Vec<libretracks_core::Marker>,
    #[serde(default)]
    tempo_markers: Vec<TempoMarker>,
    #[serde(default)]
    time_signature_markers: Vec<TimeSignatureMarker>,
    #[serde(default)]
    library_meta: Vec<PackageLibraryAssetEntry>,
    /// True when the package bundles the source audio files (under `audio/` in
    /// the zip), making it self-contained and portable to another machine.
    /// Absent/false in light packages that only reference audio by path.
    #[serde(default)]
    bundled_audio: bool,
    /// Video clips whose start falls inside the song, rebased like the audio
    /// clips. Additive: an older reader ignores them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    video_clips: Vec<VideoClip>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    video_library_meta: Vec<PackageVideoEntry>,
    #[serde(default)]
    bundled_video: bool,
    /// Present when this is a reference package (plan `reference-mode`). Additive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reference: Option<crate::reference::ReferenceMeta>,
    /// The song's captured original and arrangements, untouched (positions in
    /// the coordinates of the session it came from: placing it is adding
    /// `region start - origin`, the same as in that session). Absent in songs
    /// without one and in packages made before arrangements existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    structure: Option<libretracks_core::SongStructure>,
    /// The song's lyrics and chords (ChordPro) and their links to its markers,
    /// which keep their ids on import. Additive: an older reader ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region_chart: Option<libretracks_core::SongChart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region_cover_image: Option<String>,
    /// Loop de batería de la canción (plan drum-loops). Aditivo: una versión
    /// vieja lo ignora.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region_loop: Option<libretracks_core::drum_loops::RegionLoop>,
    /// Letra en proyección de la canción (plan lyrics-sync): nombre de la
    /// presentación, correcciones y pasos. Aditivo: una versión vieja lo
    /// ignora.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region_lyrics: Option<libretracks_core::RegionLyrics>,
}

#[derive(Debug, Clone)]
pub struct SongPackageExport {
    pub output_path: PathBuf,
}

/// Not `Clone`: `bundled_audio` owns a staging folder that is deleted on drop,
/// so a copy would hand two owners the same files.
#[derive(Debug)]
pub struct SongPackageImportResult {
    pub song: Song,
    pub package_title: String,
    pub library_meta: Vec<PackageLibraryAssetEntry>,
    /// The videos the imported clips use; `bundled_entry` names the staged
    /// copy in `bundled_audio` when the package carried it.
    pub video_library_meta: Vec<PackageVideoEntry>,
    /// Audio files bundled in a self-contained package, staged on disk and
    /// keyed by their original file name. Empty for light packages. The caller
    /// moves these into the destination project's `audio/` folder and re-points
    /// the imported clips.
    pub bundled_audio: StagedPackageAudio,
}

fn midi_clips_in_region(song: &Song, region: &SongRegion) -> Vec<MidiClip> {
    song.midi_clips
        .iter()
        .filter_map(|clip| {
            // Keep the original anchor when it is already inside the region.
            // A clip may start before the region while some of its events fall
            // inside it; in that case anchor the exported copy at zero so its
            // position stays valid and move the retained event offsets forward.
            let exported_start =
                clip.timeline_start_seconds.max(region.start_seconds) - region.start_seconds;
            let exported_absolute_start = region.start_seconds + exported_start;
            let events = clip
                .events
                .iter()
                .filter(|event| {
                    let trigger = clip.timeline_start_seconds + event.at_seconds;
                    trigger >= region.start_seconds && trigger < region.end_seconds
                })
                .cloned()
                .map(|mut event| {
                    let trigger = clip.timeline_start_seconds + event.at_seconds;
                    event.at_seconds = (trigger - exported_absolute_start).max(0.0);
                    event
                })
                .collect::<Vec<_>>();

            if events.is_empty() {
                return None;
            }

            let mut exported = clip.clone();
            exported.timeline_start_seconds = exported_start;
            exported.events = events;
            Some(exported)
        })
        .collect()
}

pub fn export_region_as_package(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    region_id: &str,
    output_path: &Path,
    include_audio: bool,
) -> Result<SongPackageExport, ProjectError> {
    let audio_mode = if include_audio {
        crate::SessionPackageAudio::Original
    } else {
        crate::SessionPackageAudio::Referenced
    };
    export_region_as_package_with_audio(
        cache_root, song_dir, song, region_id, output_path, audio_mode,
    )
}

/// Export one song choosing how its audio travels. Same three modes as a whole
/// session — sharing a single song is the commonest case, so Optimized has to
/// work here too or the feature only helps whole-set transfers.
pub fn export_region_as_package_with_audio(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    region_id: &str,
    output_path: &Path,
    audio_mode: crate::SessionPackageAudio,
) -> Result<SongPackageExport, ProjectError> {
    export_region_as_package_with_options(
        cache_root,
        song_dir,
        song,
        region_id,
        output_path,
        audio_mode,
        false,
    )
}

/// The song a video clip travels with when a song is exported: the region it
/// overlaps the most, the one holding its start on a tie. Unlike audio, a
/// video is often laid down a little before the song starts (a lead-in, or
/// the song's start marker moved later), and the old "start inside" rule
/// left those out of the package and hid the "include videos" option.
fn video_clip_owner<'a>(song: &'a Song, clip: &VideoClip) -> Option<&'a SongRegion> {
    let start = clip.timeline_start_seconds;
    let end = clip.end_seconds();
    let holds_start = |region: &SongRegion| {
        start >= region.start_seconds - 0.01 && start < region.end_seconds
    };
    let mut best: Option<(&SongRegion, f64)> = None;
    for region in &song.regions {
        let overlap = end.min(region.end_seconds) - start.max(region.start_seconds);
        if overlap <= 0.0 {
            continue;
        }
        let better = match best {
            None => true,
            Some((current, best_overlap)) => {
                overlap > best_overlap + 1e-6
                    || ((overlap - best_overlap).abs() <= 1e-6 && holds_start(region) && !holds_start(current))
            }
        };
        if better {
            best = Some((region, overlap));
        }
    }
    best.map(|(region, _)| region)
}

/// The video clips a song export carries, rebased to `region`. A clip that
/// starts before the song is trimmed at the song's start (the package has no
/// negative time), keeping what is left of its fade in.
pub fn video_clips_in_region(song: &Song, region: &SongRegion) -> Vec<VideoClip> {
    song.video_clips
        .iter()
        .filter(|clip| video_clip_owner(song, clip).is_some_and(|owner| owner.id == region.id))
        .cloned()
        .map(|mut clip| {
            let trim = region.start_seconds - clip.timeline_start_seconds;
            if trim > 0.0 {
                clip.source_start_seconds += trim;
                clip.duration_seconds -= trim;
                clip.timeline_start_seconds = region.start_seconds;
                clip.fade_in_seconds = clip
                    .fade_in_seconds
                    .map(|fade| fade - trim)
                    .filter(|fade| *fade > 0.0);
                let room = clip.duration_seconds - clip.fade_in_seconds.unwrap_or(0.0);
                clip.fade_out_seconds = clip.fade_out_seconds.map(|fade| fade.min(room.max(0.0)));
            }
            clip.timeline_start_seconds -= region.start_seconds;
            clip
        })
        .collect()
}

/// The videos listed in `library.json`, by normalized path.
fn read_video_library_meta(song_dir: &Path) -> HashMap<String, PackageVideoEntry> {
    let Ok(bytes) = fs::read(song_dir.join("library.json")) else {
        return HashMap::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return HashMap::new();
    };
    let Some(videos) = value.get("videoAssets").and_then(|videos| videos.as_array()) else {
        return HashMap::new();
    };
    videos
        .iter()
        .filter_map(|video| serde_json::from_value::<PackageVideoEntry>(video.clone()).ok())
        .map(|entry| (normalize_package_file_path(&entry.file_path).to_lowercase(), entry))
        .collect()
}

/// Export one song; `include_video` also carries the videos its clips use
/// under `video/` (paso 12).
pub fn export_region_as_package_with_options(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    region_id: &str,
    output_path: &Path,
    audio_mode: crate::SessionPackageAudio,
    include_video: bool,
) -> Result<SongPackageExport, ProjectError> {
    export_region_as_package_with_progress(
        cache_root,
        song_dir,
        song,
        region_id,
        output_path,
        audio_mode,
        include_video,
        |_, _| {},
    )
}

/// [`export_region_as_package_with_options`] reporting `(done, total)` over the
/// song's distinct audio files, which is where nearly all the time goes (audio
/// and waveform per file). A full package of a multitrack takes long enough on
/// a phone that the UI needs a real percentage, as the `.ltset` export has.
#[allow(clippy::too_many_arguments)]
pub fn export_region_as_package_with_progress(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    region_id: &str,
    output_path: &Path,
    audio_mode: crate::SessionPackageAudio,
    include_video: bool,
    on_progress: impl FnMut(usize, usize),
) -> Result<SongPackageExport, ProjectError> {
    export_region_as_package_with_reference(
        cache_root, song_dir, song, region_id, output_path, audio_mode, include_video, None,
        on_progress,
    )
}

/// Same as [`export_region_as_package_with_progress`], stamping the manifest
/// with `reference` when this is a reference package.
#[allow(clippy::too_many_arguments)]
pub fn export_region_as_package_with_reference(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    region_id: &str,
    output_path: &Path,
    audio_mode: crate::SessionPackageAudio,
    include_video: bool,
    reference: Option<&crate::reference::ReferenceMeta>,
    on_progress: impl FnMut(usize, usize),
) -> Result<SongPackageExport, ProjectError> {
    let result = write_region_package(
        cache_root,
        song_dir,
        song,
        region_id,
        output_path,
        audio_mode,
        include_video,
        reference,
        on_progress,
    );
    crate::session_package::remove_partial_output_on_error(&result, output_path);
    result
}

fn write_region_package(
    cache_root: &Path,
    song_dir: &Path,
    song: &Song,
    region_id: &str,
    output_path: &Path,
    audio_mode: crate::SessionPackageAudio,
    include_video: bool,
    reference: Option<&crate::reference::ReferenceMeta>,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<SongPackageExport, ProjectError> {
    let include_audio = !matches!(audio_mode, crate::SessionPackageAudio::Referenced);
    let mut prepared_sample_rate: Option<u32> = None;
    // Plan crossfade (paso 10): se exporta desde la forma de FICHERO, sin
    // solapes, para que los clips de la saliente que caen en la ventana no
    // viajen con la entrante. El manifiesto nunca lleva el crossfade (una
    // canción suelta no tiene saliente).
    let file_form;
    let song = if song.regions.iter().any(|region| region.crossfade_seconds.is_some()) {
        file_form = libretracks_core::crossfade::collapse_crossfades(song);
        &file_form
    } else {
        song
    };
    let region = song
        .regions
        .iter()
        .find(|region| region.id == region_id)
        .ok_or_else(|| ProjectError::AudioDecode(format!("song region not found: {region_id}")))?;
    let region_duration = (region.end_seconds - region.start_seconds).max(0.0);

    let clips = song
        .clips
        .iter()
        .filter(|clip| {
            clip.timeline_start_seconds >= region.start_seconds - 0.01
                && clip.timeline_start_seconds < region.end_seconds
        })
        .cloned()
        .map(|mut clip| {
            clip.timeline_start_seconds -= region.start_seconds;
            clip
        })
        .collect::<Vec<_>>();
    let midi_clips = midi_clips_in_region(song, region);
    let video_clips = video_clips_in_region(song, region);
    // The original of an arranged song can use tracks and audio that the
    // applied arrangement leaves out (a section that is not played): they
    // travel too, or going back to the original after importing would point at
    // tracks and files that are not there.
    let structure = region.structure.clone();
    let snapshot_clips: Vec<Clip> = structure
        .as_ref()
        .map(|s| s.stored_clips().cloned().collect())
        .unwrap_or_default();
    let used_track_ids = clips
        .iter()
        .map(|clip| clip.track_id.as_str())
        .chain(midi_clips.iter().map(|clip| clip.track_id.as_str()))
        .chain(video_clips.iter().map(|clip| clip.track_id.as_str()))
        .chain(structure.iter().flat_map(|s| {
            s.stored_clips()
                .map(|clip| clip.track_id.as_str())
                .chain(s.stored_midi_clips().map(|clip| clip.track_id.as_str()))
                .chain(s.stored_video_clips().map(|clip| clip.track_id.as_str()))
        }))
        .collect::<HashSet<_>>();
    // The folders the used tracks sit in travel too (they have no clips of
    // their own), so the import can rebuild the hierarchy and the folders' mix.
    let mut exported_track_ids = used_track_ids.clone();
    for track_id in &used_track_ids {
        let mut cursor = song
            .tracks
            .iter()
            .find(|track| track.id == *track_id)
            .and_then(|track| track.parent_track_id.as_deref());
        while let Some(parent_id) = cursor {
            if !exported_track_ids.insert(parent_id) {
                break;
            }
            cursor = song
                .tracks
                .iter()
                .find(|track| track.id == parent_id)
                .and_then(|track| track.parent_track_id.as_deref());
        }
    }
    let tracks = song
        .tracks
        .iter()
        .filter(|track| exported_track_ids.contains(track.id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let section_markers = song
        .section_markers
        .iter()
        .filter(|marker| {
            marker.start_seconds >= region.start_seconds - 0.01
                && marker.start_seconds < region.end_seconds
        })
        .cloned()
        .map(|mut marker| {
            marker.start_seconds -= region.start_seconds;
            marker
        })
        .collect::<Vec<_>>();
    let tempo_markers = song
        .tempo_markers
        .iter()
        .filter(|marker| {
            marker.start_seconds >= region.start_seconds - 0.01
                && marker.start_seconds < region.end_seconds
        })
        .cloned()
        .map(|mut marker| {
            marker.start_seconds -= region.start_seconds;
            marker
        })
        .collect::<Vec<_>>();
    let time_signature_markers = song
        .time_signature_markers
        .iter()
        .filter(|marker| {
            marker.start_seconds >= region.start_seconds - 0.01
                && marker.start_seconds < region.end_seconds
        })
        .cloned()
        .map(|mut marker| {
            marker.start_seconds -= region.start_seconds;
            marker
        })
        .collect::<Vec<_>>();
    let library_meta = {
        let region_name = region.name.clone();
        let library_meta_map = read_library_meta(song_dir)?
            .into_iter()
            .map(|entry| (normalize_package_file_path(&entry.file_path), entry))
            .collect::<HashMap<_, _>>();
        let mut entries = Vec::new();
        let mut added_files = HashSet::new();

        for clip in clips.iter().chain(&snapshot_clips) {
            let normalized_file_path = normalize_package_file_path(&clip.file_path);
            if !added_files.insert(normalized_file_path.clone()) {
                continue;
            }

            let mut entry = library_meta_map
                .get(&normalized_file_path)
                .cloned()
                .unwrap_or(PackageLibraryAssetEntry {
                    file_path: normalized_file_path.clone(),
                    folder_path: None,
                });

            if entry.folder_path.is_none() {
                entry.folder_path = Some(region_name.clone());
            }
            entry.file_path = normalized_file_path;
            entries.push(entry);
        }

        entries
    };

    // One entry per distinct video, with the zip entry that carries it when
    // videos go inside.
    let video_library_meta = {
        let known = read_video_library_meta(song_dir);
        let mut reserved = HashSet::new();
        let mut entries: Vec<PackageVideoEntry> = Vec::new();
        for clip in &video_clips {
            let key = normalize_package_file_path(&clip.file_path).to_lowercase();
            if entries
                .iter()
                .any(|entry| normalize_package_file_path(&entry.file_path).to_lowercase() == key)
            {
                continue;
            }
            let mut entry = known.get(&key).cloned().unwrap_or(PackageVideoEntry {
                file_path: clip.file_path.clone(),
                folder_path: None,
                bundled_entry: None,
                info: None,
            });
            entry.file_path = clip.file_path.clone();
            entry.folder_path = entry.folder_path.or_else(|| Some(region.name.clone()));
            let (source_abs, file_name) = crate::asset_path::resolve_asset(song_dir, &clip.file_path);
            entry.bundled_entry = (include_video && !file_name.is_empty() && source_abs.is_file())
                .then(|| unique_entry_name(&mut reserved, "video", &file_name));
            entries.push(entry);
        }
        entries
    };
    let bundled_video = video_library_meta
        .iter()
        .any(|entry| entry.bundled_entry.is_some());

    let mut manifest = SongPackageManifest {
        song_title: region.name.clone(),
        // Tempo y compás vigentes al INICIO de la canción, no los de la
        // sesión: si la canción no es la primera, el de la sesión es otro.
        base_bpm: song_bpm_at(song, region.start_seconds),
        base_time_signature: song_time_signature_at(song, region.start_seconds),
        duration_seconds: region_duration,
        region_transpose_semitones: region.transpose_semitones,
        region_key: region.key.clone(),
        region_key_changes: region.key_changes.clone(),
        region_warp_enabled: region.warp_enabled,
        region_warp_source_bpm: region.warp_source_bpm,
        region_master: region.master.clone(),
        region_voice_guide_count_style: region.voice_guide_count_style,
        tracks,
        clips: clips.clone(),
        midi_clips,
        section_markers,
        tempo_markers,
        time_signature_markers,
        library_meta,
        bundled_audio: include_audio,
        video_clips,
        video_library_meta: video_library_meta.clone(),
        bundled_video,
        structure,
        region_chart: region.chart.clone(),
        region_cover_image: region.cover_image.clone(),
        region_loop: region.drum_loop.clone(),
        region_lyrics: region.lyrics.clone(),
        reference: reference.cloned(),
    };

    // What does not travel inside the package is referenced by path, and a
    // path relative to THIS session (`audio/Bass.wav`) would be read against
    // the destination session on import: a light package imported into another
    // session found every file missing. Point those at the absolute source.
    if !include_audio {
        for clip in manifest.clips.iter_mut().chain(
            manifest
                .structure
                .iter_mut()
                .flat_map(|structure| structure.stored_clips_mut()),
        ) {
            clip.file_path = absolute_reference(song_dir, &clip.file_path);
        }
        for entry in &mut manifest.library_meta {
            entry.file_path = absolute_reference(song_dir, &entry.file_path);
        }
    }
    for clip in manifest.video_clips.iter_mut().chain(
        manifest
            .structure
            .iter_mut()
            .flat_map(|structure| structure.stored_video_clips_mut()),
    ) {
        let bundled = manifest.video_library_meta.iter().any(|entry| {
            entry.bundled_entry.is_some() && entry.file_path == clip.file_path
        });
        if !bundled {
            clip.file_path = absolute_reference(song_dir, &clip.file_path);
        }
    }
    for entry in &mut manifest.video_library_meta {
        if entry.bundled_entry.is_none() {
            entry.file_path = absolute_reference(song_dir, &entry.file_path);
        }
    }

    // Check the space BEFORE creating the file, with the same estimate as a
    // session export: a 3 GB song used to hit the OS's raw "No space left on
    // device" halfway through.
    {
        let mut payload_bytes: u64 = video_library_meta
            .iter()
            .filter(|entry| entry.bundled_entry.is_some())
            .map(|entry| {
                let (source_abs, _) = crate::asset_path::resolve_asset(song_dir, &entry.file_path);
                fs::metadata(source_abs).map(|m| m.len()).unwrap_or(0)
            })
            .sum();
        let mut largest_staged_bytes: u64 = 0;
        let mut counted = HashSet::new();
        for clip in clips.iter().chain(&snapshot_clips) {
            if !counted.insert(clip.file_path.as_str()) {
                continue;
            }
            let (source_abs, _) = crate::asset_path::resolve_asset(song_dir, &clip.file_path);
            let bytes = crate::session_package::estimated_bundle_bytes(&source_abs, audio_mode);
            payload_bytes = payload_bytes.saturating_add(bytes);
            if matches!(audio_mode, crate::SessionPackageAudio::Prepared) {
                largest_staged_bytes = largest_staged_bytes.max(bytes);
            }
        }
        crate::session_package::ensure_space_for_export(
            output_path,
            payload_bytes,
            largest_staged_bytes,
        )?;
    }

    let file = File::create(output_path)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("manifest.json", options)
        .map_err(crate::song_store::zip_error)?;
    zip.write_all(serde_json::to_vec_pretty(&manifest)?.as_slice())?;

    for entry in &video_library_meta {
        if let Some(entry_name) = &entry.bundled_entry {
            let (source_abs, _) = crate::asset_path::resolve_asset(song_dir, &entry.file_path);
            crate::session_package::write_file_entry(&mut zip, entry_name, &source_abs)?;
        }
    }

    let total_files = clips
        .iter()
        .chain(&snapshot_clips)
        .map(|clip| clip.file_path.as_str())
        .collect::<HashSet<_>>()
        .len();
    let mut added_files = HashSet::new();
    for clip in clips.iter().chain(&snapshot_clips) {
        if !added_files.insert(clip.file_path.clone()) {
            continue;
        }
        // Reported as each file STARTS: the body below has early `continue`s.
        on_progress(added_files.len() - 1, total_files);
        // Por el gancho, para que un `content://` de Android llegue al fichero
        // de verdad. `resolved_name` es el nombre visible, que para un URI no
        // se puede sacar de la ruta local.
        let (source_abs, resolved_name) =
            crate::asset_path::resolve_asset(song_dir, &clip.file_path);

        // Full packages bundle the source audio so they open on another machine
        // without the original file. Stored under `audio/<file_name>`; the import
        // copies it into the destination project's `audio/` folder and re-points
        // the clip. Independent of the waveform below — a source we can't analyse
        // for peaks should still ship its audio.
        if include_audio {
            if let Some(file_name) = Some(resolved_name.as_str()).filter(|name| !name.is_empty()) {
                match audio_mode {
                    crate::SessionPackageAudio::Referenced => {}
                    crate::SessionPackageAudio::Original => {
                        if let Ok(audio_bytes) = fs::read(&source_abs) {
                            let entry = format!("audio/{file_name}");
                            let entry_options =
                                crate::session_package::payload_entry_options(&entry);
                            zip.start_file(entry, entry_options)
                                .map_err(crate::song_store::zip_error)?;
                            zip.write_all(&audio_bytes)?;
                        }
                    }
                    crate::SessionPackageAudio::Prepared => {
                        // Decode once here so the receiving device does not have
                        // to. Entry renamed to .wav: the engine picks its decoder
                        // by extension, and PCM inside a ".mp3" fails to open.
                        let staging = std::env::temp_dir().join(format!(
                            "libretracks-prepare-song-{}-{file_name}.wav",
                            std::process::id()
                        ));
                        let prepared = crate::prepare_audio_to_wav(&source_abs, &staging);
                        // A full disk is not "this source is unreadable":
                        // skipping it would ship the song without its audio.
                        if let Err(ProjectError::Io(error)) = &prepared {
                            if crate::disk_space::is_disk_full(error) {
                                let _ = fs::remove_file(&staging);
                                return Err(prepared.unwrap_err());
                            }
                        }
                        if let Ok(info) = prepared {
                            prepared_sample_rate.get_or_insert(info.sample_rate);
                            if let Ok(prepared_bytes) = fs::read(&staging) {
                                let entry = crate::prepared_relative_path(file_name);
                                let entry = format!("audio/{entry}");
                                let entry_options =
                                    crate::session_package::payload_entry_options(&entry);
                                zip.start_file(entry, entry_options)
                                    .map_err(crate::song_store::zip_error)?;
                                zip.write_all(&prepared_bytes)?;
                            }
                        }
                        let _ = fs::remove_file(&staging);
                    }
                }
            }
        }

        // Bundle the waveform so the package opens instantly on another machine.
        // Resolve (and, if missing, generate) it in the per-file global cache,
        // then ship the encoded `.ltpeaks` bytes from disk. A failure here only
        // skips this clip's waveform, not its audio.
        if crate::load_or_generate_global_waveform(cache_root, song_dir, Path::new(&clip.file_path))
            .is_err()
        {
            continue;
        }
        let waveform_path = crate::global_waveform_file_path(cache_root, &source_abs);
        let Ok(waveform_bytes) = fs::read(&waveform_path) else {
            continue;
        };
        let stem = Path::new(&clip.file_path)
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("waveform");
        let waveform_entry = format!("waveforms/{stem}.waveform.ltpeaks");
        let waveform_options = crate::session_package::payload_entry_options(&waveform_entry);
        zip.start_file(waveform_entry, waveform_options)
        .map_err(crate::song_store::zip_error)?;
        zip.write_all(&waveform_bytes)?;
    }
    on_progress(total_files, total_files);

    zip.finish()
        .map_err(crate::song_store::zip_error)?;
    Ok(SongPackageExport {
        output_path: output_path.to_path_buf(),
    })
}

/// Inflate the bundled payload (source audio kept in memory, `.ltpeaks`
/// written into the project's waveform staging dir) and report progress once
/// per entry. This is the expensive, session-independent half of an import —
/// the caller runs it without holding the session lock so the UI stays
/// responsive while a large package decompresses.
/// Audio inflated out of a `.ltpkg`, staged on disk instead of held in RAM.
///
/// A full package of a live multitrack is gigabytes. Inflating every stem into
/// a `HashMap<String, Vec<u8>>` — which is what this used to be — peaked at the
/// package's entire audio size in heap before a single byte reached the disk,
/// and that peak is what the Android low-memory killer shot down while
/// importing a 2 GiB package on a 2.7 GiB phone. Each entry now lands in a
/// staging folder next to the destination and travels as a path.
///
/// Placing the audio is then a rename inside the same filesystem rather than a
/// second write, so this is also *less* I/O than before, not just less memory.
///
/// The staging folder is removed on drop: a failed import, or bundled audio the
/// merge decided not to use, leaves nothing behind.
#[derive(Debug, Default)]
pub struct StagedPackageAudio {
    /// `None` for a light package (nothing was staged, nothing to clean up).
    staging_dir: Option<PathBuf>,
    /// Original file name → the staged file holding its bytes.
    files: HashMap<String, PathBuf>,
    /// `video/<name>` entry → the staged video (paso 12).
    videos: HashMap<String, PathBuf>,
}

impl StagedPackageAudio {
    /// Build a payload from in-memory bytes, for tests that exercise the
    /// PLACING half without going through a real package.
    ///
    /// `staging_dir` is created and, as with an extracted payload, removed when
    /// the value is dropped — so a test gets the same cleanup semantics as
    /// production rather than a special case that hides them.
    pub fn from_bytes_for_tests(
        staging_dir: PathBuf,
        entries: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Result<Self, ProjectError> {
        fs::create_dir_all(&staging_dir)?;
        let mut staged = Self {
            staging_dir: Some(staging_dir.clone()),
            files: HashMap::new(),
            videos: HashMap::new(),
        };
        for (index, (file_name, bytes)) in entries.into_iter().enumerate() {
            let path = staging_dir.join(format!("{index}.audio"));
            fs::write(&path, bytes)?;
            staged.files.insert(file_name, path);
        }
        Ok(staged)
    }

    /// Add a staged video, for tests of the placing half (paso 12).
    pub fn add_video_for_tests(&mut self, entry_name: &str, bytes: &[u8]) -> Result<(), ProjectError> {
        let dir = self
            .staging_dir
            .clone()
            .ok_or_else(|| ProjectError::AudioDecode("no staging dir".into()))?;
        let path = dir.join(format!("video-{}", self.videos.len()));
        fs::write(&path, bytes)?;
        self.videos.insert(entry_name.to_string(), path);
        Ok(())
    }

    /// The staged file for a bundled source, by its original file name.
    pub fn get(&self, file_name: &str) -> Option<&Path> {
        self.files.get(file_name).map(PathBuf::as_path)
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn contains_key(&self, file_name: &str) -> bool {
        self.files.contains_key(file_name)
    }

    /// The staged video for a manifest `bundled_entry` (`video/<name>`).
    pub fn video(&self, entry_name: &str) -> Option<&Path> {
        self.videos.get(entry_name).map(PathBuf::as_path)
    }
}

impl Drop for StagedPackageAudio {
    fn drop(&mut self) {
        // Best effort: the staging dir lives under the destination project's
        // cache, so a leftover is untidy rather than dangerous, and there is
        // nothing useful to do with the error on an unwind.
        if let Some(dir) = self.staging_dir.take() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn extract_package_payload<R: Read + Seek>(
    song_dir: &Path,
    archive: &mut ZipArchive<R>,
    options: crate::ExtractOptions,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<StagedPackageAudio, ProjectError> {
    // The package still ships its `.ltpeaks`; we extract them into the legacy
    // project staging dir. The waveform loader's lazy migration then copies each
    // into the per-file global cache the first time the clip is loaded (keyed by
    // the audio's path+size+mtime on THIS machine), so a freshly imported
    // package opens without re-analysing on the destination.
    let waveform_dir = song_dir.join("cache").join("waveforms");
    fs::create_dir_all(&waveform_dir)?;

    // Under the destination's own cache/, so the staged bytes and their final
    // home share a filesystem and placing them is a rename.
    let staging_dir = song_dir
        .join("cache")
        .join(format!("import-staging-{}", timestamp_suffix()));
    let mut bundled_audio = StagedPackageAudio::default();
    let entry_total = archive.len();
    for index in 0..entry_total {
        let mut zip_file = archive
            .by_index(index)
            .map_err(crate::song_store::zip_error)?;
        let entry_name = zip_file.name().to_string();

        // Bundled videos (paso 12): staged like the audio; mobile leaves them.
        if let Some(name) = entry_name
            .strip_prefix("video/")
            .filter(|name| !name.is_empty() && !name.contains('/') && !name.contains('\\'))
        {
            if !options.skip_video {
                if bundled_audio.staging_dir.is_none() {
                    fs::create_dir_all(&staging_dir)?;
                    bundled_audio.staging_dir = Some(staging_dir.clone());
                }
                let staged_path = staging_dir.join(format!("{index}.{name}"));
                let mut staged = File::create(&staged_path)?;
                std::io::copy(&mut zip_file, &mut staged)?;
                drop(staged);
                bundled_audio.videos.insert(entry_name.clone(), staged_path);
            }
            on_progress(index + 1, entry_total);
            continue;
        }

        // Bundled source audio (full packages): stage it for the caller to place
        // into the destination project's audio/ folder.
        if let Some(file_name) = entry_name
            .strip_prefix("audio/")
            .filter(|name| !name.is_empty() && !name.contains('/') && !name.contains('\\'))
        {
            let file_name = file_name.to_string();
            if bundled_audio.staging_dir.is_none() {
                fs::create_dir_all(&staging_dir)?;
                // Registered before the first write, so the Drop cleanup covers
                // a failure partway through this very loop.
                bundled_audio.staging_dir = Some(staging_dir.clone());
            }
            // Named by index, not by `file_name`: a zip is free to carry two
            // `audio/` entries with the same name, and a staged file that
            // overwrites its predecessor would silently swap one stem for
            // another. The map still keys by name, matching the previous
            // last-one-wins behaviour, but no bytes are lost on the way.
            let staged_path = staging_dir.join(format!("{index}.audio"));
            let mut staged = File::create(&staged_path)?;
            std::io::copy(&mut zip_file, &mut staged)?;
            drop(staged);
            bundled_audio.files.insert(file_name, staged_path);
            on_progress(index + 1, entry_total);
            continue;
        }

        if let Some(file_name) = entry_name.strip_prefix("waveforms/").filter(|file_name| {
            !file_name.is_empty() && !file_name.contains('/') && !file_name.contains('\\')
        }) {
            let destination_path = waveform_dir.join(file_name);
            let mut bytes = Vec::new();
            zip_file.read_to_end(&mut bytes)?;
            fs::write(&destination_path, bytes)?;
        }
        on_progress(index + 1, entry_total);
    }

    Ok(bundled_audio)
}

/// The decompressed payload of a `.ltpkg`, before it is merged into a session.
///
/// Produced by [`extract_song_package`] (the slow, session-independent half of
/// an import) and consumed by [`merge_extracted_song_package`] (the fast half
/// that needs the current song). Splitting the two lets the desktop import run
/// decompression OUTSIDE the session lock, keeping the UI responsive while a
/// large package inflates.
///
/// Not `Clone`: `bundled_audio` owns a staging folder that is deleted on drop,
/// so a copy would hand two owners the same files.
#[derive(Debug)]
pub struct ExtractedSongPackage {
    manifest: SongPackageManifest,
    /// Source audio bundled in a full package, staged on disk and keyed by
    /// original file name. Empty for light packages.
    pub bundled_audio: StagedPackageAudio,
    /// The package carried videos and this import left them out on purpose
    /// (plan video-mobile, paso 08).
    pub videos_left_out: bool,
}

impl ExtractedSongPackage {
    /// Set when this is a reference package (plan `reference-mode`).
    pub fn reference(&self) -> Option<&crate::reference::ReferenceMeta> {
        self.manifest.reference.as_ref()
    }

    /// How long the song region this package becomes will be, read from the
    /// manifest alone: its nominal length, stretched to the furthest clip it
    /// carries. Same rule as the region [`merge_extracted_song_package`]
    /// builds, so the caller can pick a spot where the song fits BEFORE
    /// merging (the engine rejects a region that overlaps another song).
    pub fn region_span_seconds(&self) -> f64 {
        let furthest_clip_end = self
            .manifest
            .clips
            .iter()
            .map(|clip| clip.timeline_start_seconds + clip.duration_seconds)
            .fold(0.0_f64, f64::max);
        let furthest_video_end = self
            .manifest
            .video_clips
            .iter()
            .map(|clip| clip.timeline_start_seconds + clip.duration_seconds)
            .fold(0.0_f64, f64::max);
        self.manifest
            .duration_seconds
            .max(furthest_clip_end)
            .max(furthest_video_end)
    }
}

/// How an import resolves a package track whose name and kind already exist in
/// the destination session.
///
/// The default ([`MergeIntoExisting`](SongImportTrackMode::MergeIntoExisting))
/// appends the imported clips onto the existing track, which keeps a session
/// tidy when every song shares the same track layout. Users who order their set
/// by song want the opposite: a per-song track lane, even if two songs both
/// call a track "Bateria". `KeepSeparate` gives them that by always creating a
/// new track, and `SongFolder` does the same inside a folder named after the
/// song, for those who keep each song's tracks together. Surfaced as the
/// `song_track_layout` app setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SongImportTrackMode {
    /// Reuse a destination track with the same name and kind (default).
    #[default]
    MergeIntoExisting,
    /// Always create a new track, even when the name and kind already exist.
    /// Duplicate names are kept verbatim — the track keeps the name the package
    /// exported, so the user recognises it; only the ids differ. The new
    /// tracks belong to the imported song (`Track::song_region_id`).
    KeepSeparate,
    /// Like `KeepSeparate`, but every new track goes inside a new folder named
    /// after the song, which belongs to the song too: one folder per song.
    SongFolder,
}

pub fn import_song_package(
    song_dir: &Path,
    song: &Song,
    package_path: &Path,
    insert_at_seconds: f64,
    track_mode: SongImportTrackMode,
) -> Result<SongPackageImportResult, ProjectError> {
    let extracted = extract_song_package(song_dir, package_path, |_, _| {})?;
    merge_extracted_song_package(song, extracted, insert_at_seconds, track_mode)
}

/// Decompress a `.ltpkg`: validate the manifest, inflate bundled audio into
/// memory, and stage `.ltpeaks` waveforms into the project's cache dir. This is
/// the expensive half of an import and touches only `song_dir` (not the current
/// song), so the desktop app runs it WITHOUT holding the session lock.
///
/// `on_extract_progress(done, total)` fires once per zip entry as it inflates;
/// it runs on the calling thread and must be cheap.
pub fn extract_song_package(
    song_dir: &Path,
    package_path: &Path,
    on_extract_progress: impl FnMut(usize, usize),
) -> Result<ExtractedSongPackage, ProjectError> {
    let file = File::open(package_path)?;
    extract_song_package_from_reader(song_dir, file, on_extract_progress)
}

/// Same extraction, from any seekable reader rather than a path.
///
/// Android hands us a `content://` URI, not a filesystem path, and the only
/// reason the `.ltpkg` import copied the whole package into private storage
/// first was to produce something `File::open` would accept — a 2 GiB write at
/// the ~7 MB/s the WebView base64 bridge sustains, spent purely to satisfy an
/// argument type. `.ltset` stopped doing this in
/// docs/plans/completed/android-low-end/04-import-sin-staging.md; this is the same fix
/// for the song package.
pub fn extract_song_package_from_reader<R: Read + Seek>(
    song_dir: &Path,
    reader: R,
    on_extract_progress: impl FnMut(usize, usize),
) -> Result<ExtractedSongPackage, ProjectError> {
    extract_song_package_from_reader_with_options(
        song_dir,
        reader,
        crate::ExtractOptions::default(),
        on_extract_progress,
    )
}

/// Extraction with [`crate::ExtractOptions`] (mobile skips the videos).
pub fn extract_song_package_from_reader_with_options<R: Read + Seek>(
    song_dir: &Path,
    reader: R,
    options: crate::ExtractOptions,
    on_extract_progress: impl FnMut(usize, usize),
) -> Result<ExtractedSongPackage, ProjectError> {
    let mut archive =
        ZipArchive::new(reader).map_err(crate::song_store::zip_error)?;

    let mut manifest_json = String::new();
    archive
        .by_name("manifest.json")
        .map_err(crate::song_store::zip_error)?
        .read_to_string(&mut manifest_json)?;
    let manifest: SongPackageManifest = serde_json::from_str(&manifest_json)?;
    if !(libretracks_core::MIN_TRANSPOSE_SEMITONES..=libretracks_core::MAX_TRANSPOSE_SEMITONES)
        .contains(&manifest.region_transpose_semitones)
    {
        return Err(ProjectError::InvalidPackage(format!(
            "invalid region transpose semitones: {}",
            manifest.region_transpose_semitones
        )));
    }

    let videos_left_out = options.skip_video
        && (0..archive.len()).any(|index| {
            archive.by_index_raw(index).is_ok_and(|entry| {
                let name = entry.name().replace('\\', "/");
                name.starts_with("video/") && !name.ends_with('/')
            })
        });
    // Refuse a package that cannot fit BEFORE staging the first entry, from
    // the central directory (no decompression), as the `.ltset` import does.
    // The headroom is smaller than a whole session's: this is one song added
    // to a session that already has its cache.
    let mut uncompressed_total: u64 = 0;
    for index in 0..archive.len() {
        if let Ok(entry) = archive.by_index_raw(index) {
            if !(options.skip_video && entry.name().starts_with("video/")) {
                uncompressed_total = uncompressed_total.saturating_add(entry.size());
            }
        }
    }
    crate::disk_space::ensure_free_space(song_dir, uncompressed_total, 256 * 1024 * 1024)?;

    let bundled_audio =
        extract_package_payload(song_dir, &mut archive, options, on_extract_progress)?;
    Ok(ExtractedSongPackage {
        manifest,
        bundled_audio,
        videos_left_out,
    })
}

/// Point the original of an imported arrangement at the tracks and clip ids the
/// import gave its content. The `.ltpkg` import maps every package track to a
/// destination track (reused by name, or new with a fresh id) and renames clip
/// ids that collide; the original keeps its own clips, so it has to go through
/// the SAME maps or it would point at tracks that do not exist (or at the
/// destination session's own tracks that happen to share an id).
fn remap_structure_ids(
    mut structure: libretracks_core::SongStructure,
    track_ids: &HashMap<String, String>,
    clip_ids: &HashMap<String, String>,
) -> Result<libretracks_core::SongStructure, ProjectError> {
    let track = |id: &str| {
        track_ids
            .get(id)
            .cloned()
            .ok_or_else(|| ProjectError::InvalidPackage(format!("package track not found: {id}")))
    };
    // The original and every edited block (`stored_*`) keep their own clips.
    for clip in structure.stored_clips_mut() {
        clip.track_id = track(&clip.track_id)?;
        if let Some(id) = clip_ids.get(&clip.id) {
            clip.id = id.clone();
        }
    }
    for clip in structure.stored_midi_clips_mut() {
        clip.track_id = track(&clip.track_id)?;
    }
    for clip in structure.stored_video_clips_mut() {
        clip.track_id = track(&clip.track_id)?;
    }
    // Cue actions that address a track by id; a track the package does not
    // carry keeps its id (the action then targets nothing, as it would have).
    for cue in structure.stored_automation_cues_mut() {
        for action in &mut cue.actions {
            if let Some(track_id) = action.track_id_mut() {
                if let Some(id) = track_ids.get(track_id.as_str()) {
                    *track_id = id.clone();
                }
            }
        }
    }
    Ok(structure)
}

/// Merge an already-[`extract_song_package`]ed payload into `song`, producing
/// the updated song plus the metadata the caller needs to place audio and the
/// library entries. Fast and session-bound — the desktop app holds the session
/// lock only for this half.
pub fn merge_extracted_song_package(
    song: &Song,
    extracted: ExtractedSongPackage,
    insert_at_seconds: f64,
    track_mode: SongImportTrackMode,
) -> Result<SongPackageImportResult, ProjectError> {
    let ExtractedSongPackage {
        manifest,
        bundled_audio,
        ..
    } = extracted;
    let library_meta = manifest.library_meta.clone();
    let video_library_meta = manifest.video_library_meta.clone();

    let mut next_song = song.clone();
    // Tracks that already exist in the destination session. A package track
    // whose name and kind match one of these merges into it (clips append
    // there). This snapshot must NOT grow as we create tracks during import —
    // otherwise two package tracks sharing a name would collapse into the
    // first one. Matching the kind also keeps an audio and a MIDI track with
    // the same display name separate.
    let existing_tracks = next_song.tracks.clone();
    let mut used_track_ids = next_song
        .tracks
        .iter()
        .map(|track| track.id.clone())
        .collect::<HashSet<_>>();
    let mut used_clip_ids = next_song
        .clips
        .iter()
        .map(|clip| clip.id.clone())
        .collect::<HashSet<_>>();
    let mut used_midi_clip_ids = next_song
        .midi_clips
        .iter()
        .map(|clip| clip.id.clone())
        .collect::<HashSet<_>>();
    let insert_at_seconds = insert_at_seconds.max(0.0);
    let is_empty_session = next_song.tracks.is_empty()
        && next_song.clips.is_empty()
        && next_song.midi_clips.is_empty();

    // Resolve every manifest track to a destination track, keyed by the
    // manifest's own track id (unique within the package). This is what clips
    // are reassigned through below — keying by name would collapse two distinct
    // package tracks that happen to share a name into one, dumping both tracks'
    // clips onto the same destination track (e.g. a click landing on the
    // acoustic track). When a package track's name matches a track already in
    // the destination session we reuse that existing track, so its clips append
    // there; only genuinely new names create new tracks.
    let mut target_track_id_by_manifest_id: HashMap<String, String> = HashMap::new();
    // Known up front so per-song tracks can point at the song they belong to.
    let region_id = format!("region_import_{}", timestamp_suffix());
    let owning_region_id =
        (track_mode != SongImportTrackMode::MergeIntoExisting).then(|| region_id.clone());
    let song_folder_id = (track_mode == SongImportTrackMode::SongFolder).then(|| {
        let folder_id = unique_id("track", "song_folder", &mut used_track_ids);
        next_song.tracks.push(Track {
            eq: None,
            id: folder_id.clone(),
            name: manifest.song_title.clone(),
            kind: libretracks_core::TrackKind::Folder,
            parent_track_id: None,
            volume: 1.0,
            pan: 0.0,
            muted: false,
            solo: false,
            transpose_enabled: true,
            audio_to: "master".to_string(),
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
            song_region_id: Some(region_id.clone()),
        });
        folder_id
    });
    // First pass: where every package track lands. Merging happens only into
    // tracks that already existed in the destination session — not tracks we
    // create in THIS import, so two package tracks sharing a name stay
    // separate. Under `KeepSeparate` we skip the lookup entirely and always
    // create a new track. A merged track keeps the destination's mix: that mix
    // belongs to the session, not to the song.
    let mut new_track_ids: HashSet<String> = HashSet::new();
    for track in &manifest.tracks {
        if track_mode == SongImportTrackMode::MergeIntoExisting {
            if let Some(existing) = existing_tracks
                .iter()
                .find(|existing| existing.name == track.name && existing.kind == track.kind)
            {
                target_track_id_by_manifest_id.insert(track.id.clone(), existing.id.clone());
                continue;
            }
        }
        let track_id = unique_id("track", &track.id, &mut used_track_ids);
        new_track_ids.insert(track_id.clone());
        target_track_id_by_manifest_id.insert(track.id.clone(), track_id);
    }
    // Second pass: build the new tracks with the mix they were exported with.
    // Solo is the one thing left behind: a soloed track would silence the
    // rest of the destination session.
    for track in &manifest.tracks {
        let track_id = target_track_id_by_manifest_id[&track.id].clone();
        if !new_track_ids.contains(&track_id) {
            continue;
        }
        // The package's folder when it travelled; otherwise the song's folder
        // (or the top level).
        let parent_track_id = track
            .parent_track_id
            .as_ref()
            .and_then(|parent| target_track_id_by_manifest_id.get(parent))
            .cloned()
            .or_else(|| song_folder_id.clone());
        // The exported route travels verbatim (an output the destination
        // device lacks plays through the main pair, see
        // `parse_audio_output_route`). Only "master" inside the song's folder
        // becomes "inherit", so it sums through the folder the way a track the
        // user drags into a folder does.
        let audio_to = if parent_track_id.is_some()
            && parent_track_id == song_folder_id
            && track.audio_to.trim().eq_ignore_ascii_case("master")
        {
            "inherit".to_string()
        } else {
            track.audio_to.clone()
        };
        next_song.tracks.push(Track {
            // El EQ viaja con la pista, recortado como cualquier entrada
            // (plan track-eq). Pistas de audio y carpetas (track-eq-2, E9).
            eq: libretracks_core::track_eq::track_kind_takes_eq(track.kind)
                .then(|| track.eq.as_ref().map(|eq| eq.sanitized()))
                .flatten(),
            id: track_id.clone(),
            name: track.name.clone(),
            kind: track.kind,
            parent_track_id,
            volume: track.volume,
            pan: track.pan,
            muted: track.muted,
            solo: false,
            transpose_enabled: track.transpose_enabled,
            audio_to,
            channel_mode: track.channel_mode.clone(),
            color: track.color.clone(),
            auto_created: false,
            midi_port: track.midi_port.clone(),
            midi_channel: track.midi_channel,
            midi_enabled: track.midi_enabled,
            collapsed: track.collapsed,
            height_offset: track.height_offset,
            match_aliases: track.match_aliases.clone(),
            guide: None,
            // The package's region ids are the source session's; whether the
            // imported tracks belong to the new song is the track mode's call.
            song_region_id: owning_region_id.clone(),
        });
    }

    // Ids the imported content ended up with (they change on a collision), so
    // the original of an arrangement can follow them.
    let mut clip_id_by_manifest_id: HashMap<String, String> = HashMap::new();
    for clip in &manifest.clips {
        let target_track_id = target_track_id_by_manifest_id
            .get(&clip.track_id)
            .cloned()
            .ok_or_else(|| ProjectError::InvalidPackage("package track not found".into()))?;
        let clip_id = unique_id("clip", &clip.id, &mut used_clip_ids);
        clip_id_by_manifest_id.insert(clip.id.clone(), clip_id.clone());
        next_song.clips.push(Clip { owner_region_id: None,
            id: clip_id,
            track_id: target_track_id,
            file_path: clip.file_path.clone(),
            timeline_start_seconds: clip.timeline_start_seconds + insert_at_seconds,
            source_start_seconds: clip.source_start_seconds,
            duration_seconds: clip.duration_seconds,
            gain: clip.gain,
            fade_in_seconds: clip.fade_in_seconds,
            fade_out_seconds: clip.fade_out_seconds,
            fade_in_curve: None,
            fade_out_curve: None,
            color: clip.color.clone(),
        });
    }

    for clip in &manifest.midi_clips {
        let target_track_id = target_track_id_by_manifest_id
            .get(&clip.track_id)
            .cloned()
            .ok_or_else(|| ProjectError::InvalidPackage("package MIDI track not found".into()))?;
        let mut imported = clip.clone();
        imported.id = unique_id("midi_clip", &clip.id, &mut used_midi_clip_ids);
        imported.track_id = target_track_id;
        imported.timeline_start_seconds += insert_at_seconds;
        next_song.midi_clips.push(imported);
    }

    // Video clips go through the same track map, keyed by the package's own
    // track id, so they land on the video track they were exported with.
    let mut used_video_clip_ids = next_song
        .video_clips
        .iter()
        .map(|clip| clip.id.clone())
        .collect::<HashSet<_>>();
    for clip in &manifest.video_clips {
        let target_track_id = target_track_id_by_manifest_id
            .get(&clip.track_id)
            .cloned()
            .ok_or_else(|| ProjectError::InvalidPackage("package video track not found".into()))?;
        let mut imported = clip.clone();
        imported.id = unique_id("video_clip", &clip.id, &mut used_video_clip_ids);
        imported.track_id = target_track_id;
        imported.timeline_start_seconds += insert_at_seconds;
        next_song.video_clips.push(imported);
    }

    // Two songs imported from the same DAW carry the same marker ids
    // ("marker_import_intro"), and so does a package imported twice. The engine
    // refuses the whole session over one repeated id, so the incoming markers
    // are the ones renamed, together with whatever names them in their song.
    let mut used_marker_bases = marker_ids::used_marker_bases(&next_song);
    let mut marker_id_map = marker_ids::MarkerIdMap::new();
    let structure_markers = manifest
        .structure
        .iter()
        .flat_map(|structure| structure.original.section_markers.iter());
    let incoming_bases: std::collections::BTreeSet<&str> = manifest
        .section_markers
        .iter()
        .chain(structure_markers)
        .map(|marker| libretracks_core::chart_link_marker_id(&marker.id))
        .collect();
    let clashing: Vec<&str> = incoming_bases
        .iter()
        .copied()
        .filter(|base| used_marker_bases.contains(*base))
        .collect();
    used_marker_bases.extend(incoming_bases.iter().map(|base| base.to_string()));
    for base in clashing {
        let fresh = marker_ids::fresh_marker_base(base, &mut used_marker_bases);
        marker_id_map.insert(base.to_string(), fresh);
    }
    for marker in &manifest.section_markers {
        let mut marker = marker.clone();
        marker_ids::remap_marker_id(&mut marker.id, &marker_id_map);
        marker.start_seconds += insert_at_seconds;
        next_song.section_markers.push(marker);
    }
    next_song.section_markers.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Region span has to cover every clip that landed inside it, not
    // just the manifest's nominal duration. Older packages were
    // exported with a region length that didn't always account for
    // clips extending past region.end_seconds (the exporter filters
    // by timeline_start only), so taking the max of "manifest length"
    // and "furthest clip end among the freshly-inserted clips" keeps
    // imports of those packages valid against the engine's
    // "clip-must-live-inside-its-region" invariant.
    let imported_clip_count = manifest.clips.len();
    let furthest_clip_end_offset = next_song
        .clips
        .iter()
        .rev()
        .take(imported_clip_count)
        .map(|clip| (clip.timeline_start_seconds + clip.duration_seconds) - insert_at_seconds)
        .fold(0.0_f64, f64::max);
    let furthest_video_end_offset = manifest
        .video_clips
        .iter()
        .map(|clip| clip.timeline_start_seconds + clip.duration_seconds)
        .fold(0.0_f64, f64::max);
    let region_span = manifest
        .duration_seconds
        .max(furthest_clip_end_offset)
        .max(furthest_video_end_offset);
    let mut region = SongRegion { crossfade_seconds: None, crossfade_shape: None,
        drum_loop: manifest.region_loop.clone(),
        lyrics: manifest.region_lyrics.clone(),
        id: region_id,
        name: manifest.song_title.clone(),
        start_seconds: insert_at_seconds,
        end_seconds: insert_at_seconds + region_span,
        transpose_semitones: manifest.region_transpose_semitones,
        key: manifest.region_key.clone(),
        key_changes: manifest.region_key_changes.clone(),
        warp_enabled: manifest.region_warp_enabled,
        warp_source_bpm: manifest.region_warp_source_bpm,
        master: manifest.region_master.clone(),
        compact_column_width_rem: None,
        chart: manifest.region_chart.clone(),
        cover_image: manifest.region_cover_image.clone(),
        voice_guide_count_style: manifest.region_voice_guide_count_style,
        structure: manifest
            .structure
            .clone()
            .map(|structure| {
                remap_structure_ids(structure, &target_track_id_by_manifest_id, &clip_id_by_manifest_id)
            })
            .transpose()?,
            pitch_changes: Vec::new(),
            medley: None,
    };
    marker_ids::remap_region_marker_ids(&mut region, &marker_id_map);
    next_song.regions.push(region);
    next_song.regions.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // El tempo de arranque sólo sale del primer marcador si ese marcador está
    // en el inicio de la canción. Si está a mitad (un cambio de tempo), usarlo
    // como base hacía que el bucle de abajo lo descartara por redundante y el
    // cambio se perdía al importar.
    let injected_bpm = manifest
        .tempo_markers
        .first()
        .filter(|marker| marker.start_seconds <= 0.01)
        .map(|marker| marker.bpm)
        .unwrap_or(manifest.base_bpm);
    if is_empty_session {
        next_song.bpm = injected_bpm;
    } else if (song_bpm_at(&next_song, insert_at_seconds) - injected_bpm).abs() > 0.001 {
        next_song.tempo_markers.push(TempoMarker {
            id: format!("tempo_marker_import_{}", timestamp_suffix()),
            start_seconds: insert_at_seconds,
            bpm: injected_bpm,
            ramp: false,
            source_bpm: None,
        });
    }
    for marker in &manifest.tempo_markers {
        let mut marker = marker.clone();
        marker.start_seconds += insert_at_seconds;
        if (song_bpm_at(&next_song, marker.start_seconds) - marker.bpm).abs() > 0.001 {
            next_song.tempo_markers.push(marker);
        }
    }
    next_song.tempo_markers.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let injected_signature = manifest
        .time_signature_markers
        .first()
        .filter(|marker| marker.start_seconds <= 0.01)
        .map(|marker| marker.signature.clone())
        .unwrap_or(manifest.base_time_signature.clone());
    if is_empty_session {
        next_song.time_signature = injected_signature.clone();
    } else if song_time_signature_at(&next_song, insert_at_seconds) != injected_signature {
        next_song.time_signature_markers.push(TimeSignatureMarker {
            id: format!("time_signature_marker_import_{}", timestamp_suffix()),
            start_seconds: insert_at_seconds,
            signature: injected_signature,
        });
    }
    for marker in &manifest.time_signature_markers {
        let mut marker = marker.clone();
        marker.start_seconds += insert_at_seconds;
        if song_time_signature_at(&next_song, marker.start_seconds) != marker.signature {
            next_song.time_signature_markers.push(marker);
        }
    }
    next_song.time_signature_markers.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    next_song.duration_seconds = next_song
        .duration_seconds
        .max(insert_at_seconds + region_span);

    Ok(SongPackageImportResult {
        song: next_song,
        package_title: manifest.song_title,
        library_meta,
        video_library_meta,
        bundled_audio,
    })
}

/// `<root>/<name>`, suffixed `-1`, `-2`… on a (case-folded) repeat.
fn unique_entry_name(reserved_lower: &mut HashSet<String>, root: &str, file_name: &str) -> String {
    let path = Path::new(file_name);
    let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or("video");
    let extension = path.extension().and_then(|v| v.to_str());
    let mut index = 0_u32;
    loop {
        let name = match (index, extension) {
            (0, Some(ext)) => format!("{stem}.{ext}"),
            (0, None) => stem.to_string(),
            (n, Some(ext)) => format!("{stem}-{n}.{ext}"),
            (n, None) => format!("{stem}-{n}"),
        };
        let candidate = format!("{root}/{name}");
        if reserved_lower.insert(candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

fn unique_id(prefix: &str, seed: &str, used: &mut HashSet<String>) -> String {
    let mut index = 0_u32;
    loop {
        let suffix = if index == 0 {
            String::new()
        } else {
            format!("-{index}")
        };
        let candidate = format!("{prefix}_{seed}{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        index += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::{
        validate_song, MarkerKind, MidiEvent, MidiEventKind, SongMaster, TrackKind,
    };
    use tempfile::tempdir;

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

    fn clip(id: &str, track_id: &str, start: f64, duration: f64) -> Clip {
        Clip { owner_region_id: None,
            id: id.into(),
            track_id: track_id.into(),
            file_path: "audio/loop.wav".into(),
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

    fn midi_track(id: &str, name: &str, channel: u8, port: Option<&str>) -> Track {
        Track {
            eq: None,
            id: id.into(),
            name: name.into(),
            kind: TrackKind::Midi,
            parent_track_id: None,
            volume: 1.0,
            pan: 0.0,
            muted: false,
            solo: false,
            transpose_enabled: false,
            audio_to: "master".into(),
            channel_mode: Default::default(),
            color: None,
            auto_created: false,
            midi_port: port.map(str::to_string),
            midi_channel: channel,
            midi_enabled: true,
            collapsed: false,
            height_offset: None,
            match_aliases: Vec::new(),
            guide: None,
            song_region_id: None,
        }
    }

    fn program_event(id: &str, at_seconds: f64, program: u8) -> MidiEvent {
        MidiEvent {
            id: id.into(),
            at_seconds,
            channel: None,
            kind: MidiEventKind::ProgramChange { program },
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
            key: None,
            warp_enabled: false,
            warp_source_bpm: None,
            master: SongMaster::default(),
            compact_column_width_rem: None,
            chart: None,
            cover_image: None,
            voice_guide_count_style: None,
            structure: None,
            pitch_changes: Vec::new(),
            medley: None,
        }
    }

    fn song() -> Song {
        Song {
            id: "s".into(),
            title: "Set".into(),
            artist: None,
            key: None,
            bpm: 120.0,
            time_signature: "4/4".into(),
            duration_seconds: 60.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions: vec![region("r1", "Verse", 0.0, 30.0)],
            tracks: vec![track("t1", "Drums")],
            clips: vec![clip("c1", "t1", 4.0, 8.0)],
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![libretracks_core::Marker { owner_region_id: None,
                id: "m1".into(),
                name: "Drop".into(),
                start_seconds: 5.0,
                digit: None,
                kind: MarkerKind::Custom,
                variant: None,
                color: None,
                category_override: None,
                cue_name: None,
            }],
        }
    }

    #[test]
    fn normalize_package_file_path_uses_forward_slashes() {
        assert_eq!(
            normalize_package_file_path("a\\b\\c.wav"),
            "a/b/c.wav".to_string()
        );
    }

    #[test]
    fn unique_id_appends_a_suffix_only_on_collision() {
        let mut used = HashSet::new();
        assert_eq!(unique_id("clip", "abc", &mut used), "clip_abc");
        assert_eq!(unique_id("clip", "abc", &mut used), "clip_abc-1");
        assert_eq!(unique_id("clip", "abc", &mut used), "clip_abc-2");
    }

    #[test]
    fn song_bpm_at_returns_the_latest_marker_value() {
        let mut s = song();
        s.tempo_markers = vec![
            TempoMarker {
                id: "a".into(),
                start_seconds: 0.0,
                bpm: 100.0,
                ramp: false,
                source_bpm: None,
            },
            TempoMarker {
                id: "b".into(),
                start_seconds: 10.0,
                bpm: 140.0,
                ramp: false,
                source_bpm: None,
            },
        ];
        assert_eq!(song_bpm_at(&s, 5.0), 100.0);
        assert_eq!(song_bpm_at(&s, 12.0), 140.0);
        // No marker at-or-before -> base bpm.
        s.tempo_markers.clear();
        assert_eq!(song_bpm_at(&s, 5.0), 120.0);
    }

    #[test]
    fn song_time_signature_at_returns_the_latest_marker_value() {
        let mut s = song();
        s.time_signature_markers = vec![TimeSignatureMarker {
            id: "ts".into(),
            start_seconds: 8.0,
            signature: "3/4".into(),
        }];
        assert_eq!(song_time_signature_at(&s, 4.0), "4/4");
        assert_eq!(song_time_signature_at(&s, 10.0), "3/4");
    }

    /// Plan crossfade, paso 10 (C6): una canción suelta de un medley con
    /// crossfade se exporta sin él, con SUS clips y sin los de la saliente que
    /// caen en la ventana, y se importa limpia.
    #[test]
    fn a_song_package_of_a_crossfaded_song_carries_no_crossfade_and_no_outgoing_clips() {
        let dir = tempdir().expect("tempdir");
        let mut file_form = song();
        file_form.duration_seconds = 100.0;
        file_form.regions = vec![region("a", "A", 0.0, 40.0), region("b", "B", 40.0, 80.0)];
        for r in &mut file_form.regions {
            r.medley = Some("M".into());
        }
        file_form.regions[1].crossfade_seconds = Some(4.0);
        // Un clip de A dentro de lo que será la ventana (37 s) y uno de B (45 s).
        file_form.clips = vec![clip("a-late", "t1", 37.0, 2.0), clip("b-1", "t1", 45.0, 4.0)];
        file_form.section_markers.clear();
        let mut working = file_form.clone();
        libretracks_core::crossfade::expand_crossfades(&mut working);
        assert!(working.regions[1].start_seconds < working.regions[0].end_seconds);

        let package_path = dir.path().join("b.ltpkg");
        export_region_as_package(dir.path(), dir.path(), &working, "b", &package_path, false)
            .expect("export B");
        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            dir.path(),
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import B");
        assert_eq!(result.song.regions.len(), 1);
        assert_eq!(result.song.regions[0].crossfade_seconds, None);
        let ids: Vec<&str> = result.song.clips.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(result.song.clips.len(), 1, "solo el clip de B: {ids:?}");
        assert!(validate_song(&result.song).is_ok());
    }

    #[test]
    fn export_then_import_round_trips_into_a_valid_song() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let source = song();
        let package_path = song_dir.join("verse.ltsong");

        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export region");
        assert!(package_path.exists());

        // Import into a fresh empty session at offset 0.
        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            song_dir,
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import package");

        assert_eq!(result.package_title, "Verse");
        // The drums track and its clip came across.
        assert_eq!(result.song.tracks.len(), 1);
        assert_eq!(result.song.clips.len(), 1);
        assert_eq!(result.song.regions.len(), 1);
        // The imported region must span the clip so the song stays valid.
        assert!(validate_song(&result.song).is_ok());
    }

    /// Caso real: canción exportada en ligero desde una sesión cuyos clips
    /// apuntan a `audio/loop.wav` (relativo a ESA sesión) e importada en otra
    /// sesión: la ruta se leía contra la carpeta destino y todo salía como
    /// archivo que falta. El paquete ligero debe llevar la ruta absoluta.
    #[test]
    fn a_light_package_points_at_the_source_session_audio() {
        let source_dir = tempdir().expect("source");
        let destination_dir = tempdir().expect("destination");
        let source = song();
        let package_path = source_dir.path().join("verse.ltpkg");
        fs::create_dir_all(source_dir.path().join("audio")).expect("audio dir");
        fs::write(
            source_dir.path().join("library.json"),
            r#"{"assets":[{"filePath":"audio/loop.wav","folderPath":"Verse"}]}"#,
        )
        .expect("library");

        export_region_as_package(
            source_dir.path(),
            source_dir.path(),
            &source,
            "r1",
            &package_path,
            false,
        )
        .expect("export light");
        let result = import_song_package(
            destination_dir.path(),
            &empty_destination(),
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import");

        let expected = normalize_package_file_path(
            &source_dir.path().join("audio/loop.wav").to_string_lossy(),
        );
        assert_eq!(result.song.clips.len(), 1);
        assert_eq!(result.song.clips[0].file_path, expected);
        assert!(result
            .library_meta
            .iter()
            .all(|entry| entry.file_path == expected));
    }

    #[test]
    fn absolute_reference_leaves_absolute_paths_and_uris_alone() {
        let dir = Path::new(if cfg!(windows) { "C:/s" } else { "/s" });
        assert_eq!(absolute_reference(dir, "content://x/1"), "content://x/1");
        let absolute = if cfg!(windows) { "D:/m/a.wav" } else { "/m/a.wav" };
        assert_eq!(absolute_reference(dir, absolute), absolute);
        assert!(absolute_reference(dir, "audio/a.wav").ends_with("s/audio/a.wav"));
    }

    /// Un cambio de tempo a mitad de canción sobrevive a exportar e importar
    /// (antes el import tomaba su BPM como base y lo descartaba).
    #[test]
    fn a_mid_song_tempo_change_survives_the_round_trip() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        source.tempo_markers = vec![TempoMarker {
            id: "t".into(),
            start_seconds: 2.0,
            bpm: 90.0,
            ramp: false,
            source_bpm: None,
        }];
        source.time_signature_markers = vec![TimeSignatureMarker {
            id: "ts".into(),
            start_seconds: 2.0,
            signature: "3/4".into(),
        }];
        let package_path = song_dir.join("verse.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export region");

        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            tempo_markers: vec![],
            time_signature_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            song_dir,
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import package");

        let region_start = source.regions[0].start_seconds;
        assert_eq!(result.song.bpm, source.bpm);
        assert_eq!(result.song.tempo_markers.len(), 1);
        assert!((result.song.tempo_markers[0].start_seconds - (2.0 - region_start)).abs() < 1e-9);
        assert_eq!(result.song.tempo_markers[0].bpm, 90.0);
        assert_eq!(result.song.time_signature, source.time_signature);
        assert_eq!(result.song.time_signature_markers.len(), 1);
        assert_eq!(result.song.time_signature_markers[0].signature, "3/4");
    }

    /// Plan drum-loops, paso 12: el loop de la canción viaja en el `.ltpkg`
    /// (también las plantillas de canción, que usan este formato).
    #[test]
    fn a_song_package_round_trip_keeps_the_drum_loop() {
        use libretracks_core::drum_loops::{DrumKit, KitRef, LoopPattern, PatternSignature, RegionLoop};
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        let region_loop = RegionLoop {
            pattern: LoopPattern {
                id: "p".into(),
                name: "Shaker".into(),
                kit: KitRef::Embedded { kit: DrumKit { id: "k".into(), name: "K".into(), sounds: vec![] } },
                bpm: 100.0,
                signature: PatternSignature::default(),
                steps_per_beat: 4,
                bars: 1,
                swing: 0.0,
                rows: vec![],
            },
            autostart: true,
            initial_rows: vec![],
        };
        source.regions[0].drum_loop = Some(region_loop.clone());
        let package_path = song_dir.join("verse.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false).expect("export region");
        let empty = Song { tracks: vec![], clips: vec![], regions: vec![], section_markers: vec![], ..song() };
        let result =
            import_song_package(song_dir, &empty, &package_path, 0.0, SongImportTrackMode::default()).expect("import");
        assert_eq!(result.song.regions[0].drum_loop, Some(region_loop));
    }

    /// Plan lyrics-sync, paso 03: el vínculo de letra viaja entero en el
    /// `.ltpkg` (nombre, id, correcciones y pasos).
    #[test]
    fn a_song_package_round_trip_keeps_the_lyrics_link() {
        use libretracks_core::{
            LyricsLink, LyricsSoftware, LyricsStep, OverrideTarget, RegionLyrics, SectionOverride,
            StepMode,
        };
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        let lyrics = RegionLyrics {
            enabled: true,
            links: vec![LyricsLink {
                software: LyricsSoftware::Holyrics,
                presentation_id: Some("812".into()),
                presentation_name: "Way Maker".into(),
                overrides: vec![SectionOverride {
                    marker_id: "m1".into(),
                    target: OverrideTarget::Group { label: "Coro 1".into() },
                }],
                slides: vec![libretracks_core::SlideSelection { marker_id: "m1".into(), indexes: vec![3, 4] }],
                start: Some(libretracks_core::StartTarget::Clear),
            }],
            steps: vec![LyricsStep { marker_id: "m1".into(), offset_beats: 8.0 }],
            step_mode: StepMode::Manual,
            sections: vec![libretracks_core::SectionTiming {
                marker_id: "m1".into(),
                timing: libretracks_core::SlideTiming::EveryBars { bars: 2 },
            }],
            leads: vec![],
            lead: None,
        };
        source.regions[0].lyrics = Some(lyrics.clone());
        let package_path = song_dir.join("lyrics.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false).expect("export region");
        let empty = Song { tracks: vec![], clips: vec![], regions: vec![], section_markers: vec![], ..song() };
        let result =
            import_song_package(song_dir, &empty, &package_path, 0.0, SongImportTrackMode::default()).expect("import");
        assert_eq!(result.song.regions[0].lyrics, Some(lyrics));
    }

    /// Un bloque editado que usa una pista que solo está en él: exportar la
    /// canción lleva esa pista, e importarla deja el bloque apuntando a una
    /// pista que existe en la sesión de destino.
    #[test]
    fn an_edited_block_survives_a_song_package_round_trip() {
        use libretracks_core::{
            Arrangement, ArrangementBlock, BlockContent, OriginalSection, OriginalSnapshot,
            SongStructure,
        };
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        source.tracks.push(track("t2", "Solo coro 2"));
        let marker = source.section_markers[0].clone();
        source.regions[0].structure = Some(SongStructure {
            original: OriginalSnapshot {
                origin_seconds: 0.0,
                duration_seconds: 30.0,
                base_bpm: 120.0,
                base_time_signature: "4/4".into(),
                clips: vec![clip("c1", "t1", 4.0, 8.0)],
                section_markers: vec![libretracks_core::Marker { owner_region_id: None,
                    start_seconds: 0.0,
                    kind: MarkerKind::Chorus,
                    ..marker
                }],
                ..Default::default()
            },
            sections: vec![OriginalSection {
                marker_id: "m1".into(),
                start_seconds: 0.0,
                end_seconds: 30.0,
            }],
            arrangements: vec![Arrangement {
                id: "doble".into(),
                name: "Doble".into(),
                blocks: vec![
                    ArrangementBlock {
                        id: "b1".into(),
                        section_marker_id: "m1".into(),
                        content: None,
                    },
                    ArrangementBlock {
                        id: "b2".into(),
                        section_marker_id: "m1".into(),
                        content: Some(BlockContent {
                            duration_seconds: 30.0,
                            clips: vec![clip("propio", "t2", 2.0, 4.0)],
                            ..Default::default()
                        }),
                    },
                ],
            }],
            applied_arrangement_id: None,
        });
        let package_path = song_dir.join("coro.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export region");

        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            song_dir,
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import package");

        let structure = result.song.regions[0].structure.as_ref().expect("estructura");
        let content = structure.arrangements[0].blocks[1]
            .content
            .as_ref()
            .expect("el bloque editado llega con lo suyo");
        assert_eq!(content.clips.len(), 1);
        let track_id = &content.clips[0].track_id;
        let track = result
            .song
            .tracks
            .iter()
            .find(|t| &t.id == track_id)
            .expect("la pista del bloque existe en el destino");
        assert_eq!(track.name, "Solo coro 2");
        assert!(validate_song(&result.song).is_ok());
    }

    #[test]
    fn importing_a_song_twice_keeps_marker_ids_unique_and_its_links_attached() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        source.regions[0].chart = Some(
            serde_json::from_value(serde_json::json!({
                "text": "[Drop]", "links": [{"markerId": "m1", "section": 0}]
            }))
            .expect("chart"),
        );
        let package_path = song_dir.join("dos.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export region");

        let result = import_song_package(
            song_dir,
            &source,
            &package_path,
            60.0,
            SongImportTrackMode::default(),
        )
        .expect("import package");

        let ids: Vec<&str> = result.song.section_markers.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["m1", "m1_2"]);
        let link = |i: usize| {
            result.song.regions[i].chart.as_ref().unwrap().links[0].marker_id.as_str()
        };
        assert_eq!((link(0), link(1)), ("m1", "m1_2"));
    }

    #[test]
    fn export_includes_only_midi_events_triggered_inside_the_region() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        source.regions = vec![region("r1", "Chorus", 10.0, 20.0)];
        source.tracks = vec![midi_track("midi", "Lyrics", 7, Some("FreeShow"))];
        source.clips.clear();
        source.midi_clips = vec![
            MidiClip {
                origin: None,
                lead: None,
                id: "crossing".into(),
                track_id: "midi".into(),
                timeline_start_seconds: 8.0,
                name: "Cues".into(),
                events: vec![
                    program_event("before", 1.0, 1),
                    program_event("at_start", 2.0, 2),
                    program_event("inside", 5.0, 3),
                    program_event("at_end", 12.0, 4),
                ],
                color: None,
            },
            MidiClip {
                origin: None,
                lead: None,
                id: "inside_clip".into(),
                track_id: "midi".into(),
                timeline_start_seconds: 15.0,
                name: "Lights".into(),
                events: vec![program_event("later", 1.0, 5)],
                color: None,
            },
            MidiClip {
                origin: None,
                lead: None,
                id: "outside".into(),
                track_id: "midi".into(),
                timeline_start_seconds: 25.0,
                name: "Other song".into(),
                events: vec![program_event("not_exported", 0.0, 6)],
                color: None,
            },
        ];

        let package_path = song_dir.join("chorus.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export MIDI region");

        let mut destination = song();
        destination.tracks.clear();
        destination.clips.clear();
        destination.midi_clips.clear();
        destination.regions.clear();
        destination.section_markers.clear();
        let result = import_song_package(
            song_dir,
            &destination,
            &package_path,
            100.0,
            SongImportTrackMode::default(),
        )
        .expect("import MIDI region");

        assert_eq!(result.song.tracks.len(), 1);
        let imported_track = &result.song.tracks[0];
        assert_eq!(imported_track.kind, TrackKind::Midi);
        assert_eq!(imported_track.midi_channel, 7);
        assert_eq!(imported_track.midi_port.as_deref(), Some("FreeShow"));
        assert_eq!(result.song.midi_clips.len(), 2);

        let mut triggers = result
            .song
            .midi_clips
            .iter()
            .flat_map(|clip| {
                clip.events.iter().map(|event| {
                    (
                        event.id.as_str(),
                        clip.timeline_start_seconds + event.at_seconds,
                    )
                })
            })
            .collect::<Vec<_>>();
        triggers.sort_by(|left, right| left.1.partial_cmp(&right.1).unwrap());
        assert_eq!(triggers.len(), 3);
        assert_eq!(triggers[0].0, "at_start");
        assert!((triggers[0].1 - 100.0).abs() < 1e-6);
        assert_eq!(triggers[1].0, "inside");
        assert!((triggers[1].1 - 103.0).abs() < 1e-6);
        assert_eq!(triggers[2].0, "later");
        assert!((triggers[2].1 - 106.0).abs() < 1e-6);
        assert!(validate_song(&result.song).is_ok());
    }

    #[test]
    fn full_export_bundles_audio_and_import_exposes_it() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let source = song();

        // The clip references audio/loop.wav (relative to song_dir); create it so
        // the exporter can bundle its bytes. Content is opaque to bundling.
        fs::create_dir_all(song_dir.join("audio")).expect("audio dir");
        fs::write(
            song_dir.join("audio").join("loop.wav"),
            b"RIFF....fake-wav-bytes",
        )
        .expect("write fake audio");

        let package_path = song_dir.join("verse.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, true)
            .expect("export full");

        // The archive must contain an audio/ entry and the manifest flag.
        let file = File::open(&package_path).expect("open pkg");
        let mut archive = ZipArchive::new(file).expect("zip");
        let mut has_audio = false;
        for i in 0..archive.len() {
            let name = archive.by_index(i).expect("entry").name().to_string();
            if name.starts_with("audio/") {
                has_audio = true;
            }
        }
        assert!(has_audio, "full package must bundle audio/");

        // Import surfaces the bundled bytes keyed by original file name.
        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let target = tempdir().expect("target");
        let result = import_song_package(
            target.path(),
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import full");
        assert_eq!(result.bundled_audio.len(), 1);
        assert!(result.bundled_audio.contains_key("loop.wav"));
    }

    /// The point of the staging rewrite: bundled audio reaches the caller as a
    /// file on disk, not as bytes in a map. Inflating a full multitrack package
    /// into memory is what the Android low-memory killer shot down.
    #[test]
    fn bundled_audio_is_staged_on_disk_not_held_in_memory() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let source = song();
        fs::create_dir_all(song_dir.join("audio")).expect("audio dir");
        fs::write(song_dir.join("audio").join("loop.wav"), b"RIFF-the-real-bytes")
            .expect("write audio");

        let package_path = song_dir.join("verse.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, true)
            .expect("export full");

        let target = tempdir().expect("target");
        let extracted = extract_song_package(target.path(), &package_path, |_, _| {})
            .expect("extract");

        let staged = extracted
            .bundled_audio
            .get("loop.wav")
            .expect("loop.wav staged")
            .to_path_buf();
        assert!(
            staged.is_file(),
            "bundled audio must live on disk at {}",
            staged.display()
        );
        assert_eq!(
            fs::read(&staged).expect("read staged"),
            b"RIFF-the-real-bytes",
            "the staged file must carry the original bytes"
        );

        // Dropping the payload takes the staging folder with it, so an import
        // that fails partway leaves no orphaned gigabytes behind.
        drop(extracted);
        assert!(
            !staged.exists(),
            "staging must be cleaned up when the payload is dropped"
        );
    }

    /// Staged files are named by zip index, not by display name.
    ///
    /// A zip is case-SENSITIVE, so `Take.wav` and `take.wav` are two entries
    /// with two sets of bytes. Windows and FAT-formatted SD cards are not, so
    /// staging them under their own names would have the second silently
    /// overwrite the first — one stem playing as another. This project has
    /// already been bitten by case-folding filesystems once, in the library
    /// dedup.
    #[test]
    fn audio_entries_differing_only_in_case_do_not_overwrite_each_other() {
        let dir = tempdir().expect("tempdir");
        let package_path = dir.path().join("dupes.ltpkg");

        // Hand-built around a REAL manifest (exported, then read back): the
        // exporter will not produce a case-colliding pair, but a package
        // authored on a case-sensitive machine carries one just fine.
        let manifest_json = {
            let source_dir = tempdir().expect("source");
            let source = song();
            fs::create_dir_all(source_dir.path().join("audio")).expect("audio dir");
            fs::write(source_dir.path().join("audio").join("loop.wav"), b"x").expect("audio");
            let real_package = source_dir.path().join("real.ltpkg");
            export_region_as_package(
                source_dir.path(),
                source_dir.path(),
                &source,
                "r1",
                &real_package,
                true,
            )
            .expect("export");
            let mut archive = ZipArchive::new(File::open(&real_package).expect("open")).expect("zip");
            let mut json = String::new();
            archive
                .by_name("manifest.json")
                .expect("manifest")
                .read_to_string(&mut json)
                .expect("read manifest");
            json
        };

        {
            let file = File::create(&package_path).expect("create pkg");
            let mut writer = ZipWriter::new(file);
            let options = SimpleFileOptions::default();
            writer.start_file("manifest.json", options).expect("start");
            writer
                .write_all(manifest_json.as_bytes())
                .expect("write manifest");
            writer.start_file("audio/Take.wav", options).expect("start");
            writer.write_all(b"upper-copy").expect("write upper");
            writer.start_file("audio/take.wav", options).expect("start");
            writer.write_all(b"lower-copy").expect("write lower");
            writer.finish().expect("finish");
        }

        let target = tempdir().expect("target");
        let extracted =
            extract_song_package(target.path(), &package_path, |_, _| {}).expect("extract");

        // Both entries keep their own bytes. Staging by display name would give
        // both of these the same content on any case-folding filesystem.
        let upper = extracted.bundled_audio.get("Take.wav").expect("Take.wav");
        let lower = extracted.bundled_audio.get("take.wav").expect("take.wav");
        assert_eq!(fs::read(upper).expect("read upper"), b"upper-copy");
        assert_eq!(fs::read(lower).expect("read lower"), b"lower-copy");
    }

    /// Android reads the package straight from a `content://` descriptor. That
    /// route must produce exactly what the path route does.
    #[test]
    fn extracting_from_a_reader_matches_extracting_from_a_path() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let source = song();
        fs::create_dir_all(song_dir.join("audio")).expect("audio dir");
        fs::write(song_dir.join("audio").join("loop.wav"), b"identical-bytes")
            .expect("write audio");

        let package_path = song_dir.join("verse.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, true)
            .expect("export full");

        let from_path_dir = tempdir().expect("target a");
        let from_path = extract_song_package(from_path_dir.path(), &package_path, |_, _| {})
            .expect("extract by path");

        let from_reader_dir = tempdir().expect("target b");
        let reader = File::open(&package_path).expect("open pkg");
        let from_reader =
            extract_song_package_from_reader(from_reader_dir.path(), reader, |_, _| {})
                .expect("extract from reader");

        assert_eq!(from_path.bundled_audio.len(), from_reader.bundled_audio.len());
        let by_path = from_path.bundled_audio.get("loop.wav").expect("path staged");
        let by_reader = from_reader
            .bundled_audio
            .get("loop.wav")
            .expect("reader staged");
        assert_eq!(
            fs::read(by_path).expect("read a"),
            fs::read(by_reader).expect("read b"),
        );
    }

    #[test]
    fn light_export_does_not_bundle_audio() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let source = song();
        fs::create_dir_all(song_dir.join("audio")).expect("audio dir");
        fs::write(song_dir.join("audio").join("loop.wav"), b"fake").expect("audio");

        let package_path = song_dir.join("verse.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export light");

        let target = tempdir().expect("target");
        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            target.path(),
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import light");
        assert!(result.bundled_audio.is_empty());
    }

    #[test]
    fn a_song_chart_travels_in_the_package_with_its_links() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        let chart = libretracks_core::SongChart {
            text: "{section: Verso 1}
[C]Letra".into(),
            links: vec![libretracks_core::ChartLink {
                marker_id: "m1".into(),
                section: 0,
                line_beats: vec![0.0, 8.0],
                repeat: Some(2),
                lead_beats: Some(2.0),
            }],
            source: Some(libretracks_core::ChartSource {
                provider: "planningCenter".into(),
                song_id: "9000005".into(),
                arrangement_id: "9000004".into(),
                plan_item_id: Some("9000018".into()),
                key: Some("D".into()),
                updated_at: Some("2026-11-23T08:40:00Z".into()),
                imported_hash: "fnv1a32:0badc0de:20".into(),
            }),
            // Viaja con el paquete: el seguimiento propio de la canción.
            follow: Some(libretracks_core::ChartFollow {
                focus: libretracks_core::FollowFocus::Section,
            }),
        };
        source.regions[0].chart = Some(chart.clone());
        source.regions[0].cover_image = Some("data:image/jpeg;base64,Y292ZXI=".into());
        let package_path = song_dir.join("verse.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export light");

        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            song_dir,
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import");
        assert_eq!(result.song.regions[0].chart.as_ref(), Some(&chart));
        assert_eq!(result.song.regions[0].cover_image, source.regions[0].cover_image);
    }

    #[test]
    fn import_offsets_clips_and_markers_by_insert_position() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let source = song();
        let package_path = song_dir.join("verse.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export");

        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            song_dir,
            &empty,
            &package_path,
            100.0,
            SongImportTrackMode::default(),
        )
        .expect("import");

        // Original clip started at 4s within the region; inserted at 100s it
        // should now sit at 104s.
        assert!((result.song.clips[0].timeline_start_seconds - 104.0).abs() < 1e-6);
        assert!(result.song.regions[0].start_seconds >= 100.0);
    }

    #[test]
    fn region_span_matches_the_region_the_merge_builds() {
        // The desktop import picks where the song goes from this number before
        // merging; if it disagreed with the merge, a song could be placed
        // where it does not fit and the engine would reject the session.
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        // A clip running past the region's nominal end stretches the span.
        let region_end = source.regions[0].end_seconds;
        source.clips[0].duration_seconds = region_end + 3.0;
        let package_path = song_dir.join("verse.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export");

        let extracted = extract_song_package(song_dir, &package_path, |_, _| {}).expect("extract");
        let span = extracted.region_span_seconds();
        assert!(span > region_end - source.regions[0].start_seconds, "span {span}");

        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let merged = merge_extracted_song_package(&empty, extracted, 50.0, SongImportTrackMode::default())
            .expect("merge")
            .song;
        let region = &merged.regions[0];
        assert!((region.start_seconds - 50.0).abs() < 1e-6);
        assert!(((region.end_seconds - region.start_seconds) - span).abs() < 1e-6);
    }

    #[test]
    fn import_keeps_clips_on_their_own_track_when_names_collide() {
        // Two distinct package tracks that happen to share a name (e.g. a click
        // and an acoustic both humanized to the same label) must NOT collapse
        // into one track on import — each track's clip has to stay put.
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        source.tracks = vec![track("t_click", "Audio"), track("t_acoustic", "Audio")];
        source.clips = vec![
            clip("c_click", "t_click", 4.0, 8.0),
            clip("c_acoustic", "t_acoustic", 4.0, 8.0),
        ];
        source.regions = vec![region("r1", "Verse", 0.0, 30.0)];
        let package_path = song_dir.join("verse.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export");

        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            song_dir,
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import package");

        // Both tracks survive as separate tracks...
        assert_eq!(result.song.tracks.len(), 2);
        assert_eq!(result.song.clips.len(), 2);
        // ...and each clip sits on its own track (not both on the first one).
        let clip_track_ids: HashSet<&str> = result
            .song
            .clips
            .iter()
            .map(|clip| clip.track_id.as_str())
            .collect();
        assert_eq!(clip_track_ids.len(), 2, "clips collapsed onto one track");
        assert!(validate_song(&result.song).is_ok());
    }

    #[test]
    fn import_appends_clips_to_an_existing_track_with_the_same_name() {
        // When a package track name matches a track already in the session, the
        // imported clips append to that existing track (the requested merge
        // behavior) rather than creating a duplicate track.
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let source = song(); // one "Drums" track + clip
        let package_path = song_dir.join("verse.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export");

        // Destination already has a "Drums" track with its own clip.
        let existing = Song {
            tracks: vec![track("existing_drums", "Drums")],
            clips: vec![clip("existing_clip", "existing_drums", 0.0, 4.0)],
            regions: vec![region("r_dest", "Dest", 0.0, 200.0)],
            section_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            song_dir,
            &existing,
            &package_path,
            100.0,
            SongImportTrackMode::default(),
        )
        .expect("import package");

        // No duplicate "Drums" track was created.
        assert_eq!(
            result
                .song
                .tracks
                .iter()
                .filter(|track| track.name == "Drums")
                .count(),
            1
        );
        // Both clips live on the single existing Drums track.
        let drums_id = &result
            .song
            .tracks
            .iter()
            .find(|track| track.name == "Drums")
            .expect("drums track")
            .id;
        assert_eq!(
            result
                .song
                .clips
                .iter()
                .filter(|clip| &clip.track_id == drums_id)
                .count(),
            2
        );
    }

    #[test]
    fn keep_separate_creates_a_new_track_instead_of_merging_by_name() {
        // The opposite of the test above: with the merge setting off, a package
        // track whose name already exists gets its own track so each song keeps
        // its own lanes in the set. The name is kept verbatim (two "Drums").
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let source = song(); // one "Drums" track + clip
        let package_path = song_dir.join("verse.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export");

        let existing = Song {
            tracks: vec![track("existing_drums", "Drums")],
            clips: vec![clip("existing_clip", "existing_drums", 0.0, 4.0)],
            regions: vec![region("r_dest", "Dest", 0.0, 100.0)],
            section_markers: vec![],
            ..song()
        };
        // Insert past the end of the destination region so the imported region
        // appends after it and the song stays valid (regions may not overlap).
        let result = import_song_package(
            song_dir,
            &existing,
            &package_path,
            100.0,
            SongImportTrackMode::KeepSeparate,
        )
        .expect("import package");

        let drums: Vec<_> = result
            .song
            .tracks
            .iter()
            .filter(|track| track.name == "Drums")
            .collect();
        assert_eq!(drums.len(), 2, "imported track merged despite KeepSeparate");
        // Distinct ids, and one clip on each — the pre-existing clip stays put
        // and the imported one lands on the freshly created track.
        assert_ne!(drums[0].id, drums[1].id);
        for drums_track in drums {
            assert_eq!(
                result
                    .song
                    .clips
                    .iter()
                    .filter(|clip| clip.track_id == drums_track.id)
                    .count(),
                1
            );
        }
        // The new track belongs to the imported song; the existing one is
        // still shared.
        let imported_region_id = &result
            .song
            .regions
            .iter()
            .find(|region| region.id != "r_dest")
            .expect("imported region")
            .id;
        let imported_drums = result
            .song
            .tracks
            .iter()
            .find(|track| track.name == "Drums" && track.id != "existing_drums")
            .expect("imported drums");
        assert_eq!(imported_drums.song_region_id.as_ref(), Some(imported_region_id));
        let existing_drums = result
            .song
            .tracks
            .iter()
            .find(|track| track.id == "existing_drums")
            .expect("existing drums");
        assert_eq!(existing_drums.song_region_id, None);
        validate_song(&result.song).expect("imported song must stay valid");
    }

    #[test]
    fn song_folder_puts_the_imported_tracks_inside_a_folder_named_after_the_song() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let source = song(); // one "Drums" track + clip
        let package_path = song_dir.join("verse.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export");

        let existing = Song {
            tracks: vec![track("existing_drums", "Drums")],
            clips: vec![clip("existing_clip", "existing_drums", 0.0, 4.0)],
            regions: vec![region("r_dest", "Dest", 0.0, 100.0)],
            section_markers: vec![],
            ..song()
        };
        let result = import_song_package(
            song_dir,
            &existing,
            &package_path,
            100.0,
            SongImportTrackMode::SongFolder,
        )
        .expect("import package");

        let imported_region = result
            .song
            .regions
            .iter()
            .find(|region| region.id != "r_dest")
            .expect("imported region");
        let folder = result
            .song
            .tracks
            .iter()
            .find(|track| track.kind == libretracks_core::TrackKind::Folder)
            .expect("song folder");
        assert_eq!(folder.name, imported_region.name);
        assert_eq!(folder.parent_track_id, None);
        assert_eq!(folder.song_region_id.as_ref(), Some(&imported_region.id));

        // The package's Drums did not merge into the existing one: it sits in
        // the folder, sums through it and belongs to the song.
        let imported_drums = result
            .song
            .tracks
            .iter()
            .find(|track| track.name == "Drums" && track.id != "existing_drums")
            .expect("imported drums");
        assert_eq!(imported_drums.parent_track_id.as_ref(), Some(&folder.id));
        assert_eq!(imported_drums.audio_to, "inherit");
        assert_eq!(imported_drums.song_region_id.as_ref(), Some(&imported_region.id));
        // The folder comes before its child, as the arrangement lists them.
        let position = |id: &str| result.song.tracks.iter().position(|t| t.id == id);
        assert!(position(&folder.id) < position(&imported_drums.id));
        validate_song(&result.song).expect("imported song must stay valid");
    }

    #[test]
    fn import_rejects_out_of_range_transpose() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        source.regions[0].transpose_semitones = 99; // beyond MAX
        let package_path = song_dir.join("bad.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export");

        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        assert!(import_song_package(
            song_dir,
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::default()
        )
        .is_err());
    }

    /// Field report: a warped song at -1 st came back at -1 st but unwarped,
    /// so its audio, grid and video no longer matched the original.
    #[test]
    fn warp_master_and_count_style_travel_with_the_song() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        source.regions[0].transpose_semitones = -1;
        source.regions[0].warp_enabled = true;
        source.regions[0].warp_source_bpm = Some(70.0);
        source.regions[0].master = libretracks_core::SongMaster {
            gain: 0.5,
            fade_in_seconds: 1.0,
            fade_out_seconds: 2.0,
            // Plan track-eq-2, paso 09: el EQ de máster viaja con la canción.
            eq: Some({
                let mut eq = libretracks_core::TrackEq::default();
                eq.bands[2].gain_db = 3.5;
                eq
            }),
        };
        source.regions[0].voice_guide_count_style = Some(libretracks_core::VoiceGuideCountStyle::default());
        let package_path = song_dir.join("warped.ltpkg");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export");

        let result = import_song_package(
            song_dir,
            &empty_destination(),
            &package_path,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("import");
        let region = &result.song.regions[0];
        assert_eq!(region.transpose_semitones, -1);
        assert!(region.warp_enabled);
        assert_eq!(region.warp_source_bpm, Some(70.0));
        assert_eq!(region.master, source.regions[0].master);
        assert_eq!(region.voice_guide_count_style, source.regions[0].voice_guide_count_style);
    }

    #[test]
    fn export_errors_for_an_unknown_region() {
        let dir = tempdir().expect("tempdir");
        let result = export_region_as_package(
            dir.path(),
            dir.path(),
            &song(),
            "nonexistent",
            &dir.path().join("x.ltsong"),
            false,
        );
        assert!(result.is_err());
    }

    // -----------------------------------------------------------------------
    // Videos (video plan, paso 12).
    // -----------------------------------------------------------------------

    fn video_track(id: &str, name: &str) -> Track {
        Track {
            kind: TrackKind::Video,
            ..track(id, name)
        }
    }

    fn video_clip(id: &str, track_id: &str, file_path: &str, start: f64) -> VideoClip {
        VideoClip {
            id: id.into(),
            track_id: track_id.into(),
            file_path: file_path.into(),
            timeline_start_seconds: start,
            source_start_seconds: 1.0,
            duration_seconds: 4.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fit: None,
            color: None,
        }
    }

    /// Song 2 (30–60 s) holds two video tracks that share a name, each with a
    /// clip, plus a clip in song 1 that must not travel.
    fn video_source(videos_dir: &Path) -> Song {
        let letras = videos_dir.join("letras.mp4");
        let fondo = videos_dir.join("fondo.mp4");
        fs::write(&letras, vec![1_u8; 1000]).expect("letras");
        fs::write(&fondo, vec![2_u8; 500]).expect("fondo");
        let letras = letras.to_string_lossy().replace('\\', "/");
        let fondo = fondo.to_string_lossy().replace('\\', "/");
        let mut source = song();
        source.regions = vec![region("r1", "Verse", 0.0, 30.0), region("r2", "Coro", 30.0, 60.0)];
        source.tracks.push(video_track("va", "Video"));
        source.tracks.push(video_track("vb", "Video"));
        source.video_clips = vec![
            video_clip("v_other_song", "va", &letras, 3.0),
            video_clip("v1", "va", &letras, 32.0),
            video_clip("v2", "vb", &fondo, 35.5),
        ];
        source
    }

    fn empty_destination() -> Song {
        let mut destination = song();
        destination.tracks.clear();
        destination.clips.clear();
        destination.regions.clear();
        destination.section_markers.clear();
        destination
    }

    #[test]
    fn video_clips_land_offset_in_the_new_song_on_their_own_tracks() {
        let dir = tempdir().expect("tempdir");
        let source = video_source(dir.path());
        let package_path = dir.path().join("coro.ltpkg");
        export_region_as_package_with_options(
            dir.path(),
            dir.path(),
            &source,
            "r2",
            &package_path,
            crate::SessionPackageAudio::Referenced,
            false,
        )
        .expect("export");

        let result = import_song_package(
            dir.path(),
            &empty_destination(),
            &package_path,
            100.0,
            SongImportTrackMode::default(),
        )
        .expect("import");

        let clips = &result.song.video_clips;
        assert_eq!(clips.len(), 2, "only song 2's clips travel");
        let starts: Vec<f64> = clips.iter().map(|clip| clip.timeline_start_seconds).collect();
        assert_eq!(starts, vec![102.0, 105.5]);
        assert!(clips.iter().all(|clip| clip.source_start_seconds == 1.0));
        // Two package tracks named alike stay two tracks: paired by id.
        assert_ne!(clips[0].track_id, clips[1].track_id);
        for clip in clips {
            let track = result.song.tracks.iter().find(|track| track.id == clip.track_id).expect("track");
            assert_eq!(track.kind, TrackKind::Video);
        }
        assert!(validate_song(&result.song).is_ok());
        // Not included: nothing staged, the meta keeps the original paths.
        assert!(result.video_library_meta.iter().all(|entry| entry.bundled_entry.is_none()));
    }

    /// Field report: a video laid down a little before its song started was
    /// left out of the song's package (and the dialog offered no videos).
    #[test]
    fn a_video_starting_before_its_song_travels_trimmed_at_the_song_start() {
        let mut source = song();
        source.regions = vec![region("r1", "Verse", 0.0, 30.0), region("r2", "Coro", 30.0, 60.0)];
        source.tracks.push(video_track("va", "Video"));
        let mut early = video_clip("v_early", "va", "video/letras.mp4", 28.5);
        early.duration_seconds = 20.0;
        early.fade_in_seconds = Some(2.0);
        early.fade_out_seconds = Some(1.0);
        // Wholly inside song 1, close to its end.
        let mut tail = video_clip("v_tail", "va", "video/fondo.mp4", 29.0);
        tail.duration_seconds = 0.5;
        source.video_clips = vec![early, tail];

        let r1 = &source.regions[0];
        let r2 = &source.regions[1];
        let in_r2 = video_clips_in_region(&source, r2);
        assert_eq!(in_r2.len(), 1, "the clip mostly inside song 2 goes with it");
        let clip = &in_r2[0];
        assert_eq!(clip.id, "v_early");
        assert_eq!(clip.timeline_start_seconds, 0.0);
        assert!((clip.source_start_seconds - 2.5).abs() < 1e-9);
        assert!((clip.duration_seconds - 18.5).abs() < 1e-9);
        assert!((clip.fade_in_seconds.expect("fade in left") - 0.5).abs() < 1e-9);
        assert_eq!(clip.fade_out_seconds, Some(1.0));

        let in_r1 = video_clips_in_region(&source, r1);
        assert_eq!(
            in_r1.iter().map(|clip| clip.id.as_str()).collect::<Vec<_>>(),
            vec!["v_tail"],
            "a clip wholly inside song 1 stays there and is not cloned into song 2"
        );
    }

    #[test]
    fn a_trim_that_eats_the_fade_in_drops_it_and_keeps_fades_valid() {
        let mut source = song();
        source.regions = vec![region("r1", "Coro", 10.0, 40.0)];
        source.tracks.push(video_track("va", "Video"));
        let mut clip = video_clip("v", "va", "video/letras.mp4", 7.0);
        clip.duration_seconds = 5.0;
        clip.fade_in_seconds = Some(1.0);
        clip.fade_out_seconds = Some(4.0);
        source.video_clips = vec![clip];

        let exported = video_clips_in_region(&source, &source.regions[0]);
        assert_eq!(exported.len(), 1);
        let clip = &exported[0];
        assert_eq!(clip.fade_in_seconds, None);
        assert!((clip.duration_seconds - 2.0).abs() < 1e-9);
        assert_eq!(clip.fade_out_seconds, Some(2.0));
    }

    #[test]
    fn included_videos_are_staged_for_the_importer() {
        let dir = tempdir().expect("tempdir");
        let source = video_source(dir.path());
        let package_path = dir.path().join("coro.ltpkg");
        export_region_as_package_with_options(
            dir.path(),
            dir.path(),
            &source,
            "r2",
            &package_path,
            crate::SessionPackageAudio::Referenced,
            true,
        )
        .expect("export");

        let target = tempdir().expect("target");
        let extracted = extract_song_package(target.path(), &package_path, |_, _| {}).expect("extract");
        let result = merge_extracted_song_package(
            &empty_destination(),
            extracted,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("merge");
        let entries: Vec<&str> = result
            .video_library_meta
            .iter()
            .filter_map(|entry| entry.bundled_entry.as_deref())
            .collect();
        assert_eq!(entries, vec!["video/letras.mp4", "video/fondo.mp4"]);
        let staged = result.bundled_audio.video("video/letras.mp4").expect("staged");
        assert_eq!(fs::read(staged).expect("read"), vec![1_u8; 1000]);

        // Mobile: nothing staged, clips still there.
        let target = tempdir().expect("target");
        let extracted = extract_song_package_from_reader_with_options(
            target.path(),
            File::open(&package_path).expect("open"),
            crate::ExtractOptions { skip_video: true },
            |_, _| {},
        )
        .expect("extract mobile");
        assert!(extracted.bundled_audio.video("video/letras.mp4").is_none());
        let result = merge_extracted_song_package(
            &empty_destination(),
            extracted,
            0.0,
            SongImportTrackMode::default(),
        )
        .expect("merge mobile");
        assert_eq!(result.song.video_clips.len(), 2);
    }

    /// Importar una canción remapea pistas e ids también en los bloques
    /// editados de sus arreglos, no solo en el original.
    #[test]
    fn importing_remaps_tracks_and_clip_ids_inside_edited_blocks() {
        use libretracks_core::{
            Arrangement, ArrangementBlock, BlockContent, OriginalSection, OriginalSnapshot,
            SongStructure,
        };
        let structure = SongStructure {
            original: OriginalSnapshot {
                origin_seconds: 0.0,
                duration_seconds: 8.0,
                base_bpm: 120.0,
                base_time_signature: "4/4".into(),
                clips: vec![clip("c1", "t1", 0.0, 8.0)],
                ..Default::default()
            },
            sections: vec![OriginalSection {
                marker_id: "coro".into(),
                start_seconds: 0.0,
                end_seconds: 8.0,
            }],
            arrangements: vec![Arrangement {
                id: "a".into(),
                name: "a".into(),
                blocks: vec![ArrangementBlock {
                    id: "b".into(),
                    section_marker_id: "coro".into(),
                    content: Some(BlockContent {
                        duration_seconds: 8.0,
                        clips: vec![clip("c1~2", "t1", 0.0, 4.0)],
                        ..Default::default()
                    }),
                }],
            }],
            applied_arrangement_id: None,
        };
        let tracks = HashMap::from([("t1".to_string(), "nueva".to_string())]);
        let clips = HashMap::from([("c1~2".to_string(), "c1~2-importado".to_string())]);

        let remapped = remap_structure_ids(structure, &tracks, &clips).expect("remap");

        let content = remapped.arrangements[0].blocks[0].content.as_ref().unwrap();
        assert_eq!(content.clips[0].track_id, "nueva");
        assert_eq!(content.clips[0].id, "c1~2-importado");
        assert_eq!(remapped.original.clips[0].track_id, "nueva");
    }

    /// Plan cue-library, D7: lo colocado desde la biblioteca recuerda de dónde
    /// salió también tras exportar e importar una canción, o reaplicar un pack
    /// duplicaría lo que ya estaba.
    #[test]
    fn midi_clips_and_cues_keep_their_cue_origin_through_a_package() {
        use libretracks_core::cue_library::CueOrigin;
        use libretracks_core::{AutomationAction, AutomationCue, OriginalSnapshot, SongStructure};
        let origin = CueOrigin { item_id: "item-1".into(), pack_id: Some("pack-1".into()), rule_id: None };

        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let mut source = song();
        source.regions = vec![region("r1", "Chorus", 10.0, 20.0)];
        source.tracks = vec![midi_track("midi", "Lyrics", 7, Some("FreeShow"))];
        source.clips.clear();
        source.midi_clips = vec![MidiClip {
            origin: Some(origin.clone()),
            lead: None,
            id: "placed".into(),
            track_id: "midi".into(),
            timeline_start_seconds: 12.0,
            name: "Siguiente".into(),
            events: vec![program_event("e", 0.0, 1)],
            color: None,
        }];
        let package_path = song_dir.join("chorus.ltsong");
        export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, false)
            .expect("export");
        let mut destination = song();
        destination.tracks.clear();
        destination.clips.clear();
        destination.midi_clips.clear();
        destination.regions.clear();
        destination.section_markers.clear();
        let result = import_song_package(
            song_dir,
            &destination,
            &package_path,
            100.0,
            SongImportTrackMode::default(),
        )
        .expect("import");
        assert_eq!(result.song.midi_clips.len(), 1);
        assert_eq!(result.song.midi_clips[0].origin.as_ref(), Some(&origin));

        // Las cues de la estructura también: remapear pistas no pierde el origen.
        let cue = AutomationCue {
            origin: Some(origin.clone()),
            lead: None,
            id: "k".into(),
            name: "Mute".into(),
            at_seconds: 1.0,
            enabled: true,
            max_runs: None,
            actions: vec![AutomationAction::SetTrackMute { track_id: "t1".into(), muted: true }],
        };
        let structure = SongStructure {
            original: OriginalSnapshot {
                origin_seconds: 0.0,
                duration_seconds: 8.0,
                base_bpm: 120.0,
                base_time_signature: "4/4".into(),
                automation_cues: vec![cue],
                ..Default::default()
            },
            sections: vec![],
            arrangements: vec![],
            applied_arrangement_id: None,
        };
        let tracks = HashMap::from([("t1".to_string(), "nueva".to_string())]);
        let remapped = remap_structure_ids(structure, &tracks, &HashMap::new()).expect("remap");
        let cue = &remapped.original.automation_cues[0];
        assert_eq!(cue.origin.as_ref(), Some(&origin));
        assert!(matches!(&cue.actions[0], AutomationAction::SetTrackMute { track_id, .. } if track_id == "nueva"));
    }

    /// Plan track-eq-2, paso 04: las cues de EQ apuntan a la pista importada.
    #[test]
    fn importing_remaps_the_track_of_eq_cues() {
        use libretracks_core::{AutomationAction, AutomationCue, OriginalSnapshot, SongStructure};
        let cue = AutomationCue {
            origin: None,
            lead: None,
            id: "k".into(),
            name: "EQ".into(),
            at_seconds: 1.0,
            enabled: true,
            max_runs: None,
            actions: vec![
                AutomationAction::SetTrackEq { track_id: "t1".into(), eq: None, ramp_seconds: Some(2.0) },
                AutomationAction::SetTrackEqEnabled { track_id: "t1".into(), enabled: false },
                AutomationAction::SetTrackEq { track_id: "otra".into(), eq: None, ramp_seconds: None },
            ],
        };
        let structure = SongStructure {
            original: OriginalSnapshot {
                origin_seconds: 0.0,
                duration_seconds: 8.0,
                base_bpm: 120.0,
                base_time_signature: "4/4".into(),
                automation_cues: vec![cue],
                ..Default::default()
            },
            sections: vec![],
            arrangements: vec![],
            applied_arrangement_id: None,
        };
        let tracks = HashMap::from([("t1".to_string(), "nueva".to_string())]);
        let mut remapped = remap_structure_ids(structure, &tracks, &HashMap::new()).expect("remap");
        let ids: Vec<String> = remapped.original.automation_cues[0]
            .actions
            .iter_mut()
            .filter_map(|action| action.track_id_mut().cloned())
            .collect();
        assert_eq!(ids, vec!["nueva", "nueva", "otra"]);
    }

    /// La mezcla con que se exportó una canción (carpetas, mute, salida,
    /// canales, volumen y paneo) vuelve al importarla en pistas nuevas. Solo el
    /// solo se queda atrás: silenciaría el resto de la sesión de destino.
    fn mixed_source() -> Song {
        let mut source = song();
        let mut folder = track("f_drums", "Batería");
        folder.kind = TrackKind::Folder;
        folder.volume = 0.5;
        folder.muted = true;
        folder.audio_to = "out 3-4".into();
        let mut kick = track("t_kick", "Bombo");
        kick.parent_track_id = Some("f_drums".into());
        kick.audio_to = "inherit".into();
        kick.volume = 0.7;
        kick.pan = -0.3;
        kick.muted = true;
        kick.solo = true;
        kick.channel_mode = libretracks_core::ChannelMode::Left;
        let mut click = track("t_click", "Click");
        click.audio_to = "out 5".into();
        // Una pista sin clips fuera de las carpetas usadas no viaja.
        let unused = track("t_unused", "Sin uso");
        source.tracks = vec![folder, kick, click, unused];
        source.clips = vec![
            clip("c_kick", "t_kick", 4.0, 8.0),
            clip("c_click", "t_click", 4.0, 8.0),
        ];
        source
    }

    fn import_mixed(song_dir: &Path, mode: SongImportTrackMode) -> Song {
        let package_path = song_dir.join("mix.ltpkg");
        export_region_as_package(song_dir, song_dir, &mixed_source(), "r1", &package_path, false)
            .expect("export");
        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        import_song_package(song_dir, &empty, &package_path, 0.0, mode)
            .expect("import package")
            .song
    }

    fn named<'a>(song: &'a Song, name: &str) -> &'a Track {
        song.tracks
            .iter()
            .find(|track| track.name == name)
            .unwrap_or_else(|| panic!("falta la pista {name}"))
    }

    /// Plan track-eq 05-C3: el EQ viaja en el .ltpkg, ligero y completo, y
    /// llega recortado como cualquier entrada.
    #[test]
    fn the_track_eq_survives_light_and_full_packages_clamped() {
        let mut eq = libretracks_core::TrackEq::default();
        eq.bands[2].gain_db = 5.0;
        eq.bands[0].enabled = true;
        eq.bands[0].slope = 24;
        let mut wild = eq.clone();
        wild.bands[3].gain_db = 60.0;

        for (full, source_eq, expected) in [
            (false, eq.clone(), eq.clone()),
            (true, eq.clone(), eq.clone()),
            (false, wild.clone(), wild.sanitized()),
        ] {
            let dir = tempdir().expect("tempdir");
            let song_dir = dir.path();
            fs::create_dir_all(song_dir.join("audio")).expect("audio dir");
            fs::write(song_dir.join("audio").join("loop.wav"), b"RIFF....fake").expect("audio");
            let mut source = song();
            source.tracks[0].eq = Some(source_eq);
            let package_path = song_dir.join("eq.ltpkg");
            export_region_as_package(song_dir, song_dir, &source, "r1", &package_path, full)
                .expect("export");
            let empty = Song {
                tracks: vec![],
                clips: vec![],
                regions: vec![],
                section_markers: vec![],
                ..song()
            };
            let target = tempdir().expect("target");
            let imported = import_song_package(
                target.path(),
                &empty,
                &package_path,
                0.0,
                SongImportTrackMode::KeepSeparate,
            )
            .expect("import")
            .song;
            let drums = named(&imported, "Drums");
            assert_eq!(drums.eq.as_ref(), Some(&expected), "full={full}");
        }
    }

    #[test]
    fn the_exported_mix_and_folders_come_back_on_import() {
        let dir = tempdir().expect("tempdir");
        let imported = import_mixed(dir.path(), SongImportTrackMode::KeepSeparate);

        assert_eq!(imported.tracks.len(), 3, "carpeta + 2 pistas, sin la que no se usa");
        let folder = named(&imported, "Batería");
        assert_eq!(folder.kind, TrackKind::Folder);
        assert_eq!(folder.parent_track_id, None);
        assert_eq!(folder.volume, 0.5);
        assert!(folder.muted);
        assert_eq!(folder.audio_to, "out 3-4");

        let kick = named(&imported, "Bombo");
        assert_eq!(kick.parent_track_id.as_deref(), Some(folder.id.as_str()));
        assert_eq!(kick.audio_to, "inherit");
        assert_eq!(kick.volume, 0.7);
        assert_eq!(kick.pan, -0.3);
        assert!(kick.muted);
        assert!(!kick.solo, "el solo no viaja");
        assert_eq!(kick.channel_mode, libretracks_core::ChannelMode::Left);

        let click = named(&imported, "Click");
        assert_eq!(click.parent_track_id, None);
        assert_eq!(click.audio_to, "out 5");
        assert!(validate_song(&imported).is_ok());
    }

    #[test]
    fn the_exported_folders_nest_inside_the_song_folder() {
        let dir = tempdir().expect("tempdir");
        let imported = import_mixed(dir.path(), SongImportTrackMode::SongFolder);

        let song_folder = imported
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Folder && track.name != "Batería")
            .expect("carpeta de la canción");
        let folder = named(&imported, "Batería");
        assert_eq!(folder.parent_track_id.as_deref(), Some(song_folder.id.as_str()));
        // Su salida explícita se respeta dentro de la carpeta de la canción.
        assert_eq!(folder.audio_to, "out 3-4");
        let kick = named(&imported, "Bombo");
        assert_eq!(kick.parent_track_id.as_deref(), Some(folder.id.as_str()));
        let click = named(&imported, "Click");
        assert_eq!(click.parent_track_id.as_deref(), Some(song_folder.id.as_str()));
        assert!(validate_song(&imported).is_ok());
    }

    #[test]
    fn a_master_route_sums_through_the_song_folder() {
        let dir = tempdir().expect("tempdir");
        let package_path = dir.path().join("verse.ltpkg");
        export_region_as_package(dir.path(), dir.path(), &song(), "r1", &package_path, false)
            .expect("export");
        let empty = Song {
            tracks: vec![],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let imported = import_song_package(
            dir.path(),
            &empty,
            &package_path,
            0.0,
            SongImportTrackMode::SongFolder,
        )
        .expect("import")
        .song;
        assert_eq!(named(&imported, "Drums").audio_to, "inherit");
    }

    #[test]
    fn a_merged_track_keeps_the_destination_mix() {
        let dir = tempdir().expect("tempdir");
        let package_path = dir.path().join("mix.ltpkg");
        export_region_as_package(dir.path(), dir.path(), &mixed_source(), "r1", &package_path, false)
            .expect("export");
        let mut existing_kick = track("dest_kick", "Bombo");
        existing_kick.volume = 0.9;
        let existing = Song {
            tracks: vec![existing_kick],
            clips: vec![],
            regions: vec![],
            section_markers: vec![],
            ..song()
        };
        let imported = import_song_package(
            dir.path(),
            &existing,
            &package_path,
            0.0,
            SongImportTrackMode::MergeIntoExisting,
        )
        .expect("import")
        .song;
        let kick = named(&imported, "Bombo");
        assert_eq!(kick.id, "dest_kick");
        assert_eq!(kick.volume, 0.9);
        assert!(!kick.muted);
    }
}
