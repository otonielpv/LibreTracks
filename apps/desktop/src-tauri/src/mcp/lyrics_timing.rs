//! Manual lyrics programming for the assistant (plan mcp-server, step 07
//! extension): everything the editor lets the user set by hand besides the
//! text itself. Pickup (anacrusa), repeats and line times of a section, how
//! the lyrics follow the song, and the projection program: slide timing per
//! section, recorded slide steps, leads, section targets, chosen slides and
//! the start of the song.
//!
//! Pure: names in, one command out (`set_song_region_chart` or
//! `lyrics_set_region_lyrics`), so every tool is one undo step and nothing is
//! written but through the editor's own path.

use libretracks_core::lead_time::LeadTime;
use libretracks_core::model::{
    chart_link_marker_id, LyricsLink, LyricsSoftware, LyricsStep, OverrideTarget, RegionLyrics, SectionLead,
    SectionOverride, SectionTiming, SlideSelection, SlideTiming, Song, SongRegion, StartTarget, StepMode,
};
use libretracks_core::SongChart;
use libretracks_core::model::ChartLink;
use libretracks_mcp::ToolResult;
use serde_json::{json, Value};

use super::charts::{save_chart, song_of, text};
use super::plans::{Plan, Planned, Step};
use super::resolve::{markers_of, resolve_section};

fn fail<T>(message: impl Into<String>) -> Result<T, ToolResult> {
    Err(ToolResult::error(message))
}

/// `Some(None)` = the key is there with null (clear); `None` = not given.
fn given<'a>(args: &'a Value, key: &str) -> Option<&'a Value> {
    args.get(key)
}

fn save_lyrics(region: &SongRegion, lyrics: RegionLyrics, info: Value) -> Planned {
    Ok(Plan {
        steps: vec![Step::Command {
            command: "lyrics_set_region_lyrics",
            args: json!({"regionId": region.id, "lyrics": lyrics}),
        }],
        info,
    })
}

/// The marker a tool names, by name or position, exactly as the song has it.
fn marker_id_of(song: &Song, region: &SongRegion, section: &str) -> Result<(String, String), ToolResult> {
    if markers_of(song, region).is_empty() {
        return fail("This song has no section marks. Add them first (add_section_mark).");
    }
    let marker = resolve_section(song, region, section).map_err(|e| ToolResult::error(e.message()))?;
    Ok((marker.id.clone(), marker.name.clone()))
}

fn number(value: &Value, what: &str) -> Result<f64, ToolResult> {
    value
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| ToolResult::error(format!("'{what}' must be a finite number")))
}

// ---- chart side: pickup, repeats, line times, follow ----------------------

/// Pickup, repeats and line times of one section of the chart. A key that is
/// missing is left as it was; `null` clears it.
pub fn set_section_timing(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let Some(chart) = region.chart.as_ref().filter(|c| !c.text.trim().is_empty()) else {
        return fail("This song has no chart. Write one first (set_song_chart).");
    };
    let section = text(args, "section")?;
    let (marker_id, marker_name) = marker_id_of(song, region, section)?;
    let base = chart_link_marker_id(&marker_id).to_string();
    let Some(position) = chart.links.iter().position(|l| l.marker_id == base) else {
        return fail(format!(
            "'{marker_name}' is not linked to a section of the chart. Call fit_chart_to_markers with apply: true first."
        ));
    };
    let mut link: ChartLink = chart.links[position].clone();

    if let Some(value) = given(args, "leadBeats") {
        link.lead_beats = if value.is_null() {
            None
        } else {
            let beats = number(value, "leadBeats")?;
            if !(0.0..=ChartLink::MAX_LEAD_BEATS).contains(&beats) {
                return fail(format!("'leadBeats' goes from 0 to {} beats (0 = no pickup)", ChartLink::MAX_LEAD_BEATS));
            }
            (beats > 0.0).then_some(beats)
        };
    }
    if let Some(value) = given(args, "repeat") {
        link.repeat = if value.is_null() {
            None
        } else {
            let times = value.as_u64().filter(|t| (1..=16).contains(t));
            let Some(times) = times else {
                return fail("'repeat' is a whole number from 1 to 16 (1 = sung once)");
            };
            (times >= 2).then_some(times as u32)
        };
    }
    if let Some(value) = given(args, "lineBeats") {
        link.line_beats = if value.is_null() {
            Vec::new()
        } else {
            let Some(list) = value.as_array() else {
                return fail("'lineBeats' is a list of beats (from the mark), one per line");
            };
            let mut beats = Vec::with_capacity(list.len());
            for item in list {
                let beat = number(item, "lineBeats")?;
                if beat < 0.0 {
                    return fail("'lineBeats' cannot hold negative beats");
                }
                beats.push(beat);
            }
            beats
        };
    }

    let mut chart_value = serde_json::to_value(chart).map_err(|e| ToolResult::error(e.to_string()))?;
    let mut links = chart.links.clone();
    links[position] = link.clone();
    chart_value["links"] = serde_json::to_value(&links).map_err(|e| ToolResult::error(e.to_string()))?;
    Ok(save_chart(
        region,
        Some(chart_value),
        json!({
            "song": region.name,
            "section": marker_name,
            "leadBeats": link.lead_beats,
            "repeat": link.repeat,
            "lineBeats": link.line_beats,
        }),
    ))
}

