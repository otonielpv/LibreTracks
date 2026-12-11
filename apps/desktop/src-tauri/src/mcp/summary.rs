//! Compact views of the session for the assistant (D10): never waveforms, never
//! the whole `get_song_view`. User text (names, markers, lyrics) always sits
//! in named data fields, apart from anything the server says (D14).

use libretracks_core::lead_time::{LeadGrid, LeadUnit};
use libretracks_core::model::{Marker, Song, SongRegion, Track, TrackKind};
use libretracks_core::section_vocab::marker_section_id;
use libretracks_core::warp::warp_timeline_seconds_at;
use serde_json::{json, Value};

use super::resolve::{markers_of, original_sections, songs_in_order, tracks_of};

pub const DEFAULT_PAGE: usize = 100;
pub const MAX_PAGE: usize = 500;

fn round(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    (value * factor).round() / factor
}

fn db(linear: f64) -> Value {
    if linear <= 0.0 {
        Value::Null
    } else {
        json!(round(20.0 * linear.log10(), 1))
    }
}

fn kind_name(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Audio => "audio",
        TrackKind::Folder => "folder",
        TrackKind::Midi => "midi",
        TrackKind::Video => "video",
    }
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// 1-based bar number of `seconds` counted from the song's start.
fn bar_at(grid: &LeadGrid, region: &SongRegion, seconds: f64) -> u64 {
    grid.musical_span(region.start_seconds, seconds.max(region.start_seconds), LeadUnit::Bars)
        .floor() as u64
        + 1
}

fn bpm_at(song: &Song, seconds: f64) -> f64 {
    song.tempo_markers
        .iter()
        .filter(|m| m.start_seconds <= seconds + 1e-6)
        .max_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds))
        .map(|m| m.bpm)
        .unwrap_or(song.bpm)
}

fn signature_at(song: &Song, seconds: f64) -> &str {
    song.time_signature_markers
        .iter()
        .filter(|m| m.start_seconds <= seconds + 1e-6)
        .max_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds))
        .map(|m| m.signature.as_str())
        .unwrap_or(song.time_signature.as_str())
}

fn in_region(region: &SongRegion, seconds: f64) -> bool {
    seconds >= region.start_seconds - 1e-6 && seconds < region.end_seconds
}

fn region_track_ids<'a>(song: &'a Song, region: &SongRegion) -> Vec<&'a str> {
    tracks_of(song, region).iter().map(|t| t.id.as_str()).collect()
}

fn song_row(song: &Song, region: &SongRegion, position: usize) -> Value {
    let ids = region_track_ids(song, region);
    let midi = song
        .midi_clips
        .iter()
        .filter(|c| ids.contains(&c.track_id.as_str()) && in_region(region, c.timeline_start_seconds))
        .count();
    json!({
        "position": position,
        "id": region.id,
        "name": region.name,
        "startSeconds": round(region.start_seconds, 3),
        "durationSeconds": round(region.end_seconds - region.start_seconds, 3),
        "bpm": round(bpm_at(song, region.start_seconds), 2),
        "timeSignature": signature_at(song, region.start_seconds),
        "key": region.key,
        "transposeSemitones": region.transpose_semitones,
        "markerCount": markers_of(song, region).len(),
        "trackCount": ids.len(),
        "hasChart": region.chart.as_ref().is_some_and(|c| !c.text.trim().is_empty()),
        "midiClipCount": midi,
        "hasArrangement": region.structure.is_some(),
        "warpEnabled": region.warp_enabled,
    })
}

/// Every song with the figures a person scans: order, length, tempo, key.
pub fn session_overview(song: &Song, extra: Value) -> Value {
    let rows: Vec<Value> = songs_in_order(song)
        .iter()
        .enumerate()
        .map(|(i, region)| song_row(song, region, i + 1))
        .collect();
    json!({
        "songCount": rows.len(),
        "songs": rows,
        "totalDurationSeconds": round(song.duration_seconds, 1),
        "extra": extra,
    })
}

/// Seconds from the start of the song as the timeline shows them (after
/// warp): the base the tools take positions in.
fn view_offset(song: &Song, region: &SongRegion, source: f64) -> f64 {
    round(
        warp_timeline_seconds_at(song, source) - warp_timeline_seconds_at(song, region.start_seconds),
        3,
    )
}

fn marker_json(song: &Song, grid: &LeadGrid, region: &SongRegion, marker: &Marker) -> Value {
    let section = marker_section_id(marker).map(|s| {
        json!({
            "kind": serde_json::to_value(s.kind).unwrap_or(Value::Null),
            "variant": s.variant,
        })
    });
    json!({
        "id": marker.id,
        "name": marker.name,
        "seconds": view_offset(song, region, marker.start_seconds),
        "bar": bar_at(grid, region, marker.start_seconds),
        "kind": serde_json::to_value(marker.kind).unwrap_or(Value::Null),
        "section": section,
    })
}

