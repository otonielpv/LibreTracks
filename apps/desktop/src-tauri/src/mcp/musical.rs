//! Musical positions for the assistant: «bar 33», «one beat before Chorus 2»
//! or plain seconds, turned into the VIEW seconds the UI commands take. The
//! bar math is `LeadGrid` (tempo changes, ramps, signatures); the view
//! mapping is the warp map. No arithmetic of our own in between.

use libretracks_core::lead_time::{LeadGrid, LeadUnit};
use libretracks_core::model::{Song, SongRegion};
use libretracks_core::warp::{source_seconds_at_view, warp_timeline_seconds_at};
use serde_json::Value;

use super::resolve::resolve_section;

/// A point of the song in both time bases.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct At {
    /// Stored (source) seconds, as the model keeps them.
    pub source: f64,
    /// Seconds as the timeline shows them (after warp); what commands take.
    pub view: f64,
}

impl At {
    pub fn from_source(song: &Song, source: f64) -> Self {
        let source = source.max(0.0);
        Self {
            source,
            view: warp_timeline_seconds_at(song, source),
        }
    }

    pub fn from_view(song: &Song, view: f64) -> Self {
        let view = view.max(0.0);
        Self {
            source: source_seconds_at_view(song, view),
            view,
        }
    }
}

/// Where the song starts.
pub fn region_start(song: &Song, region: &SongRegion) -> At {
    At::from_source(song, region.start_seconds)
}

/// `{ "bar": 33, "beat": 1 }`, `{ "section": "Coro 2", "offsetBeats": -1 }`,
/// `{ "seconds": 12.5 }` or a bare number (seconds from the start of the
/// song, as the timeline shows them).
pub fn resolve_position(song: &Song, region: &SongRegion, value: &Value) -> Result<At, String> {
    let grid = LeadGrid::new(song);
    let start = region.start_seconds;
    if let Some(seconds) = value.as_f64() {
        return from_song_seconds(song, region, seconds);
    }
    let Some(object) = value.as_object() else {
        return Err("A position is {bar, beat}, {section, offsetBeats} or {seconds}".to_string());
    };
    if let Some(bar) = object.get("bar") {
        let bar = bar
            .as_f64()
            .filter(|b| *b >= 1.0 && b.fract() == 0.0)
            .ok_or("'bar' must be a whole number from 1")?;
        let beat = object.get("beat").map_or(Some(1.0), Value::as_f64);
        let beat = beat
            .filter(|b| *b >= 1.0 && b.is_finite())
            .ok_or("'beat' must be a number from 1")?;
        let bar_start = grid.seconds_after(start, bar - 1.0, LeadUnit::Bars);
        let source = grid.seconds_after(bar_start, beat - 1.0, LeadUnit::Beats);
        if source > region.end_seconds + 1e-6 {
            return Err(format!(
                "Bar {bar} beat {beat} is past the end of '{}'",
                region.name
            ));
        }
        return Ok(At::from_source(song, source));
    }
    if let Some(name) = object.get("section").and_then(Value::as_str) {
        let marker = resolve_section(song, region, name).map_err(|e| e.message())?;
        let offset = object
            .get("offsetBeats")
            .map_or(Some(0.0), Value::as_f64)
            .filter(|o| o.is_finite())
            .ok_or("'offsetBeats' must be a number")?;
        let source = if offset >= 0.0 {
            grid.seconds_after(marker.start_seconds, offset, LeadUnit::Beats)
        } else {
            grid.seconds_before(marker.start_seconds, -offset, LeadUnit::Beats)
        };
        if source < region.start_seconds - 1e-6 {
            return Err(format!("{offset} beats from '{name}' falls before the start of the song"));
        }
        return Ok(At::from_source(song, source));
    }
    if let Some(seconds) = object.get("seconds").and_then(Value::as_f64) {
        return from_song_seconds(song, region, seconds);
    }
    Err("A position is {bar, beat}, {section, offsetBeats} or {seconds}".to_string())
}

fn from_song_seconds(song: &Song, region: &SongRegion, seconds: f64) -> Result<At, String> {
    if !seconds.is_finite() || seconds < 0.0 {
        return Err("Seconds from the start of the song cannot be negative".to_string());
    }
    let view = region_start(song, region).view + seconds;
    Ok(At::from_view(song, view))
}