/// What the lyrics highlight while the song plays.
pub fn set_lyrics_follow(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let Some(chart) = region.chart.as_ref() else {
        return fail("This song has no chart. Write one first (set_song_chart).");
    };
    let focus = match args.get("focus") {
        Some(Value::Number(n)) if matches!(n.as_u64(), Some(1..=3)) => json!(n.as_u64()),
        Some(Value::String(s)) if s == "section" || s == "off" => json!(s),
        _ => return fail("'focus' is 1, 2 or 3 (lines kept in view), \"section\" or \"off\""),
    };
    let mut chart_value = serde_json::to_value(chart).map_err(|e| ToolResult::error(e.to_string()))?;
    chart_value["follow"] = json!({"focus": focus});
    Ok(save_chart(region, Some(chart_value), json!({"song": region.name, "focus": focus})))
}

// ---- projection side -------------------------------------------------------

fn lead_arg(value: &Value, what: &str) -> Result<LeadTime, ToolResult> {
    let lead: LeadTime = serde_json::from_value(value.clone()).map_err(|_| {
        ToolResult::error(format!(
            "'{what}' is {{\"unit\":\"beats\"|\"bars\",\"count\":n}} or {{\"unit\":\"seconds\",\"seconds\":n}}"
        ))
    })?;
    let amount = match lead {
        LeadTime::Beats { count } | LeadTime::Bars { count } => count,
        LeadTime::Seconds { seconds } => seconds,
    };
    if !amount.is_finite() || !(0.0..=64.0).contains(&amount) {
        return fail(format!("'{what}' goes from 0 to 64"));
    }
    Ok(lead)
}

/// Song-wide projection settings: on or off, how slides advance by default,
/// and the lead (adelanto) of the song.
pub fn set_projection_settings(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let mut lyrics = region.lyrics.clone().unwrap_or_default();
    if let Some(value) = given(args, "enabled") {
        let Some(enabled) = value.as_bool() else {
            return fail("'enabled' is true or false");
        };
        lyrics.enabled = enabled;
    }
    if let Some(value) = given(args, "stepMode") {
        lyrics.step_mode = match value.as_str() {
            Some("auto") => StepMode::Auto,
            Some("manual") => StepMode::Manual,
            Some("off") => StepMode::Off,
            _ => return fail("'stepMode' is auto, manual or off"),
        };
    }
    if let Some(value) = given(args, "lead") {
        lyrics.lead = if value.is_null() { None } else { Some(lead_arg(value, "lead")?) };
    }
    save_lyrics(
        region,
        lyrics.clone(),
        json!({"song": region.name, "enabled": lyrics.enabled, "stepMode": lyrics.step_mode, "lead": lyrics.lead}),
    )
}

fn timing_arg(value: &Value) -> Result<SlideTiming, ToolResult> {
    let timing: SlideTiming = serde_json::from_value(value.clone()).map_err(|_| {
        ToolResult::error("'timing' is {\"type\":\"auto\"|\"recorded\"|\"firstOnly\"} or {\"type\":\"everyBars\",\"bars\":n}")
    })?;
    if matches!(timing, SlideTiming::EveryBars { bars } if !(1..=64).contains(&bars)) {
        return fail("'bars' goes from 1 to 64");
    }
    Ok(timing)
}

