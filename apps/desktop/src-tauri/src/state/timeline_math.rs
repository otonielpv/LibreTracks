//! Pure timeline math over `Song`: bar/downbeat geometry, warp/varispeed time
//! mapping, region reflow and clip↔region reconciliation. No `self`, no I/O —
//! just functions that read or rewrite a `Song`'s timeline. Shared by the
//! region/tempo methods in `mod.rs` and the import paths.

use libretracks_core::tempo_ramp::{bpm_at, tempo_span_at, TempoSpan};
use libretracks_core::{
    audible_clip_duration_seconds, effective_bpm_at, source_seconds_at_view,
    warp_timeline_seconds_at, Clip, Song, SongRegion, TempoMarker, MIN_CLIP_DURATION_SECONDS,
};

use crate::infra::error::DesktopError;

use super::timestamp_suffix;

/// Duration of one bar at `position_seconds` (in source-time), derived from
/// the song's effective BPM at that point and the song's base time signature
/// numerator. Used by create_empty_song to space new songs by one bar of
/// silence regardless of tempo.
pub(super) fn bar_seconds_at(song: &Song, position_seconds: f64) -> f64 {
    let bpm = bpm_at(song, position_seconds).max(1.0);
    let beats_per_bar = song
        .time_signature
        .split_once('/')
        .and_then(|(num, _)| num.trim().parse::<u32>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(4) as f64;
    (beats_per_bar * 60.0) / bpm
}

/// Returns the first downbeat (bar boundary) at or after `position_seconds`,
/// walking the song's tempo markers so the answer respects every tempo
/// change between the anchor and the next bar. Falls back to the song's
/// global BPM when there are no tempo markers. Used by create_empty_song
/// to land new songs on a real grid bar instead of "lastEnd + one bar at
/// the global BPM", which drifts off-grid whenever the previous song
/// ended under a different tempo marker or didn't end exactly on a bar.
pub(super) fn next_downbeat_after_in_song(song: &Song, position_seconds: f64) -> f64 {
    if position_seconds <= 0.0 {
        return 0.0;
    }
    let beats_per_bar = song
        .time_signature
        .split_once('/')
        .and_then(|(num, _)| num.trim().parse::<u32>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(4) as f64;

    // The stretch of the tempo map holding `position_seconds` (a step, or a
    // ramp to the next marker): bars count from its start.
    let span = tempo_span_at(song, position_seconds);
    let quarters_per_bar = beats_per_bar;
    let local_bars = span.quarters_between(span.start, position_seconds) / quarters_per_bar;
    if !local_bars.is_finite() {
        return position_seconds;
    }
    // Ceil with a tiny epsilon so positions already on a downbeat don't
    // jump to the next one due to floating drift.
    let target_local_bars = (local_bars - 1e-9).ceil().max(0.0);
    span.seconds_after(span.start, target_local_bars * quarters_per_bar)
}

const REGION_DOWNBEAT_ALIGNMENT_EPSILON_SECONDS: f64 = 0.15;

#[derive(Clone, Copy)]
pub(super) struct ViewTempoBoundary<'a> {
    start_seconds: f64,
    time_signature: Option<&'a str>,
}

/// Resolve overlaps that `moved_region_id` itself introduced, by
/// pushing only the regions it actually lands on top of and snapping
/// each pushed region's start to a downbeat.
///
/// A song's position on the timeline is user layout, so a region is
/// moved here for exactly one reason: the region the user dragged now
/// overlaps it. Regions the drag merely flew *over* — it was dropped
/// past them, into free space — keep their exact position. That makes
/// "drop song 3 beyond song 4" leave song 4 untouched.
///
/// The scan is anchored to the moved region's POSITION rather than to
/// its index in `song.regions`: a long drag re-sorts the list, so the
/// moved region can end up last with untouched regions sitting before
/// it. Walking by index would treat those as followers to reflow and
/// drag them along behind the moved song.
pub(super) fn snap_regions_after_to_downbeats(song: &mut Song, moved_region_id: &str) {
    // Matches the EDGE_EPS in move_song_region: back-to-back regions
    // (end == start) are touching, not overlapping, and must not be
    // treated as a collision.
    const EDGE_EPS: f64 = 1e-4;

    let Some((mut pusher_end, mut pusher_start)) = song
        .regions
        .iter()
        .find(|region| region.id == moved_region_id)
        .map(|region| (region.end_seconds, region.start_seconds))
    else {
        return;
    };

    // Cascade in timeline order: the moved region may push a region
    // that, once displaced, overlaps the next one along. Each step
    // only fires on a genuine overlap, so the cascade stops as soon
    // as a region clears its pusher.
    let mut pusher_id = moved_region_id.to_string();
    loop {
        // The next victim is the earliest-starting region that both
        // begins after the pusher and still overlaps it.
        let victim = song
            .regions
            .iter()
            .filter(|region| region.id != pusher_id)
            .filter(|region| region.start_seconds > pusher_start)
            .filter(|region| region.start_seconds < pusher_end - EDGE_EPS)
            .min_by(|left, right| {
                left.start_seconds
                    .partial_cmp(&right.start_seconds)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|region| (region.id.clone(), region.start_seconds));

        let Some((victim_id, victim_start)) = victim else {
            break;
        };

        let pusher_view_end = warp_timeline_seconds_at(song, pusher_end);
        let desired_view_start = next_downbeat_after_in_view_timeline(song, pusher_view_end);
        // While the regions still overlap, view↔source is not a clean
        // round-trip (the overlapped span is counted once in view time
        // but twice in source time), so source_seconds_at_view can map
        // the correct downbeat back to a point still INSIDE the
        // pusher. Clamp to the pusher's end so the push always clears
        // the collision it exists to resolve.
        let desired_source_start =
            source_seconds_at_view(song, desired_view_start).max(pusher_end);
        let delta = desired_source_start - victim_start;
        if delta <= 0.00001 {
            break;
        }
        // shift_song_suffix translates the victim AND everything after
        // it by the same delta, so the spacing the user arranged
        // between the trailing songs survives the push.
        shift_song_suffix(song, victim_start, delta);

        let Some(victim_region) = song.regions.iter().find(|region| region.id == victim_id) else {
            break;
        };
        pusher_end = victim_region.end_seconds;
        pusher_start = victim_region.start_seconds;
        pusher_id = victim_id;
    }
}

/// Pone una canción (región) a `target_bpm` en su arranque multiplicando por
/// el mismo factor TODAS las marcas de tempo que caen dentro de ella, para que
/// una canción con varias marcas (o rampas del análisis) acelere entera y no
/// solo su primer tramo. El warp usa una sola relación por región (tempo al
/// inicio / BPM original), así que las marcas interiores tienen que moverse con
/// ella o el clic se separa del audio a partir de la segunda marca.
///
/// Lo que va después de la región no cambia: si la canción siguiente heredaba
/// el tempo (no tiene marca propia en su arranque) se le fija una con el tempo
/// que tenía, y si la región heredaba el suyo se le crea una marca de arranque.
pub(super) fn scale_region_tempo(
    song: &mut Song,
    region_id: &str,
    target_bpm: f64,
) -> Result<(), DesktopError> {
    const EPS: f64 = 0.0001;
    let (start, end) = song
        .regions
        .iter()
        .find(|region| region.id == region_id)
        .map(|region| (region.start_seconds, region.end_seconds))
        .ok_or_else(|| DesktopError::RegionNotFound(region_id.to_string()))?;
    let current_bpm = effective_bpm_at(song, start);
    if !(current_bpm.is_finite() && current_bpm > 0.0) {
        return Ok(());
    }
    let factor = target_bpm / current_bpm;
    if (factor - 1.0).abs() < 1e-9 {
        return Ok(());
    }

    let inside = |seconds: f64| seconds >= start - EPS && seconds < end - EPS;
    let starts_at_zero = start <= EPS;
    let out_of_range = |bpm: f64| !(20.0..=300.0).contains(&bpm);
    if song
        .tempo_markers
        .iter()
        .any(|marker| inside(marker.start_seconds) && out_of_range(marker.bpm * factor))
        || (starts_at_zero && out_of_range(song.bpm * factor))
    {
        return Err(DesktopError::AudioCommand(
            "song bpm must be between 20.0 and 300.0".into(),
        ));
    }

    // Antes de tocar nada: la canción siguiente conserva el tempo que tenía.
    let next_start = song
        .regions
        .iter()
        .map(|region| region.start_seconds)
        .filter(|seconds| *seconds >= end - EPS)
        .fold(f64::INFINITY, f64::min);
    if next_start.is_finite()
        && !song
            .tempo_markers
            .iter()
            .any(|marker| (marker.start_seconds - next_start).abs() < EPS)
    {
        song.tempo_markers.push(TempoMarker {
            id: format!("tempo_marker_{}_next", timestamp_suffix()),
            start_seconds: next_start,
            bpm: effective_bpm_at(song, next_start),
            ramp: false,
            source_bpm: None,
        });
    }

    for marker in song.tempo_markers.iter_mut() {
        if inside(marker.start_seconds) {
            marker.bpm *= factor;
        }
    }
    if starts_at_zero {
        song.bpm *= factor;
    } else if !song
        .tempo_markers
        .iter()
        .any(|marker| (marker.start_seconds - start).abs() < EPS)
    {
        song.tempo_markers.push(TempoMarker {
            id: format!("tempo_marker_{}", timestamp_suffix()),
            start_seconds: start,
            bpm: target_bpm,
            ramp: false,
            source_bpm: None,
        });
    }
    song.tempo_markers.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(())
}

pub(super) fn realign_regions_after_warp_tempo_change(previous_song: &Song, song: &mut Song) {
    // The original guard here was "only act when some region has warp
    // active", but the same realignment is needed for plain tempo
    // changes too: if the user moves the global BPM (or a tempo
    // marker that the next region doesn't supersede), region N+1's
    // source_start no longer falls on the bar it used to fall on.
    // Without this, the case "song 1 has no tempo marker (uses
    // global BPM), song 2 has its own tempo marker pinned at its
    // start; bumping the global BPM" leaves song 2 visually
    // mid-bar even though both endpoints were downbeat-aligned
    // before. The function name is kept for now to avoid touching
    // every caller; it's effectively realign_regions_after_tempo_change.
    let mut previous_regions = previous_song.regions.iter().collect::<Vec<_>>();
    previous_regions.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    for pair in previous_regions.windows(2) {
        let previous_region = pair[0];
        let following_region = pair[1];
        if !region_boundary_was_downbeat_aligned(previous_song, previous_region, following_region) {
            continue;
        }

        let Some(current_previous_end) = song
            .regions
            .iter()
            .find(|region| region.id == previous_region.id)
            .map(|region| region.end_seconds)
        else {
            continue;
        };
        let Some(current_following_start) = song
            .regions
            .iter()
            .find(|region| region.id == following_region.id)
            .map(|region| region.start_seconds)
        else {
            continue;
        };

        let previous_view_end = warp_timeline_seconds_at(song, current_previous_end);
        let desired_view_start = next_downbeat_after_in_view_timeline(song, previous_view_end);
        // Vista -> fuente ida y vuelta pierde unos 1e-11 s: sin el tope, una
        // canción pegada a la anterior acaba empezando antes de que esta
        // termine y la validación rechaza la edición entera (RegionsOutOfOrder).
        let desired_source_start =
            source_seconds_at_view(song, desired_view_start).max(current_previous_end);
        let delta = desired_source_start - current_following_start;
        if delta.abs() <= 0.0001 {
            continue;
        }

        shift_song_suffix(song, current_following_start, delta);
    }

    refresh_song_duration(song);
}

pub(super) fn region_boundary_was_downbeat_aligned(
    song: &Song,
    previous_region: &SongRegion,
    following_region: &SongRegion,
) -> bool {
    let previous_view_end = warp_timeline_seconds_at(song, previous_region.end_seconds);
    let following_view_start = warp_timeline_seconds_at(song, following_region.start_seconds);
    let expected_view_start = next_downbeat_after_in_view_timeline(song, previous_view_end);
    (following_view_start - expected_view_start).abs() <= REGION_DOWNBEAT_ALIGNMENT_EPSILON_SECONDS
}

pub(super) fn shift_song_suffix(song: &mut Song, anchor_seconds: f64, delta_seconds: f64) {
    if !delta_seconds.is_finite() || delta_seconds.abs() <= 0.0001 {
        return;
    }
    let at_or_after_anchor = |seconds: f64| seconds >= anchor_seconds - 0.0001;

    for region in &mut song.regions {
        if at_or_after_anchor(region.start_seconds) {
            region.start_seconds = (region.start_seconds + delta_seconds).max(0.0);
            region.end_seconds = (region.end_seconds + delta_seconds).max(region.start_seconds);
        }
    }
    for clip in &mut song.clips {
        if at_or_after_anchor(clip.timeline_start_seconds) {
            clip.timeline_start_seconds = (clip.timeline_start_seconds + delta_seconds).max(0.0);
        }
    }
    for clip in &mut song.video_clips {
        if at_or_after_anchor(clip.timeline_start_seconds) {
            clip.timeline_start_seconds = (clip.timeline_start_seconds + delta_seconds).max(0.0);
        }
    }
    for clip in &mut song.midi_clips {
        if at_or_after_anchor(clip.timeline_start_seconds) {
            clip.timeline_start_seconds = (clip.timeline_start_seconds + delta_seconds).max(0.0);
        }
    }
    for marker in &mut song.tempo_markers {
        if at_or_after_anchor(marker.start_seconds) {
            marker.start_seconds = (marker.start_seconds + delta_seconds).max(0.0);
        }
    }
    for marker in &mut song.time_signature_markers {
        if at_or_after_anchor(marker.start_seconds) {
            marker.start_seconds = (marker.start_seconds + delta_seconds).max(0.0);
        }
    }
    for marker in &mut song.section_markers {
        if at_or_after_anchor(marker.start_seconds) {
            marker.start_seconds = (marker.start_seconds + delta_seconds).max(0.0);
        }
    }
}

pub(super) fn next_downbeat_after_in_view_timeline(song: &Song, position_seconds: f64) -> f64 {
    if position_seconds <= 0.0 {
        return 0.0;
    }

    let mut boundaries = Vec::<ViewTempoBoundary>::new();
    for marker in &song.tempo_markers {
        if marker.start_seconds > 0.0 {
            boundaries.push(ViewTempoBoundary {
                start_seconds: warp_timeline_seconds_at(song, marker.start_seconds),
                time_signature: None,
            });
        }
    }
    for marker in &song.time_signature_markers {
        if marker.start_seconds > 0.0 {
            boundaries.push(ViewTempoBoundary {
                start_seconds: warp_timeline_seconds_at(song, marker.start_seconds),
                time_signature: Some(marker.signature.as_str()),
            });
        }
    }
    for region in &song.regions {
        if !region.warp_enabled && region.transpose_semitones != 0 {
            if region.start_seconds > 0.0 {
                boundaries.push(ViewTempoBoundary {
                    start_seconds: warp_timeline_seconds_at(song, region.start_seconds),
                    time_signature: None,
                });
            }
            if region.end_seconds > 0.0 {
                boundaries.push(ViewTempoBoundary {
                    start_seconds: warp_timeline_seconds_at(song, region.end_seconds),
                    time_signature: None,
                });
            }
        }
    }
    boundaries.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut segment_start_seconds = 0.0_f64;
    let mut segment_time_signature = song.time_signature.as_str();
    let mut cumulative_bars = 0.0_f64;
    let mut segment_end_seconds = f64::INFINITY;
    // A time signature marker ahead is a downbeat itself (the bar restarts
    // there): the next downbeat is never past it.
    let mut next_signature_seconds = f64::INFINITY;

    for boundary in boundaries {
        if boundary.start_seconds > position_seconds {
            if segment_end_seconds.is_infinite() {
                segment_end_seconds = boundary.start_seconds;
            }
            if boundary.time_signature.is_some() {
                next_signature_seconds = boundary.start_seconds;
                break;
            }
            continue;
        }
        if boundary.start_seconds > segment_start_seconds {
            let span = view_tempo_span(song, segment_start_seconds, boundary.start_seconds);
            cumulative_bars += span.quarters_between(segment_start_seconds, boundary.start_seconds)
                / quarters_per_bar(segment_time_signature);
            segment_start_seconds = boundary.start_seconds;
        }
        if let Some(next_signature) = boundary.time_signature {
            // Any time signature marker restarts the bar, same meter or not,
            // like the engine's metronome and the timeline grid: the song
            // analysis puts one where the click skips a beat.
            cumulative_bars = (cumulative_bars - 1e-9).ceil();
            segment_time_signature = next_signature;
        }
    }

    let span = view_tempo_span(song, segment_start_seconds, segment_end_seconds);
    let per_bar = quarters_per_bar(segment_time_signature);
    let local_bars = span.quarters_between(segment_start_seconds, position_seconds) / per_bar;
    if !local_bars.is_finite() {
        return position_seconds;
    }
    let target_total_bars = (cumulative_bars + local_bars - 1e-9).ceil().max(0.0);
    span.seconds_after(
        segment_start_seconds,
        (target_total_bars - cumulative_bars) * per_bar,
    )
    .min(next_signature_seconds)
}

fn quarters_per_bar(time_signature: &str) -> f64 {
    let part = |text: &str| text.trim().parse::<u32>().ok().filter(|n| *n > 0);
    let (beats, unit) = time_signature
        .split_once('/')
        .map(|(num, den)| (part(num).unwrap_or(4), part(den).unwrap_or(4)))
        .unwrap_or((4, 4));
    f64::from(beats) * 4.0 / f64::from(unit)
}

/// The view-time tempo between two view instants with no tempo, meter or
/// varispeed boundary between them: the source map's tempo (a ramp's line
/// included) scaled by the varispeed in force.
fn view_tempo_span(song: &Song, view_start: f64, view_end: f64) -> TempoSpan {
    let source_start = source_seconds_at_view(song, view_start);
    let scale = varispeed_scale_at_source(song, source_start);
    let source_span = tempo_span_at(song, source_start);
    let start_bpm = (source_span.bpm_at(source_start) * scale).max(1.0);
    if !source_span.is_ramp() || !view_end.is_finite() {
        return TempoSpan::constant(view_start, start_bpm);
    }
    let source_end = source_seconds_at_view(song, view_end);
    TempoSpan {
        start: view_start,
        end: view_end,
        start_bpm,
        end_bpm: (source_span.bpm_at(source_end) * scale).max(1.0),
    }
}

pub(super) fn varispeed_scale_at_source(song: &Song, source_seconds: f64) -> f64 {
    let Some(region) = song.regions.iter().find(|region| {
        !region.warp_enabled
            && region.transpose_semitones != 0
            && source_seconds >= region.start_seconds
            && source_seconds < region.end_seconds
    }) else {
        return 1.0;
    };
    let scale = 2.0_f64.powf(region.transpose_semitones as f64 / 12.0);
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

pub(super) fn refresh_song_duration(song: &mut Song) {
    let max_clip_end = song
        .clips
        .iter()
        .map(|clip| clip.timeline_start_seconds + clip.duration_seconds)
        .fold(0.0_f64, f64::max);
    // Regions must fit inside the song. If a region's end extends past
    // the latest clip — typical after a user-grabbed resize that
    // expanded the region's bounds — the engine's session validator
    // rejects the load with "Region X is outside its song". Take the
    // max of both so the song duration always envelops every region.
    let max_region_end = song
        .regions
        .iter()
        .map(|region| region.end_seconds)
        .fold(0.0_f64, f64::max);

    song.duration_seconds = max_clip_end.max(max_region_end).max(1.0);
}

/// The warped timeline of `song` restricted to what the musical position
/// (`musical_position_summary`) reads: tempo, meter and their markers. The
/// warp itself only reads `bpm`, `tempo_markers` and `regions`
/// (libretracks-core/src/warp.rs). Clips, tracks and section markers are left
/// out on purpose: the transport snapshot builds this on every poll, and
/// copying a whole session there twice per poll was most of its cost.
pub(super) fn song_timing_for_transport(song: &Song) -> Song {
    let timing_only = Song {
        id: song.id.clone(),
        title: String::new(),
        artist: None,
        key: None,
        bpm: song.bpm,
        time_signature: song.time_signature.clone(),
        duration_seconds: song.duration_seconds,
        tempo_markers: song.tempo_markers.clone(),
        time_signature_markers: song.time_signature_markers.clone(),
        regions: song.regions.clone(),
        tracks: Vec::new(),
        clips: Vec::new(),
        midi_clips: Vec::new(),
        video_clips: Vec::new(),
        section_markers: Vec::new(),
    };
    song_with_warped_timeline_for_transport(&timing_only)
}

pub(super) fn song_with_warped_timeline_for_transport(song: &Song) -> Song {
    let source_song = song.clone();
    let mut runtime = song.clone();

    // Build a track_id -> transpose_enabled lookup so the per-clip varispeed
    // path can read the right flag without scanning runtime.tracks N times.
    let track_transpose_enabled: std::collections::HashMap<&str, bool> = source_song
        .tracks
        .iter()
        .map(|track| (track.id.as_str(), track.transpose_enabled))
        .collect();

    for clip in &mut runtime.clips {
        let source_start_seconds = clip.timeline_start_seconds;
        let transpose_enabled = track_transpose_enabled
            .get(clip.track_id.as_str())
            .copied()
            .unwrap_or(true);
        // Ableton-style: warp-on clips follow warp; warp-off pitched clips
        // shrink/expand by pitch_scale (varispeed). Clip START always uses
        // the warp mapping so the musical grid stays consistent; only the
        // clip's own duration absorbs varispeed.
        clip.timeline_start_seconds = warp_timeline_seconds_at(&source_song, source_start_seconds);
        clip.duration_seconds = audible_clip_duration_seconds(
            &source_song,
            source_start_seconds,
            clip.duration_seconds,
            transpose_enabled,
        );
    }

    for region in &mut runtime.regions {
        let source_start_seconds = region.start_seconds;
        let source_end_seconds = region.end_seconds;
        region.start_seconds = warp_timeline_seconds_at(&source_song, source_start_seconds);
        region.end_seconds = warp_timeline_seconds_at(&source_song, source_end_seconds)
            .max(region.start_seconds + 0.001);
    }

    for marker in &mut runtime.section_markers {
        marker.start_seconds = warp_timeline_seconds_at(&source_song, marker.start_seconds);
    }
    for marker in &mut runtime.tempo_markers {
        let source_start_seconds = marker.start_seconds;
        marker.start_seconds = warp_timeline_seconds_at(&source_song, marker.start_seconds);
        if let Some(scale) = varispeed_scale_at_source_second(&source_song, source_start_seconds) {
            marker.bpm *= scale;
        }
    }
    for marker in &mut runtime.time_signature_markers {
        marker.start_seconds = warp_timeline_seconds_at(&source_song, marker.start_seconds);
    }

    runtime.duration_seconds = runtime
        .clips
        .iter()
        .map(|clip| clip.timeline_start_seconds + clip.duration_seconds)
        .fold(
            warp_timeline_seconds_at(&source_song, source_song.duration_seconds),
            f64::max,
        )
        .max(1.0);
    add_varispeed_tempo_boundaries(&source_song, &mut runtime);
    runtime
}

pub(super) fn semitones_to_pitch_scale(semitones: i32) -> f64 {
    let scale = 2.0_f64.powf(semitones as f64 / 12.0);
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

pub(super) fn varispeed_scale_at_source_second(song: &Song, source_seconds: f64) -> Option<f64> {
    song.regions.iter().find_map(|region| {
        if region.warp_enabled
            || region.transpose_semitones == 0
            || source_seconds < region.start_seconds
            || source_seconds >= region.end_seconds
        {
            return None;
        }
        Some(semitones_to_pitch_scale(region.transpose_semitones))
    })
}

pub(super) fn add_varispeed_tempo_boundaries(source_song: &Song, runtime: &mut Song) {
    let mut synthetic_markers = Vec::new();
    for region in &source_song.regions {
        if region.warp_enabled || region.transpose_semitones == 0 {
            continue;
        }
        let scale = semitones_to_pitch_scale(region.transpose_semitones);
        if (scale - 1.0).abs() < f64::EPSILON {
            continue;
        }
        let view_start = warp_timeline_seconds_at(source_song, region.start_seconds);
        let view_end = warp_timeline_seconds_at(source_song, region.end_seconds).max(view_start);
        // A boundary inside a ramp carries it on (its own bpm is the ramp's
        // there), or it would flatten the rest of the ramp into a step.
        let in_ramp = |at: f64| tempo_span_at(source_song, at).is_ramp();
        synthetic_markers.push(TempoMarker {
            id: format!("{}_varispeed_start", region.id),
            start_seconds: view_start,
            bpm: effective_bpm_at(source_song, region.start_seconds) * scale,
            ramp: in_ramp(region.start_seconds),
            source_bpm: None,
        });
        synthetic_markers.push(TempoMarker {
            id: format!("{}_varispeed_end", region.id),
            start_seconds: view_end,
            bpm: effective_bpm_at(source_song, region.end_seconds),
            ramp: in_ramp(region.end_seconds),
            source_bpm: None,
        });
    }
    runtime.tempo_markers.extend(synthetic_markers);
    runtime.tempo_markers.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

pub(super) fn song_has_active_warp(song: &Song) -> bool {
    song.regions.iter().any(|region| {
        region.warp_enabled
            && region
                .warp_source_bpm
                .is_some_and(|bpm| bpm.is_finite() && bpm > 0.0)
    })
}

pub(super) fn sanitize_region_bounds(
    _song: &Song,
    start_seconds: f64,
    end_seconds: f64,
) -> Result<(f64, f64), DesktopError> {
    if !start_seconds.is_finite() || !end_seconds.is_finite() {
        return Err(DesktopError::AudioCommand(
            "region bounds must be finite".into(),
        ));
    }

    let clamped_start_seconds = start_seconds.max(0.0);
    let clamped_end_seconds = end_seconds.max(clamped_start_seconds + 0.001);
    if clamped_end_seconds <= clamped_start_seconds {
        return Err(DesktopError::AudioCommand(
            "region end must be greater than region start".into(),
        ));
    }

    Ok((clamped_start_seconds, clamped_end_seconds))
}

pub(super) fn normalize_ui_color(color: Option<&str>) -> Result<Option<String>, DesktopError> {
    let Some(color) = color.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };

    let hex = color.strip_prefix('#').unwrap_or(color);
    if hex.len() != 6 || !hex.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return Err(DesktopError::AudioCommand(
            "color must be a #RRGGBB hex value".into(),
        ));
    }

    Ok(Some(format!("#{}", hex.to_ascii_uppercase())))
}

pub(super) fn replace_song_region_range(song: &mut Song, replacement: SongRegion) {
    let mut next_regions = Vec::with_capacity(song.regions.len() + 2);
    let mut fragment_index = 0usize;

    for region in &song.regions {
        if region.end_seconds <= replacement.start_seconds
            || region.start_seconds >= replacement.end_seconds
        {
            next_regions.push(region.clone());
            continue;
        }

        if region.start_seconds < replacement.start_seconds {
            fragment_index += 1;
            let keys = region.key_map_between(region.start_seconds, replacement.start_seconds);
            next_regions.push(SongRegion { crossfade_seconds: None, crossfade_shape: None, 
                drum_loop: region.drum_loop.clone(),
                lyrics: region.lyrics.clone(),
                id: format!(
                    "{}_fragment_{}_{}",
                    region.id,
                    timestamp_suffix(),
                    fragment_index
                ),
                name: region.name.clone(),
                start_seconds: region.start_seconds,
                end_seconds: replacement.start_seconds,
                transpose_semitones: region.pitch_between(region.start_seconds, replacement.start_seconds).0,
                key: keys.key,
                key_changes: keys.changes,
                warp_enabled: region.warp_enabled,
                warp_source_bpm: region.warp_source_bpm,
                master: region.master.clone(),
                compact_column_width_rem: region.compact_column_width_rem,
                chart: region.chart.clone(),
                cover_image: region.cover_image.clone(),
                voice_guide_count_style: region.voice_guide_count_style,
                structure: None,
                pitch_changes: region.pitch_between(region.start_seconds, replacement.start_seconds).1,
                medley: region.medley.clone(),
            });
        }

        if region.end_seconds > replacement.end_seconds {
            fragment_index += 1;
            let keys = region.key_map_between(replacement.end_seconds, region.end_seconds);
            next_regions.push(SongRegion { crossfade_seconds: None, crossfade_shape: None, 
                drum_loop: region.drum_loop.clone(),
                lyrics: region.lyrics.clone(),
                id: format!(
                    "{}_fragment_{}_{}",
                    region.id,
                    timestamp_suffix(),
                    fragment_index
                ),
                name: region.name.clone(),
                start_seconds: replacement.end_seconds,
                end_seconds: region.end_seconds,
                transpose_semitones: region.pitch_between(replacement.end_seconds, region.end_seconds).0,
                key: keys.key,
                key_changes: keys.changes,
                warp_enabled: region.warp_enabled,
                warp_source_bpm: region.warp_source_bpm,
                master: region.master.clone(),
                compact_column_width_rem: region.compact_column_width_rem,
                chart: region.chart.clone(),
                cover_image: region.cover_image.clone(),
                voice_guide_count_style: region.voice_guide_count_style,
                structure: None,
                pitch_changes: region.pitch_between(replacement.end_seconds, region.end_seconds).1,
                medley: region.medley.clone(),
            });
        }
    }

    next_regions.push(replacement);
    sort_song_regions(&mut next_regions);
    song.regions = next_regions;
}

pub(super) fn sort_song_regions(regions: &mut Vec<SongRegion>) {
    regions.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                left.end_seconds
                    .partial_cmp(&right.end_seconds)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
}

/// Cut `clip` at `split_seconds_source`, or `None` if either half would be
/// shorter than `MIN_CLIP_DURATION_SECONDS`. Clip positions and durations are stored in source time (the view
/// maps them through `warp_timeline_seconds_at`), so the cut point must be
/// converted from view time by the caller — comparing a view-time cursor
/// against them lands the cut early once a stretched song precedes the clip.
pub(super) fn split_clip_at_source(
    clip: &Clip,
    split_seconds_source: f64,
    left_id: String,
    right_id: String,
) -> Option<(Clip, Clip)> {
    let clip_end = clip.timeline_start_seconds + clip.duration_seconds;
    // Not just strictly inside: a point a float error away from an edge would
    // leave a crumb that rounds to 0 frames and makes the engine refuse the song.
    if split_seconds_source - clip.timeline_start_seconds < MIN_CLIP_DURATION_SECONDS
        || clip_end - split_seconds_source < MIN_CLIP_DURATION_SECONDS
    {
        return None;
    }
    let left_duration = split_seconds_source - clip.timeline_start_seconds;
    // Each half keeps only its outer fade: the new inner edges start hard,
    // like cutting a clip in any DAW.
    let mut left_clip = Clip {
        id: left_id,
        duration_seconds: left_duration,
        fade_out_seconds: None,
        ..clip.clone()
    };
    let mut right_clip = Clip {
        id: right_id,
        timeline_start_seconds: split_seconds_source,
        source_start_seconds: clip.source_start_seconds + left_duration,
        duration_seconds: clip_end - split_seconds_source,
        fade_in_seconds: None,
        ..clip.clone()
    };
    clamp_clip_fades(&mut left_clip);
    clamp_clip_fades(&mut right_clip);
    Some((left_clip, right_clip))
}

/// Keep a clip's fades inside it: the fade in fits the clip, the fade out fits
/// what the fade in leaves. A fade that ends up at 0 is stored as `None`.
pub(crate) fn clamp_clip_fades(clip: &mut Clip) {
    let duration = clip.duration_seconds.max(0.0);
    let fade_in = clip
        .fade_in_seconds
        .filter(|fade| fade.is_finite())
        .map(|fade| fade.clamp(0.0, duration));
    let room_left = duration - fade_in.unwrap_or(0.0);
    let fade_out = clip
        .fade_out_seconds
        .filter(|fade| fade.is_finite())
        .map(|fade| fade.clamp(0.0, room_left));
    clip.fade_in_seconds = fade_in.filter(|fade| *fade > 0.0);
    clip.fade_out_seconds = fade_out.filter(|fade| *fade > 0.0);
}

/// Split every clip whose span strictly contains `split_seconds_source` into
/// two clips at that point. Same cut as `split_clips`, but applied to whichever
/// clips cross the point rather than a caller-chosen set. Used when splitting a
/// song region (and reconciling imports) so no clip straddles a song boundary
/// (the engine rejects boundary-crossing clips). Takes source time, like the
/// region bounds it is cut against.
pub(super) fn split_clips_crossing_point(song: &mut Song, split_seconds_source: f64) {
    let suffix_base = timestamp_suffix();
    let mut index = 0;
    let mut counter = 0;
    while index < song.clips.len() {
        let Some((left_clip, right_clip)) = split_clip_at_source(
            &song.clips[index],
            split_seconds_source,
            format!("clip_{}_{}_l", suffix_base, counter),
            format!("clip_{}_{}_r", suffix_base, counter),
        ) else {
            index += 1;
            continue;
        };

        song.clips.splice(index..=index, [left_clip, right_clip]);
        // Skip past both halves; neither crosses the point anymore.
        index += 2;
        counter += 1;
    }
}

/// Make an imported song's clips legal against its region (song) boundaries. The
/// engine rejects a clip that crosses from one region into the next. Reaper
/// region-end boundaries can be a few ms shorter than the audio items inside
/// them, so a clip may overrun its region and invade the following song. This:
///   1. splits any clip straddling a region boundary (each region end), then
///   2. grows every region's end to cover the clips that START inside it, capped
///      at the next region's start so regions never overlap.
/// A single-region import just gets its end grown to the last clip end (no split
/// needed). Idempotent-ish and cheap; safe to run once at the end of an import.
pub(super) fn reconcile_regions_and_clips(song: &mut Song) {
    if song.regions.is_empty() {
        return;
    }
    sort_song_regions(&mut song.regions);

    // 1) Split clips that cross any interior region boundary (each region start
    //    after the first is a boundary between two songs).
    let boundaries: Vec<f64> = song
        .regions
        .iter()
        .skip(1)
        .map(|region| region.start_seconds)
        .collect();
    for boundary in boundaries {
        split_clips_crossing_point(song, boundary);
    }

    // 2) Grow each region end to cover clips starting inside it, capped by the
    //    next region's start (half-open [start, end)).
    let region_count = song.regions.len();
    for index in 0..region_count {
        let start = song.regions[index].start_seconds;
        let cap = song
            .regions
            .get(index + 1)
            .map(|next| next.start_seconds)
            .unwrap_or(f64::INFINITY);
        let max_clip_end = song
            .clips
            .iter()
            .filter(|clip| {
                clip.timeline_start_seconds >= start - 0.0001 && clip.timeline_start_seconds < cap
            })
            .map(|clip| clip.timeline_start_seconds + clip.duration_seconds)
            .fold(song.regions[index].end_seconds, f64::max);
        // Never let the end reach/exceed the next region's start.
        let capped_end = if cap.is_finite() {
            max_clip_end.min(cap)
        } else {
            max_clip_end
        };
        song.regions[index].end_seconds = capped_end.max(start + 0.001);
    }

    refresh_song_duration(song);
}

#[cfg(test)]
mod snap_regions_after_to_downbeats_tests {
    use super::*;
    use libretracks_core::SongMaster;

    fn region(id: &str, start: f64, end: f64) -> SongRegion {
        SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: id.into(),
            name: id.into(),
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

    /// 120 BPM, 4/4 → one bar is exactly 2 seconds, so every downbeat
    /// lands on an even second. Keeps the expected values readable.
    fn song_with(regions: Vec<SongRegion>) -> Song {
        Song {
            id: "song".into(),
            title: "song".into(),
            artist: None,
            key: None,
            bpm: 120.0,
            time_signature: "4/4".into(),
            duration_seconds: 0.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions,
            tracks: vec![],
            clips: vec![],
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![],
        }
    }

    #[test]
    fn leaves_non_overlapping_followers_exactly_where_they_are() {
        // The reported bug: two songs separated by a wide gap. Moving
        // the first one must not drag the second one up against it.
        let mut song = song_with(vec![region("a", 0.0, 10.0), region("b", 40.0, 50.0)]);

        snap_regions_after_to_downbeats(&mut song, "a");

        let b = song.regions.iter().find(|r| r.id == "b").unwrap();
        assert_eq!(b.start_seconds, 40.0, "the gap the user left must survive");
        assert_eq!(b.end_seconds, 50.0);
    }

    #[test]
    fn ignores_regions_that_sit_before_the_moved_one_after_a_long_drag() {
        // Song 3 was dragged far past song 4, so after sorting it is
        // LAST in the list and song 4 sits before it. Anchoring the
        // scan to list position instead of timeline position used to
        // treat song 4 as a follower and drag it along behind song 3.
        let mut song = song_with(vec![
            region("s1", 0.0, 10.0),
            region("s2", 10.0, 20.0),
            region("s4", 30.0, 40.0),
            region("s3", 50.0, 60.0),
        ]);

        snap_regions_after_to_downbeats(&mut song, "s3");

        let s4 = song.regions.iter().find(|r| r.id == "s4").unwrap();
        assert_eq!(s4.start_seconds, 30.0, "s4 must not chase s3");
        assert_eq!(s4.end_seconds, 40.0);
    }

    #[test]
    fn pushes_the_overlapping_follower_clear_of_its_predecessor() {
        // "a" ends at 11.0, overlapping "b" which starts at 9.0, so
        // "b" has to move. Overlapped regions map view↔source cleanly now
        // (the later one starts where the earlier ends), so b lands on the
        // first downbeat after a's end (12.0 at 120 BPM); the clamp to the
        // predecessor's end remains as a floor.
        let mut song = song_with(vec![region("a", 0.0, 11.0), region("b", 9.0, 19.0)]);

        snap_regions_after_to_downbeats(&mut song, "a");

        let b = song.regions.iter().find(|r| r.id == "b").unwrap();
        assert_eq!(b.start_seconds, 12.0, "must clear the overlap, on a downbeat");
        assert_eq!(b.end_seconds, 22.0, "length is preserved");
    }

    #[test]
    fn preserves_relative_spacing_of_regions_behind_the_pushed_one() {
        // "b" overlaps and gets pushed 9.0 → 12.0 (+3.0). "c" sat 10s
        // after b's end; it must still sit 10s after b's new end
        // rather than being re-snapped flush against it.
        let mut song = song_with(vec![
            region("a", 0.0, 11.0),
            region("b", 9.0, 19.0),
            region("c", 29.0, 39.0),
        ]);

        snap_regions_after_to_downbeats(&mut song, "a");

        let b = song.regions.iter().find(|r| r.id == "b").unwrap();
        let c = song.regions.iter().find(|r| r.id == "c").unwrap();
        assert_eq!(b.end_seconds, 22.0);
        assert_eq!(
            c.start_seconds - b.end_seconds,
            10.0,
            "spacing between followers is layout, not slack to collapse"
        );
    }

    #[test]
    fn treats_back_to_back_regions_as_touching_not_overlapping() {
        let mut song = song_with(vec![region("a", 0.0, 10.0), region("b", 10.0, 20.0)]);

        snap_regions_after_to_downbeats(&mut song, "a");

        let b = song.regions.iter().find(|r| r.id == "b").unwrap();
        assert_eq!(b.start_seconds, 10.0, "end == start must not trigger a push");
    }

    #[test]
    fn is_a_noop_when_the_moved_region_is_last() {
        let mut song = song_with(vec![region("a", 0.0, 10.0), region("b", 40.0, 50.0)]);

        snap_regions_after_to_downbeats(&mut song, "b");

        let a = song.regions.iter().find(|r| r.id == "a").unwrap();
        assert_eq!(a.start_seconds, 0.0);
    }
}

#[cfg(test)]
mod clip_fade_tests {
    use super::*;

    fn clip(fade_in: Option<f64>, fade_out: Option<f64>) -> Clip {
        Clip { owner_region_id: None,
            id: "c".into(),
            track_id: "t".into(),
            file_path: "audio/a.wav".into(),
            timeline_start_seconds: 10.0,
            source_start_seconds: 0.0,
            duration_seconds: 8.0,
            gain: 1.0,
            fade_in_seconds: fade_in,
            fade_out_seconds: fade_out,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        }
    }

    #[test]
    fn splitting_keeps_only_the_outer_fade_on_each_half() {
        let (left, right) =
            split_clip_at_source(&clip(Some(1.0), Some(2.0)), 14.0, "l".into(), "r".into())
                .expect("the cut is inside the clip");
        assert_eq!(left.fade_in_seconds, Some(1.0));
        assert_eq!(left.fade_out_seconds, None);
        assert_eq!(right.fade_in_seconds, None);
        assert_eq!(right.fade_out_seconds, Some(2.0));
    }

    #[test]
    fn splitting_a_float_error_away_from_an_edge_leaves_the_clip_whole() {
        // 10 + 8 computed another way lands a hair short of the clip end; the
        // old strict check cut there and left a ~1e-13 s clip of 0 frames.
        let end = 10.0 + 8.0 - 5.684341886080801e-13;
        assert!(split_clip_at_source(&clip(None, None), end, "l".into(), "r".into()).is_none());
        let start = 10.0 + 1.0e-9;
        assert!(split_clip_at_source(&clip(None, None), start, "l".into(), "r".into()).is_none());
        assert!(split_clip_at_source(&clip(None, None), 17.99, "l".into(), "r".into()).is_some());
    }

    #[test]
    fn splitting_shrinks_an_outer_fade_longer_than_its_half() {
        let (left, _) =
            split_clip_at_source(&clip(Some(6.0), None), 13.0, "l".into(), "r".into())
                .expect("the cut is inside the clip");
        assert_eq!(left.duration_seconds, 3.0);
        assert_eq!(left.fade_in_seconds, Some(3.0));
    }

    #[test]
    fn clamping_fits_the_fade_out_in_what_the_fade_in_leaves() {
        let mut faded = clip(Some(5.0), Some(5.0));
        clamp_clip_fades(&mut faded);
        assert_eq!(faded.fade_in_seconds, Some(5.0));
        assert_eq!(faded.fade_out_seconds, Some(3.0));

        let mut zeroed = clip(Some(0.0), Some(f64::NAN));
        clamp_clip_fades(&mut zeroed);
        assert_eq!(zeroed.fade_in_seconds, None);
        assert_eq!(zeroed.fade_out_seconds, None);
    }
}