fn track_json(song: &Song, track: &Track) -> Value {
    let clips = song.clips.iter().filter(|c| c.track_id == track.id).count();
    let midi = song.midi_clips.iter().filter(|c| c.track_id == track.id).count();
    json!({
        "id": track.id,
        "name": track.name,
        "kind": kind_name(track.kind),
        "parentId": track.parent_track_id,
        "volumeDb": db(track.volume),
        "pan": round(track.pan, 2),
        "muted": track.muted,
        "solo": track.solo,
        "clipCount": clips,
        "midiClipCount": midi,
        "color": track.color,
        "hasEq": track.eq.is_some(),
    })
}

/// The sections arrangements are made of and the saved arrangements, by name,
/// so the assistant can build one without guessing ids.
fn arrangements_json(song: &Song, region: &SongRegion) -> Value {
    let sections = original_sections(song, region);
    let name_of = |id: &str| {
        sections
            .iter()
            .find(|(sid, _)| sid == id)
            .map_or_else(|| id.to_string(), |(_, n)| n.clone())
    };
    let saved: Vec<Value> = region
        .structure
        .as_ref()
        .map(|s| {
            s.arrangements
                .iter()
                .map(|a| {
                    json!({
                        "name": a.name,
                        "applied": s.applied_arrangement_id.as_deref() == Some(a.id.as_str()),
                        "sections": a.blocks.iter().map(|b| name_of(&b.section_marker_id)).collect::<Vec<_>>(),
                        "editedBlocks": a.blocks.iter().filter(|b| b.content.is_some()).count(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "sections": sections.iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>(),
        "saved": saved,
        "appliedName": region.structure.as_ref().and_then(|s| s.applied_arrangement()).map(|a| a.name.clone()),
    })
}

fn page(items: Vec<Value>, offset: usize, limit: usize) -> Value {
    let total = items.len();
    let limit = limit.clamp(1, MAX_PAGE);
    let slice: Vec<Value> = items.into_iter().skip(offset).take(limit).collect();
    let end = offset + slice.len();
    json!({
        "total": total,
        "offset": offset,
        "items": slice,
        "nextOffset": (end < total).then_some(end),
    })
}

/// One song in detail. `include` opts in to the bulky parts, paginated:
/// `clips`, `midiClips`, `chartText`.
pub fn song_detail(
    song: &Song,
    region: &SongRegion,
    include: &[String],
    offset: usize,
    limit: usize,
) -> Value {
    let grid = LeadGrid::new(song);
    let position = songs_in_order(song)
        .iter()
        .position(|r| r.id == region.id)
        .map_or(0, |p| p + 1);
    let tracks = tracks_of(song, region);
    let ids: Vec<&str> = tracks.iter().map(|t| t.id.as_str()).collect();

    let tempo_map: Vec<Value> = song
        .tempo_markers
        .iter()
        .filter(|m| in_region(region, m.start_seconds))
        .map(|m| {
            json!({
                "id": m.id,
                "seconds": view_offset(song, region, m.start_seconds),
                "bar": bar_at(&grid, region, m.start_seconds),
                "bpm": round(m.bpm, 2),
                "ramp": m.ramp,
            })
        })
        .collect();
    let signatures: Vec<Value> = song
        .time_signature_markers
        .iter()
        .filter(|m| in_region(region, m.start_seconds))
        .map(|m| json!({"id": m.id, "seconds": view_offset(song, region, m.start_seconds), "signature": m.signature}))
        .collect();
    let mut out = json!({
        "song": song_row(song, region, position),
        "tempoMap": tempo_map,
        "timeSignatures": signatures,
        "keyChanges": region.key_changes.iter().map(|k| json!({"id": k.id, "offsetSeconds": round(k.offset_seconds, 3), "key": k.key})).collect::<Vec<_>>(),
        "markers": markers_of(song, region).iter().map(|m| marker_json(song, &grid, region, m)).collect::<Vec<_>>(),
        "tracks": tracks.iter().map(|t| track_json(song, t)).collect::<Vec<_>>(),
        "arrangements": arrangements_json(song, region),
        "master": {"gainDb": db(region.master.gain)},
        "chart": region.chart.as_ref().map(|c| json!({
            "present": !c.text.trim().is_empty(),
            "characters": c.text.chars().count(),
            "linkedMarkers": c.links.len(),
        })),
        "include": ["clips", "midiClips", "chartText"],
    });

    if include.iter().any(|i| i == "clips") {
        let clips: Vec<Value> = song
            .clips
            .iter()
            .filter(|c| ids.contains(&c.track_id.as_str()))
            .map(|c| {
                json!({
                    "id": c.id,
                    "trackId": c.track_id,
                    "file": basename(&c.file_path),
                    "startSeconds": round(c.timeline_start_seconds - region.start_seconds, 3),
                    "durationSeconds": round(c.duration_seconds, 3),
                    "gainDb": db(c.gain),
                })
            })
            .collect();
        out["clips"] = page(clips, offset, limit);
    }
    if include.iter().any(|i| i == "midiClips") {
        let clips: Vec<Value> = song
            .midi_clips
            .iter()
            .filter(|c| ids.contains(&c.track_id.as_str()))
            .map(|c| {
                json!({
                    "id": c.id,
                    "trackId": c.track_id,
                    "name": c.name,
                    "startSeconds": round(c.timeline_start_seconds - region.start_seconds, 3),
                    "events": c.events.len(),
                })
            })
            .collect();
        out["midiClips"] = page(clips, offset, limit);
    }
    if include.iter().any(|i| i == "chartText") {
        if let Some(chart) = &region.chart {
            let chars: Vec<char> = chart.text.chars().collect();
            let size = limit.clamp(1, MAX_PAGE) * 40;
            let end = (offset + size).min(chars.len());
            out["chartText"] = json!({
                "text": chars.iter().skip(offset).take(end.saturating_sub(offset)).collect::<String>(),
                "offset": offset,
                "total": chars.len(),
                "nextOffset": (end < chars.len()).then_some(end),
            });
        }
    }
    out
}

/// How full the arrangement is, bar by bar, from clip placement and gain only
/// (data already in memory, nothing decoded): `0.0` empty, `1.0` the fullest
/// bar. It tells where sections thicken or drop out, not how loud they are.
pub fn energy_profile(song: &Song, region: &SongRegion, bars_per_value: usize) -> Value {
    let grid = LeadGrid::new(song);
    let step = bars_per_value.clamp(1, 32);
    let total_bars = grid
        .musical_span(region.start_seconds, region.end_seconds, LeadUnit::Bars)
        .ceil()
        .max(1.0) as usize;
    let audible: Vec<&Track> = tracks_of(song, region)
        .into_iter()
        .filter(|t| t.kind == TrackKind::Audio && !t.muted)
        .collect();
    let clips: Vec<(f64, f64, f64)> = song
        .clips
        .iter()
        .filter(|c| audible.iter().any(|t| t.id == c.track_id))
        .map(|c| {
            let gain = audible
                .iter()
                .find(|t| t.id == c.track_id)
                .map_or(1.0, |t| t.volume)
                * c.gain;
            (c.timeline_start_seconds, c.timeline_start_seconds + c.duration_seconds, gain.max(0.0))
        })
        .collect();
    let mut values = Vec::new();
    let mut bar = 0usize;
    while bar < total_bars {
        let from = grid.seconds_after(region.start_seconds, bar as f64, LeadUnit::Bars);
        let to = grid.seconds_after(region.start_seconds, (bar + step) as f64, LeadUnit::Bars);
        let mid = (from + to.min(region.end_seconds)) / 2.0;
        let weight: f64 = clips
            .iter()
            .filter(|(start, end, _)| *start <= mid && mid < *end)
            .map(|(_, _, gain)| gain.min(2.0))
            .sum();
        values.push(weight);
        bar += step;
    }
    let peak = values.iter().cloned().fold(0.0, f64::max);
    let normalized: Vec<f64> = values
        .iter()
        .map(|v| if peak > 0.0 { round(v / peak, 2) } else { 0.0 })
        .collect();
    let sections: Vec<Value> = markers_of(song, region)
        .iter()
        .map(|m| json!({"name": m.name, "bar": bar_at(&grid, region, m.start_seconds)}))
        .collect();
    json!({
        "unit": "fullness",
        "basis": "clip placement and gain; no audio decoded",
        "barsPerValue": step,
        "firstBar": 1,
        "values": normalized,
        "sections": sections,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn big_song() -> Song {
        let mut tracks = Vec::new();
        let mut clips = Vec::new();
        for t in 0..60 {
            tracks.push(json!({
                "id": format!("t{t}"), "name": format!("Track {t}"), "kind": "audio",
                "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false
            }));
            for c in 0..5 {
                clips.push(json!({
                    "id": format!("c{t}_{c}"), "trackId": format!("t{t}"),
                    "filePath": format!("C:/very/long/path/to/the/stems/folder/Track {t} part {c}.wav"),
                    "timelineStartSeconds": (c * 20) as f64, "sourceStartSeconds": 0.0,
                    "durationSeconds": 20.0, "gain": 1.0, "fadeInSeconds": null, "fadeOutSeconds": null
                }));
            }
        }
        let mut song: Song = serde_json::from_value(json!({
            "id": "s", "title": "T", "artist": null, "key": null, "bpm": 120.0,
            "durationSeconds": 100.0, "tracks": tracks, "clips": clips, "sectionMarkers": [
                {"id": "m1", "name": "Verso 1", "startSeconds": 0.0, "digit": null, "kind": "verse", "variant": 1},
                {"id": "m2", "name": "Coro", "startSeconds": 20.0, "digit": null, "kind": "chorus"}
            ],
            "regions": [{"id": "r1", "name": "Cancion", "startSeconds": 0.0, "endSeconds": 100.0, "key": "G"}]
        }))
        .unwrap();
        for track in &mut song.tracks {
            track.song_region_id = Some("r1".into());
        }
        song
    }

    // C4
    #[test]
    fn a_big_song_stays_under_the_cap_and_clips_are_paged() {
        let song = big_song();
        let region = &song.regions[0];
        let detail = song_detail(&song, region, &[], 0, DEFAULT_PAGE);
        let text = detail.to_string();
        assert!(text.len() < 60 * 1024, "default detail is {} bytes", text.len());
        assert_eq!(detail["tracks"].as_array().unwrap().len(), 60);
        assert!(detail.get("clips").is_none(), "clips only on request");

        let first = song_detail(&song, region, &["clips".into()], 0, 100);
        assert_eq!(first["clips"]["total"], 300);
        assert_eq!(first["clips"]["items"].as_array().unwrap().len(), 100);
        assert_eq!(first["clips"]["nextOffset"], 100);
        let last = song_detail(&song, region, &["clips".into()], 200, 100);
        assert_eq!(last["clips"]["items"].as_array().unwrap().len(), 100);
        assert!(last["clips"]["nextOffset"].is_null());
        assert!(first.to_string().len() < 60 * 1024);
        // Files are named, never full paths.
        assert_eq!(first["clips"]["items"][0]["file"], "Track 0 part 0.wav");
    }

    // C5
    #[test]
    fn summaries_carry_no_waveforms_and_no_song_view() {
        let song = big_song();
        let region = &song.regions[0];
        for value in [
            session_overview(&song, json!({})),
            song_detail(&song, region, &["clips".into(), "midiClips".into()], 0, 50),
            energy_profile(&song, region, 1),
        ] {
            let text = value.to_string().to_lowercase();
            for banned in ["peaks", "waveform", "summaries", "samples", "base64", "filepath"] {
                assert!(!text.contains(banned), "{banned} leaked into a summary");
            }
        }
    }

    // C6
    #[test]
    fn energy_profile_has_one_value_per_bar_from_memory() {
        let song = big_song();
        let region = &song.regions[0];
        // 100 s at 120 bpm 4/4 = 2 s per bar = 50 bars.
        let one = energy_profile(&song, region, 1);
        assert_eq!(one["values"].as_array().unwrap().len(), 50);
        let four = energy_profile(&song, region, 4);
        assert_eq!(four["values"].as_array().unwrap().len(), 13);
        assert_eq!(one["firstBar"], 1);
        assert!(one["values"].as_array().unwrap().iter().all(|v| (0.0..=1.0).contains(&v.as_f64().unwrap())));
        // Section bars: «Coro» at 20 s is bar 11.
        assert_eq!(one["sections"][1]["bar"], 11);

        // An empty bar reads lower than a full one.
        let mut sparse = big_song();
        sparse.clips.retain(|c| c.timeline_start_seconds < 20.0);
        let profile = energy_profile(&sparse, &sparse.regions[0].clone(), 1);
        let values = profile["values"].as_array().unwrap();
        assert!(values[0].as_f64().unwrap() > values[30].as_f64().unwrap());
    }

    #[test]
    fn overview_lists_songs_in_order_with_their_figures() {
        let song = big_song();
        let overview = session_overview(&song, json!({}));
        let row = &overview["songs"][0];
        assert_eq!(row["position"], 1);
        assert_eq!(row["name"], "Cancion");
        assert_eq!(row["key"], "G");
        assert_eq!(row["bpm"], 120.0);
        assert_eq!(row["markerCount"], 2);
        assert_eq!(row["trackCount"], 60);
        assert_eq!(row["hasChart"], false);
        // Markers report their canonical section.
        let detail = song_detail(&song, &song.regions[0], &[], 0, 10);
        assert_eq!(detail["markers"][0]["bar"], 1);
        assert_eq!(detail["markers"][1]["bar"], 11);
        assert_eq!(detail["markers"][1]["section"]["kind"], "chorus");
    }
}