/// How one section of the projection moves: slide timing, its own lead and
/// the recorded slide changes. Missing key = untouched, null = back to the
/// song's default.
pub fn set_section_projection(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let section = text(args, "section")?;
    let (marker_id, marker_name) = marker_id_of(song, region, section)?;
    let mut lyrics = region.lyrics.clone().unwrap_or_default();

    if let Some(value) = given(args, "timing") {
        lyrics.sections.retain(|s| s.marker_id != marker_id);
        if !value.is_null() {
            lyrics.sections.push(SectionTiming { marker_id: marker_id.clone(), timing: timing_arg(value)? });
        }
    }
    if let Some(value) = given(args, "lead") {
        lyrics.leads.retain(|l| l.marker_id != marker_id);
        if !value.is_null() {
            lyrics.leads.push(SectionLead { marker_id: marker_id.clone(), lead: lead_arg(value, "lead")? });
        }
    }
    if let Some(value) = given(args, "steps") {
        lyrics.steps.retain(|s| s.marker_id != marker_id);
        if !value.is_null() {
            let Some(list) = value.as_array() else {
                return fail("'steps' is a list of beats from the start of the section where the slide changes");
            };
            let mut beats = Vec::with_capacity(list.len());
            for item in list {
                let beat = number(item, "steps")?;
                if beat < 0.0 {
                    return fail("'steps' cannot hold negative beats");
                }
                beats.push(beat);
            }
            beats.sort_by(|a, b| a.total_cmp(b));
            lyrics.steps.extend(beats.into_iter().map(|offset_beats| LyricsStep { marker_id: marker_id.clone(), offset_beats }));
        }
    }
    save_lyrics(
        region,
        lyrics.clone(),
        json!({
            "song": region.name,
            "section": marker_name,
            "markerId": marker_id,
            "timing": lyrics.sections.iter().find(|s| s.marker_id == marker_id).map(|s| s.timing),
            "lead": lyrics.leads.iter().find(|l| l.marker_id == marker_id).map(|l| l.lead),
            "steps": lyrics.steps.iter().filter(|s| s.marker_id == marker_id).map(|s| s.offset_beats).collect::<Vec<_>>(),
        }),
    )
}

fn software_arg(args: &Value) -> Result<LyricsSoftware, ToolResult> {
    let name = text(args, "software")?;
    let software: LyricsSoftware = serde_json::from_value(json!(name)).unwrap_or(LyricsSoftware::Unknown);
    if software == LyricsSoftware::Unknown {
        return fail(format!("'{name}' is not a known program: proPresenter, freeShow, holyrics or openLp"));
    }
    Ok(software)
}

fn target_arg(value: &Value) -> Result<OverrideTarget, ToolResult> {
    let target: OverrideTarget = serde_json::from_value(value.clone()).map_err(|_| {
        ToolResult::error("'target' is {\"type\":\"group\",\"label\":\"Coro\"}, {\"type\":\"clear\"}, {\"type\":\"clearText\"} or {\"type\":\"skip\"}")
    })?;
    if matches!(&target, OverrideTarget::Group { label } if label.trim().is_empty()) {
        return fail("a group target needs its label");
    }
    Ok(target)
}

fn start_arg(value: &Value) -> Result<StartTarget, ToolResult> {
    serde_json::from_value(value.clone()).map_err(|_| {
        ToolResult::error("'start' is {\"type\":\"clear\"}, {\"type\":\"clearText\"} or {\"type\":\"slide\",\"index\":n}")
    })
}