/// The bar and beat (1-based) of a stored time, for answers to the model.
pub fn bar_and_beat(song: &Song, region: &SongRegion, source: f64) -> (u32, f64) {
    let grid = LeadGrid::new(song);
    let bars = grid.musical_span(region.start_seconds, source, LeadUnit::Bars);
    let whole = (bars + 1e-6).floor();
    let bar_start = grid.seconds_after(region.start_seconds, whole, LeadUnit::Bars);
    let beats = grid.musical_span(bar_start, source, LeadUnit::Beats);
    (whole as u32 + 1, (beats * 1000.0).round() / 1000.0 + 1.0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn song_with(extra: Value) -> Song {
        let mut base = json!({
            "id": "s", "title": "T", "artist": null, "key": null, "bpm": 120.0,
            "durationSeconds": 600.0, "tracks": [], "clips": [],
            "sectionMarkers": [],
            "regions": [{"id": "r1", "name": "Uno", "startSeconds": 100.0, "endSeconds": 400.0}]
        });
        if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
            for (k, v) in extra {
                base.insert(k.clone(), v.clone());
            }
        }
        serde_json::from_value(base).unwrap()
    }

    fn marker(id: &str, name: &str, kind: &str, variant: Option<u8>, start: f64) -> Value {
        json!({"id": id, "name": name, "startSeconds": start, "digit": null, "kind": kind, "variant": variant})
    }

    #[test]
    fn bar_positions_follow_the_grid_and_the_view() {
        let song = song_with(json!({}));
        let region = &song.regions[0];
        // 120 bpm, 4/4: a bar is 2 s. Bar 33 = 64 s into the song.
        let at = resolve_position(&song, region, &json!({"bar": 33})).unwrap();
        assert!((at.source - 164.0).abs() < 1e-6, "{at:?}");
        assert!((at.view - 164.0).abs() < 1e-6);
        let half = resolve_position(&song, region, &json!({"bar": 2, "beat": 3})).unwrap();
        assert!((half.source - (100.0 + 2.0 + 1.0)).abs() < 1e-6);
        let (bar, beat) = bar_and_beat(&song, region, 164.0);
        assert_eq!((bar, beat), (33, 1.0));
    }

    // C1: with warp on, bar 33 lands on bar 33 of the VIEW (the timeline the
    // user sees), not of the stored audio.
    #[test]
    fn bar_33_with_warp_lands_on_bar_33_of_the_view() {
        let mut song = song_with(json!({"bpm": 120.0}));
        song.regions[0].warp_enabled = true;
        song.regions[0].warp_source_bpm = Some(100.0);
        let region = song.regions[0].clone();
        let at = resolve_position(&song, &region, &json!({"bar": 33})).unwrap();
        let start_view = region_start(&song, &region).view;
        // The timeline plays at 120 bpm: 32 bars of 2 s after the song start.
        assert!(
            (at.view - (start_view + 64.0)).abs() < 1e-3,
            "view {} expected {}",
            at.view,
            start_view + 64.0
        );
        // And the command's own inverse takes it back to what we stored.
        assert!((source_seconds_at_view(&song, at.view) - at.source).abs() < 1e-3);
    }

    // C6
    #[test]
    fn an_anchor_one_beat_before_crosses_a_tempo_change() {
        let song = song_with(json!({
            "tempoMarkers": [{"id": "t1", "startSeconds": 110.0, "bpm": 60.0}],
            "sectionMarkers": [marker("m1", "Chorus 2", "chorus", Some(2), 110.25)],
        }));
        let region = &song.regions[0];
        let at = resolve_position(&song, region, &json!({"section": "Chorus 2", "offsetBeats": -1})).unwrap();
        // 0.25 beat at 60 bpm, then 0.75 beat at 120 bpm (0.375 s).
        assert!((at.source - 109.625).abs() < 1e-6, "{at:?}");
        let after = resolve_position(&song, region, &json!({"section": "Chorus 2", "offsetBeats": 2})).unwrap();
        assert!((after.source - 112.25).abs() < 1e-6, "{after:?}");
    }

    #[test]
    fn seconds_are_counted_from_the_start_of_the_song() {
        let song = song_with(json!({}));
        let region = &song.regions[0];
        let at = resolve_position(&song, region, &json!({"seconds": 12.5})).unwrap();
        assert!((at.view - 112.5).abs() < 1e-6);
        assert_eq!(resolve_position(&song, region, &json!(3.0)).unwrap().source, 103.0);
    }

    #[test]
    fn bad_positions_say_what_is_wrong() {
        let song = song_with(json!({}));
        let region = &song.regions[0];
        for bad in [
            json!({"bar": 0}),
            json!({"bar": 1.5}),
            json!({"bar": 500}),
            json!({"bar": 2, "beat": 0}),
            json!({"seconds": -1}),
            json!({"section": "Coro 9"}),
            json!({"section": "Chorus", "offsetBeats": "x"}),
            json!("nope"),
            json!({}),
        ] {
            assert!(resolve_position(&song, region, &bad).is_err(), "{bad}");
        }
    }
}
