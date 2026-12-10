//! Lyrics and chords for the assistant (plan mcp-server, step 07). The chart
//! logic is NOT here: parsing, section edits, transposition and matching run
//! in TypeScript (`packages/shared/src/charts`) through `bridge.rs`. This
//! file builds what is sent there and turns the answers into the one command
//! that saves a chart, `set_song_region_chart`, so every tool is one undo
//! step and nothing is written but through the editor's own path.

use libretracks_core::model::{LyricsLink, LyricsSoftware, Song, SongRegion};
use libretracks_core::SongChart;
use libretracks_mcp::ToolResult;
use serde_json::{json, Value};

use super::plans::{Plan, Planned, Step};
use super::resolve::{markers_of, resolve_section, resolve_song};

/// Returned chart text above this is cut for the model (it can ask by part).
pub const TEXT_PREVIEW_CHARS: usize = 24_000;

fn fail<T>(message: impl Into<String>) -> Result<T, ToolResult> {
    Err(ToolResult::error(message))
}

pub fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolResult> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolResult::error(format!("Missing required text argument '{key}'")))
}

pub fn song_of<'a>(song: &'a Song, args: &Value) -> Result<&'a SongRegion, ToolResult> {
    resolve_song(song, text(args, "song")?).map_err(|e| ToolResult::error(e.message()))
}

/// The chart and the song's section marks, as the TypeScript side reads them.
pub fn chart_input(song: &Song, region: &SongRegion, extra: Value) -> Value {
    let markers: Vec<Value> = markers_of(song, region)
        .iter()
        .filter_map(|m| serde_json::to_value(m).ok())
        .collect();
    let mut input = json!({
        "chart": region.chart,
        "markers": markers,
        "songKey": region.key,
    });
    if let (Some(base), Some(extra)) = (input.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    input
}

/// Lines as a list or as one text.
pub fn plain_arg(args: &Value, key: &str) -> Result<String, ToolResult> {
    let plain = match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(lines)) => lines
            .iter()
            .map(|l| l.as_str().map(str::to_string).ok_or_else(|| ToolResult::error(format!("'{key}' must hold only text lines"))))
            .collect::<Result<Vec<_>, _>>()?
            .join("\n"),
        _ => return fail(format!("'{key}' must be text or a list of lines")),
    };
    if plain.len() > SongChart::MAX_TEXT_BYTES {
        return fail(format!("'{key}' is too large (max {} KB)", SongChart::MAX_TEXT_BYTES / 1024));
    }
    Ok(plain)
}

/// The command that stores a chart (`None` removes it).
pub fn save_chart(region: &SongRegion, chart: Option<Value>, info: Value) -> Plan {
    Plan {
        steps: vec![Step::Command {
            command: "set_song_region_chart",
            args: json!({"regionId": region.id, "chart": chart}),
        }],
        info,
    }
}

/// A chart written from scratch: links start empty because the new text may
/// have other sections; `fit_chart_to_markers` links them. What the song
/// already says about following the lyrics is kept.
pub fn new_chart(region: &SongRegion, text: &str) -> Value {
    let mut chart = json!({"text": text, "links": []});
    if let Some(current) = &region.chart {
        if let Ok(Value::Object(old)) = serde_json::to_value(current) {
            for key in ["follow"] {
                if let Some(value) = old.get(key) {
                    chart[key] = value.clone();
                }
            }
        }
    }
    chart
}

/// The section a tool names, as the TypeScript side wants it: the mark's id
/// when the song has marks, the label otherwise.
pub fn part_target(song: &Song, region: &SongRegion, name: &str) -> Result<Value, ToolResult> {
    if markers_of(song, region).is_empty() {
        return Ok(json!({"markerId": null, "label": name}));
    }
    let marker = resolve_section(song, region, name).map_err(|e| ToolResult::error(e.message()))?;
    Ok(json!({"markerId": marker.id, "label": marker.name}))
}

pub fn validation_failure(problems: &Value) -> ToolResult {
    ToolResult {
        is_error: true,
        value: json!({
            "error": "Some lines hold chords or brackets that cannot be read. Nothing was saved.",
            "problems": problems,
        }),
    }
}

/// Planning Center only reads data here; signing in is the user's, in the app.
pub fn pco_gate(configured: bool, state: &str) -> Result<(), ToolResult> {
    if !configured {
        return fail("Planning Center is not available in this build of LibreTracks");
    }
    match state {
        "connected" => Ok(()),
        "expired" => fail("The Planning Center session expired. Ask the user to sign in again in LibreTracks (Settings), then retry."),
        _ => fail("Planning Center is not connected. Ask the user to sign in in LibreTracks (Settings); the assistant cannot sign in for them."),
    }
}

/// Link the song to a presentation of a projection program, by name (the
/// program's own id is looked up on this machine later).
pub fn link_lyrics_presentation(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    if args.get("clear").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(Plan {
            steps: vec![Step::Command {
                command: "lyrics_set_region_lyrics",
                args: json!({"regionId": region.id, "lyrics": null}),
            }],
            info: json!({"song": region.name, "lyrics": null}),
        });
    }
    let software_text = text(args, "software")?;
    let software: LyricsSoftware = serde_json::from_value(json!(software_text)).unwrap_or(LyricsSoftware::Unknown);
    if software == LyricsSoftware::Unknown {
        return fail(format!("'{software_text}' is not a known program: proPresenter, freeShow, holyrics or openLp"));
    }
    let name = text(args, "presentation")?;
    let link = LyricsLink {
        software,
        presentation_id: None,
        presentation_name: name.to_string(),
        overrides: Vec::new(),
        slides: Vec::new(),
        start: None,
    };
    let lyrics = crate::lyrics::with_link(region.lyrics.clone(), link);
    Ok(Plan {
        steps: vec![Step::Command {
            command: "lyrics_set_region_lyrics",
            args: json!({"regionId": region.id, "lyrics": lyrics}),
        }],
        info: json!({"song": region.name, "software": software_text, "presentation": name}),
    })
}