/// What one projection program shows: the group of a section (`target`), the
/// slides chosen for it (`slides`) and what is on screen at the start of the
/// song (`start`). The song must be linked to the program already.
pub fn set_projection_link(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let software = software_arg(args)?;
    let mut lyrics = region.lyrics.clone().unwrap_or_default();
    let Some(link) = lyrics.link_for_mut(software) else {
        return fail("This song is not linked to that program. Call link_lyrics_presentation first.");
    };
    let mut section_info = Value::Null;

    if given(args, "target").is_some() || given(args, "slides").is_some() {
        let section = text(args, "section")?;
        let (marker_id, marker_name) = marker_id_of(song, region, section)?;
        section_info = json!(marker_name);
        if let Some(value) = given(args, "target") {
            link.overrides.retain(|o| o.marker_id != marker_id);
            if !value.is_null() {
                link.overrides.push(SectionOverride { marker_id: marker_id.clone(), target: target_arg(value)? });
            }
        }
        if let Some(value) = given(args, "slides") {
            link.slides.retain(|s| s.marker_id != marker_id);
            if !value.is_null() {
                let indexes: Option<Vec<u32>> = value
                    .as_array()
                    .map(|list| list.iter().map(|i| i.as_u64().and_then(|n| u32::try_from(n).ok())).collect::<Option<Vec<_>>>())
                    .unwrap_or(None);
                match indexes {
                    Some(indexes) if !indexes.is_empty() => link.slides.push(SlideSelection { marker_id: marker_id.clone(), indexes }),
                    _ => return fail("'slides' is a non-empty list of slide numbers of the presentation (null = the section's group)"),
                }
            }
        }
    }
    if let Some(value) = given(args, "start") {
        link.start = if value.is_null() { None } else { Some(start_arg(value)?) };
    }
    if section_info.is_null() && given(args, "start").is_none() {
        return fail("Give 'start', or a 'section' with 'target' and/or 'slides'");
    }
    let info = json!({
        "song": region.name,
        "software": args["software"],
        "section": section_info,
        "overrides": link.overrides.len(),
        "slides": link.slides.len(),
        "start": link.start,
    });
    save_lyrics(region, lyrics, info)
}

// ---- reading ---------------------------------------------------------------

/// Everything set by hand, as data: per section pickup, repeats and line
/// times; how the lyrics follow; and the whole projection state. Lets the
/// model see what it is changing.
pub fn get_lyrics_settings(song: &Song, args: &Value) -> Result<Value, ToolResult> {
    let region = song_of(song, args)?;
    let markers = markers_of(song, region);
    let name_of = |id: &str| {
        markers
            .iter()
            .find(|m| m.id == id || chart_link_marker_id(&m.id) == id)
            .map_or_else(|| id.to_string(), |m| m.name.clone())
    };
    let chart: Option<&SongChart> = region.chart.as_ref();
    let sections: Vec<Value> = chart
        .map(|c| {
            c.links
                .iter()
                .map(|l| {
                    json!({
                        "section": name_of(&l.marker_id),
                        "chartSection": l.section,
                        "leadBeats": l.lead_beats,
                        "repeat": l.repeat,
                        "lineBeats": l.line_beats,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let lyrics = region.lyrics.as_ref().map(|l| {
        json!({
            "enabled": l.enabled,
            "stepMode": l.step_mode,
            "lead": l.lead,
            "sections": l.sections.iter().map(|s| json!({"section": name_of(&s.marker_id), "markerId": s.marker_id, "timing": s.timing})).collect::<Vec<_>>(),
            "leads": l.leads.iter().map(|s| json!({"section": name_of(&s.marker_id), "markerId": s.marker_id, "lead": s.lead})).collect::<Vec<_>>(),
            "steps": l.steps.iter().map(|s| json!({"section": name_of(&s.marker_id), "markerId": s.marker_id, "offsetBeats": s.offset_beats})).collect::<Vec<_>>(),
            "links": l.links.iter().map(|k| json!({
                "software": k.software,
                "presentation": k.presentation_name,
                "overrides": k.overrides.iter().map(|o| json!({"section": name_of(&o.marker_id), "target": o.target})).collect::<Vec<_>>(),
                "slides": k.slides.iter().map(|s| json!({"section": name_of(&s.marker_id), "indexes": s.indexes})).collect::<Vec<_>>(),
                "start": k.start,
            })).collect::<Vec<_>>(),
        })
    });
    Ok(json!({
        "song": region.name,
        "hasChart": chart.is_some(),
        "follow": chart.and_then(|c| c.follow).map(|f| serde_json::to_value(f).unwrap_or(Value::Null)),
        "chartSections": sections,
        "projection": lyrics,
    }))
}

/// Used by the dispatcher to know which names this module answers.
pub const NAMES: &[&str] = &[
    "get_lyrics_settings",
    "set_section_timing",
    "set_lyrics_follow",
    "set_projection_settings",
    "set_section_projection",
    "set_projection_link",
];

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
            serde_json::from_value(json!({"text": "[Verse 1]\n[C]Hola\n[Chorus]\n[G]Coro", "links": [
                {"markerId": "m1", "section": 0}, {"markerId": "m2", "section": 1}]}))
            .unwrap(),
        );
        song.regions[0].lyrics = Some(RegionLyrics {
            links: vec![LyricsLink {
                software: LyricsSoftware::FreeShow,
                presentation_id: None,
                presentation_name: "Way Maker".into(),
                overrides: vec![],
                slides: vec![],
                start: None,
            }],
            ..Default::default()
        });
        song
    }

    fn command(plan: &Plan) -> (&'static str, &Value) {
        assert_eq!(plan.steps.len(), 1, "one command = one undo step");
        match &plan.steps[0] {
            Step::Command { command, args } => (command, args),
            _ => panic!("a command"),
        }
    }

    #[test]
    fn pickup_repeat_and_line_times_go_into_the_link_of_that_section_only() {
        let song = song_with_chart();
        let plan = set_section_timing(
            &song,
            &json!({"song": "Uno", "section": "Coro", "leadBeats": 2, "repeat": 2, "lineBeats": [0, 4, 8]}),
        )
        .unwrap();
        let (name, args) = command(&plan);
        assert_eq!(name, "set_song_region_chart");
        let links = args["chart"]["links"].as_array().unwrap();
        assert_eq!(links[0], json!({"markerId": "m1", "section": 0}));
        assert_eq!(links[1]["leadBeats"], 2.0);
        assert_eq!(links[1]["repeat"], 2);
        assert_eq!(links[1]["lineBeats"], json!([0.0, 4.0, 8.0]));
        assert_eq!(args["chart"]["text"], "[Verse 1]\n[C]Hola\n[Chorus]\n[G]Coro");
    }

    #[test]
    fn timing_values_out_of_range_or_unlinked_sections_are_refused() {
        let song = song_with_chart();
        for bad in [json!({"leadBeats": 17}), json!({"leadBeats": -1}), json!({"repeat": 17}), json!({"repeat": 0}), json!({"lineBeats": [-1]})] {
            let mut args = json!({"song": "Uno", "section": "Coro"});
            args.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
            assert!(set_section_timing(&song, &args).is_err(), "{args}");
        }
        let mut unlinked = song_with_chart();
        unlinked.regions[0].chart.as_mut().unwrap().links.clear();
        let error = set_section_timing(&unlinked, &json!({"song": "Uno", "section": "Coro", "repeat": 2})).unwrap_err();
        assert!(error.value.to_string().contains("fit_chart_to_markers"));
    }

    #[test]
    fn null_clears_and_zero_or_one_mean_none() {
        let mut song = song_with_chart();
        song.regions[0].chart.as_mut().unwrap().links[1].lead_beats = Some(2.0);
        song.regions[0].chart.as_mut().unwrap().links[1].repeat = Some(3);
        let plan = set_section_timing(&song, &json!({"song": "Uno", "section": "Coro", "leadBeats": null, "repeat": 1})).unwrap();
        let (_, args) = command(&plan);
        assert!(args["chart"]["links"][1].get("leadBeats").is_none());
        assert!(args["chart"]["links"][1].get("repeat").is_none());
    }

    #[test]
    fn follow_accepts_lines_section_or_off() {
        let song = song_with_chart();
        for good in [json!(1), json!(3), json!("section"), json!("off")] {
            let plan = set_lyrics_follow(&song, &json!({"song": "Uno", "focus": good})).unwrap();
            assert_eq!(command(&plan).1["chart"]["follow"]["focus"], good);
        }
        for bad in [json!(0), json!(4), json!("all")] {
            assert!(set_lyrics_follow(&song, &json!({"song": "Uno", "focus": bad})).is_err());
        }
    }

    #[test]
    fn projection_settings_change_only_what_is_given() {
        let song = song_with_chart();
        let plan = set_projection_settings(
            &song,
            &json!({"song": "Uno", "enabled": false, "stepMode": "manual", "lead": {"unit": "beats", "count": 4}}),
        )
        .unwrap();
        let (name, args) = command(&plan);
        assert_eq!(name, "lyrics_set_region_lyrics");
        assert_eq!(args["lyrics"]["enabled"], false);
        assert_eq!(args["lyrics"]["stepMode"], "manual");
        assert_eq!(args["lyrics"]["lead"], json!({"unit": "beats", "count": 4.0}));
        assert_eq!(args["lyrics"]["links"][0]["presentationName"], "Way Maker");
        assert!(set_projection_settings(&song, &json!({"song": "Uno", "stepMode": "later"})).is_err());
        assert!(set_projection_settings(&song, &json!({"song": "Uno", "lead": {"unit": "beats", "count": 999}})).is_err());
    }

    #[test]
    fn a_section_gets_its_own_timing_lead_and_recorded_steps() {
        let song = song_with_chart();
        let plan = set_section_projection(
            &song,
            &json!({"song": "Uno", "section": "Coro",
                "timing": {"type": "everyBars", "bars": 2},
                "lead": {"unit": "bars", "count": 1},
                "steps": [8, 4]}),
        )
        .unwrap();
        let lyrics = &command(&plan).1["lyrics"];
        assert_eq!(lyrics["sections"][0], json!({"markerId": "m2", "timing": {"type": "everyBars", "bars": 2}}));
        assert_eq!(lyrics["leads"][0]["markerId"], "m2");
        assert_eq!(lyrics["steps"][0]["offsetBeats"], 4.0, "steps are kept in order");
        assert_eq!(lyrics["steps"][1]["offsetBeats"], 8.0);
        assert!(set_section_projection(&song, &json!({"song": "Uno", "section": "Coro", "timing": {"type": "everyBars", "bars": 0}})).is_err());
        assert!(set_section_projection(&song, &json!({"song": "Uno", "section": "Puente", "timing": null})).is_err());
    }

    #[test]
    fn null_takes_a_section_back_to_the_song_default() {
        let mut song = song_with_chart();
        let lyrics = song.regions[0].lyrics.as_mut().unwrap();
        lyrics.sections.push(SectionTiming { marker_id: "m2".into(), timing: SlideTiming::FirstOnly });
        lyrics.steps.push(LyricsStep { marker_id: "m2".into(), offset_beats: 4.0 });
        lyrics.steps.push(LyricsStep { marker_id: "m1".into(), offset_beats: 2.0 });
        let plan = set_section_projection(&song, &json!({"song": "Uno", "section": "Coro", "timing": null, "steps": null})).unwrap();
        let lyrics = &command(&plan).1["lyrics"];
        assert!(lyrics.get("sections").is_none());
        assert_eq!(lyrics["steps"].as_array().unwrap().len(), 1, "other sections keep their steps");
    }

    #[test]
    fn link_targets_slides_and_start_need_an_existing_link() {
        let song = song_with_chart();
        let plan = set_projection_link(
            &song,
            &json!({"song": "Uno", "software": "freeShow", "section": "Coro",
                "target": {"type": "group", "label": "Chorus"}, "slides": [3, 4],
                "start": {"type": "slide", "index": 0}}),
        )
        .unwrap();
        let link = &command(&plan).1["lyrics"]["links"][0];
        assert_eq!(link["overrides"][0], json!({"markerId": "m2", "target": {"type": "group", "label": "Chorus"}}));
        assert_eq!(link["slides"][0], json!({"markerId": "m2", "indexes": [3, 4]}));
        assert_eq!(link["start"], json!({"type": "slide", "index": 0}));

        let unlinked = set_projection_link(&song, &json!({"song": "Uno", "software": "holyrics", "start": {"type": "clear"}})).unwrap_err();
        assert!(unlinked.value.to_string().contains("link_lyrics_presentation"));
        assert!(set_projection_link(&song, &json!({"song": "Uno", "software": "freeShow"})).is_err());
        assert!(set_projection_link(&song, &json!({"song": "Uno", "software": "freeShow", "section": "Coro", "slides": []})).is_err());
        assert!(set_projection_link(&song, &json!({"song": "Uno", "software": "freeShow", "section": "Coro", "target": {"type": "group", "label": " "}})).is_err());
    }

    #[test]
    fn the_settings_are_read_back_by_section_name() {
        let mut song = song_with_chart();
        song.regions[0].chart.as_mut().unwrap().links[1].lead_beats = Some(2.0);
        song.regions[0].lyrics.as_mut().unwrap().sections.push(SectionTiming { marker_id: "m2".into(), timing: SlideTiming::Recorded });
        let report = get_lyrics_settings(&song, &json!({"song": "Uno"})).unwrap();
        assert_eq!(report["chartSections"][1]["section"], "Chorus");
        assert_eq!(report["chartSections"][1]["leadBeats"], 2.0);
        assert_eq!(report["projection"]["sections"][0]["timing"], json!({"type": "recorded"}));
        assert_eq!(report["projection"]["links"][0]["presentation"], "Way Maker");
    }
}