#[cfg(test)]
mod tests {
    use super::super::musical::tests::song_with;
    use super::*;

    fn song_with_chart() -> Song {
        let mut song = song_with(json!({"sectionMarkers": [
            {"id": "m1", "name": "Verse 1", "startSeconds": 104.0, "digit": null, "kind": "verse", "variant": 1},
            {"id": "m2", "name": "Chorus", "startSeconds": 120.0, "digit": null, "kind": "chorus"},
        ]}));
        song.regions[0].chart = Some(
            serde_json::from_value(json!({"text": "[Verse 1]\n[C]Hola", "links": [{"markerId": "m1", "section": 0}], "follow": {"focus": 2}}))
                .unwrap(),
        );
        song.regions[0].key = Some("G".into());
        song
    }

    #[test]
    fn the_input_carries_chart_marks_and_key_for_the_typescript_side() {
        let song = song_with_chart();
        let input = chart_input(&song, &song.regions[0], json!({"semitones": 2}));
        assert_eq!(input["chart"]["text"], "[Verse 1]\n[C]Hola");
        assert_eq!(input["markers"].as_array().unwrap().len(), 2);
        assert_eq!(input["markers"][0]["id"], "m1");
        assert_eq!(input["songKey"], "G");
        assert_eq!(input["semitones"], 2);
        let empty = song_with(json!({}));
        assert!(chart_input(&empty, &empty.regions[0], json!({}))["chart"].is_null());
    }

    #[test]
    fn a_part_is_found_by_mark_name_or_by_label_when_there_are_no_marks() {
        let song = song_with_chart();
        let target = part_target(&song, &song.regions[0], "Coro").unwrap();
        assert_eq!(target["markerId"], "m2");
        assert!(part_target(&song, &song.regions[0], "Puente").is_err());
        let bare = song_with(json!({}));
        assert_eq!(part_target(&bare, &bare.regions[0], "Coro").unwrap(), json!({"markerId": null, "label": "Coro"}));
    }

    #[test]
    fn lines_come_as_text_or_a_list_and_are_bounded() {
        assert_eq!(plain_arg(&json!({"lines": ["[C]a", "b"]}), "lines").unwrap(), "[C]a\nb");
        assert_eq!(plain_arg(&json!({"lines": "x"}), "lines").unwrap(), "x");
        assert!(plain_arg(&json!({"lines": [1]}), "lines").is_err());
        assert!(plain_arg(&json!({}), "lines").is_err());
        let huge = "a".repeat(SongChart::MAX_TEXT_BYTES + 1);
        assert!(plain_arg(&json!({"t": huge}), "t").is_err());
    }

    // One undo step: a chart is saved by exactly one command.
    #[test]
    fn saving_is_one_command_and_a_new_chart_keeps_only_the_follow_setting() {
        let song = song_with_chart();
        let region = &song.regions[0];
        let chart = new_chart(region, "[Chorus]\n[G]Nuevo");
        assert_eq!(chart["links"], json!([]));
        assert_eq!(chart["follow"], json!({"focus": 2}));
        let plan = save_chart(region, Some(chart), json!({}));
        assert_eq!(plan.steps.len(), 1);
        match &plan.steps[0] {
            Step::Command { command, args } => {
                assert_eq!(*command, "set_song_region_chart");
                assert_eq!(args["regionId"], "r1");
            }
            _ => panic!("a command"),
        }
    }

    // C6
    #[test]
    fn planning_center_needs_a_signed_in_user_and_says_who_signs_in() {
        assert!(pco_gate(true, "connected").is_ok());
        for (configured, state, needle) in [
            (false, "connected", "not available"),
            (true, "disconnected", "sign in"),
            (true, "expired", "expired"),
        ] {
            let message = pco_gate(configured, state).unwrap_err().value.to_string();
            assert!(message.contains(needle), "{message}");
        }
    }

    #[test]
    fn a_presentation_is_linked_by_name_for_a_known_program_only() {
        let song = song_with(json!({}));
        let plan = link_lyrics_presentation(&song, &json!({"song": "Uno", "software": "freeShow", "presentation": "Way Maker"})).unwrap();
        match &plan.steps[0] {
            Step::Command { command, args } => {
                assert_eq!(*command, "lyrics_set_region_lyrics");
                assert_eq!(args["lyrics"]["links"][0]["presentationName"], "Way Maker");
                assert_eq!(args["lyrics"]["links"][0]["software"], "freeShow");
            }
            _ => panic!("a command"),
        }
        assert!(link_lyrics_presentation(&song, &json!({"song": "Uno", "software": "powerpoint", "presentation": "x"})).is_err());
        let cleared = link_lyrics_presentation(&song, &json!({"song": "Uno", "clear": true})).unwrap();
        assert!(matches!(&cleared.steps[0], Step::Command { args, .. } if args["lyrics"].is_null()));
    }

    #[test]
    fn invalid_lines_come_back_as_data_with_their_numbers() {
        let result = validation_failure(&json!([{"line": 2, "problem": "'Zz9' is not a chord", "text": "[Zz9]hola"}]));
        assert!(result.is_error);
        assert_eq!(result.value["problems"][0]["line"], 2);
    }
}
