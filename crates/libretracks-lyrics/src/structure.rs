//! What a presentation looks like, whatever program it comes from (D8): its
//! groups in presentation order, how many slides each has and where each
//! appearance starts in the program's own slide index. Each program's JSON is
//! read here; the plan only sees [`LyricsStructure`].

use libretracks_core::lyrics_match::GroupCandidate;
use libretracks_core::section_vocab::{canonical_section, normalize_title, SectionId};
use serde::Serialize;
use serde_json::Value;

use crate::LyricsError;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureEntry {
    pub group_label: String,
    /// Other names of the group (Holyrics' slide description aliases).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(skip)]
    pub canonical: Option<SectionId>,
    pub slide_count: u32,
    /// The program's own slide this appearance shows (FreeShow slide id,
    /// Holyrics slide number): a layout that repeats a slide in a row points
    /// at the same one.
    #[serde(skip)]
    pub source: Option<String>,
    /// Index of this appearance's first slide in the program's own numbering
    /// (FreeShow: 1-based layout position; Holyrics: 0-based position in the
    /// order; ProPresenter: 0-based slide of the flattened groups).
    pub first_index: u32,
}

/// One slide as the program numbers it, for the section editor.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideInfo {
    /// The program's own index (same numbering as `first_index`).
    pub index: u32,
    /// The group it belongs to, without part numbers.
    pub group_label: String,
    /// Its text, lines joined with a newline ("" when it has none).
    pub text: String,
    /// The slide the program adds with the song's title (Holyrics).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub title: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsStructure {
    pub presentation_id: String,
    pub title: String,
    /// One per appearance of a group, in presentation order.
    pub entries: Vec<StructureEntry>,
    /// Every slide in presentation order, unmerged.
    pub slides: Vec<SlideInfo>,
}

impl LyricsStructure {
    /// The distinct groups, in order of first appearance, for matching.
    pub fn group_candidates(&self) -> Vec<GroupCandidate> {
        let mut seen: Vec<&str> = Vec::new();
        let mut candidates = Vec::new();
        for entry in &self.entries {
            if seen.contains(&entry.group_label.as_str()) {
                continue;
            }
            seen.push(&entry.group_label);
            candidates.push(GroupCandidate {
                label: entry.group_label.clone(),
                aliases: entry.aliases.clone(),
                canonical: entry.canonical,
            });
        }
        candidates
    }

    pub fn has_slide(&self, index: u32) -> bool {
        self.slides.iter().any(|slide| slide.index == index)
    }

    /// The first slide when it is a title slide, not a song section: what an
    /// automatic song start shows. A title slide is the program's own
    /// (Holyrics), one named like "Título", or one with no group whose text
    /// is the song's name (or nothing): what people put first by hand.
    pub fn title_slide(&self) -> Option<&SlideInfo> {
        self.slides.first().filter(|slide| {
            slide.title
                || is_title_label(&slide.group_label)
                || (slide.group_label.trim().is_empty()
                    && (slide.text.trim().is_empty()
                        || normalize_title(&slide.text) == normalize_title(&self.title)))
        })
    }

    /// The `occurrence`-th appearance of a group (0 = first); the first one
    /// when the presentation has fewer (the text is the same).
    pub fn appearance(&self, label: &str, occurrence: u32) -> Option<&StructureEntry> {
        let mut appearances = self
            .entries
            .iter()
            .filter(|entry| entry.group_label == label);
        let first = appearances.clone().next()?;
        Some(appearances.nth(occurrence as usize).unwrap_or(first))
    }

    /// How many times a group appears.
    pub fn appearances(&self, label: &str) -> u32 {
        self.entries.iter().filter(|entry| entry.group_label == label).count() as u32
    }
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// A slide's text, line by line, without blank lines or HTML-ish breaks.
fn slide_text(text: &str) -> String {
    text.replace("<br>", "\n")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A group that names the song rather than a part of it.
pub fn is_title_label(label: &str) -> bool {
    let folded: String = label
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            other => other,
        })
        .collect();
    matches!(
        folded.as_str(),
        "title" | "titulo" | "titre" | "titel" | "titolo" | "portada" | "cover" | "nombre" | "song title"
    )
}

/// FreeShow slide text: `items[].lines[].text[].value`, one line each.
fn freeshow_text(slide: &Value) -> String {
    let mut lines = Vec::new();
    for item in slide.get("items").and_then(Value::as_array).into_iter().flatten() {
        for line in item.get("lines").and_then(Value::as_array).into_iter().flatten() {
            let joined: String = line
                .get("text")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|part| part.get("value").and_then(Value::as_str))
                .collect();
            lines.push(joined);
        }
    }
    slide_text(&lines.join("\n"))
}

fn unexpected(what: &str) -> LyricsError {
    LyricsError::unexpected(format!("respuesta inesperada: {what}"))
}

/// ProPresenter `GET /v1/presentation/{uuid}`: groups flattened in their
/// order (the spec lists no arrangements; the group trigger does not need
/// them).
pub fn parse_propresenter(json: &Value) -> Result<LyricsStructure, LyricsError> {
    let presentation = json.get("presentation").unwrap_or(json);
    let id = presentation.get("id").unwrap_or(&Value::Null);
    let presentation_id = id
        .get("uuid")
        .and_then(text)
        .ok_or_else(|| unexpected("presentación sin uuid"))?;
    let title = id.get("name").and_then(text).unwrap_or_default();
    let groups = presentation
        .get("groups")
        .and_then(Value::as_array)
        .ok_or_else(|| unexpected("presentación sin grupos"))?;
    let mut entries = Vec::new();
    let mut slide_list = Vec::new();
    let mut index = 0u32;
    for group in groups {
        let label = group.get("name").and_then(text).unwrap_or_default();
        let group_slides = group.get("slides").and_then(Value::as_array);
        let slides = group_slides.map_or(0, |slides| slides.len() as u32);
        for k in 0..slides.max(1) {
            let body = group_slides
                .and_then(|slides| slides.get(k as usize))
                .and_then(|slide| slide.get("text"))
                .and_then(text)
                .unwrap_or_default();
            slide_list.push(SlideInfo {
                index: index + k,
                group_label: base_label(&label).to_string(),
                text: slide_text(&body),
                title: false,
            });
        }
        entries.push(StructureEntry {
            canonical: canonical_section(base_label(&label)),
            group_label: label,
            aliases: Vec::new(),
            source: None,
            slide_count: slides.max(1),
            first_index: index,
        });
        index += slides.max(1);
    }
    Ok(LyricsStructure {
        presentation_id,
        title,
        entries: merge_consecutive(entries),
        slides: slide_list,
    })
}

/// FreeShow: `get_show_layout` (the active layout expanded, one entry per
/// slide, `parent` starts a group) plus `get_show` (each slide's `group` and
/// `globalGroup`). The section is matched on `globalGroup`, not on the label
/// the user may have translated.
pub fn parse_freeshow(
    show_id: &str,
    show: &Value,
    layout: &Value,
) -> Result<LyricsStructure, LyricsError> {
    let show = show.get("data").unwrap_or(show);
    let layout = layout.get("data").unwrap_or(layout);
    let title = show.get("name").and_then(text).unwrap_or_default();
    let slides = show.get("slides").cloned().unwrap_or(Value::Null);
    let rows = layout
        .as_array()
        .ok_or_else(|| unexpected("disposición de FreeShow sin filas"))?;
    let mut entries: Vec<StructureEntry> = Vec::new();
    let mut slide_list: Vec<SlideInfo> = Vec::new();
    for (position, row) in rows.iter().enumerate() {
        let kind = row.get("type").and_then(Value::as_str).unwrap_or("parent");
        // `index_select_slide` counts the expanded layout from 1 (FreeShow
        // subtracts 1). The row's own `index` field is NOT that: a real
        // FreeShow sends it 0-based, and sending it as is made the first
        // slide "-1" (seen 2026-11-20). The position in the list is.
        let index = position as u32 + 1;
        let slide_id = row.get("id").and_then(text).unwrap_or_default();
        let slide = slides.get(&slide_id).unwrap_or(&Value::Null);
        if kind == "child" {
            if let Some(last) = entries.last_mut() {
                last.slide_count += 1;
                slide_list.push(SlideInfo {
                    index,
                    group_label: base_label(&last.group_label).to_string(),
                    text: freeshow_text(slide),
                    title: false,
                });
                continue;
            }
        }
        let data = row.get("data").unwrap_or(&Value::Null);
        let label = slide
            .get("group")
            .or_else(|| data.get("group"))
            .and_then(text)
            .unwrap_or_default();
        let global = slide
            .get("globalGroup")
            .or_else(|| data.get("globalGroup"))
            .and_then(text);
        let canonical = global
            .as_deref()
            .and_then(canonical_section)
            .or_else(|| canonical_section(base_label(&label)));
        slide_list.push(SlideInfo {
            index,
            group_label: base_label(&label).to_string(),
            text: freeshow_text(slide),
            title: false,
        });
        entries.push(StructureEntry {
            group_label: label,
            aliases: global.into_iter().collect(),
            canonical,
            source: Some(slide_id.clone()),
            slide_count: 1,
            first_index: index,
        });
    }
    Ok(LyricsStructure {
        presentation_id: show_id.to_string(),
        title,
        entries: merge_consecutive(entries),
        slides: slide_list,
    })
}

/// OpenLP `GET /api/v2/controller/live-items`: the live service item with
/// every slide in the order it projects them (a song's verse order already
/// expanded). Each slide's `tag` is its verse ("V1", "C1", "B1"…); items
/// with no verses (custom slides) number them instead. `controller/show`
/// takes the 0-based position in that list.
pub fn parse_openlp(item: &Value) -> Result<LyricsStructure, LyricsError> {
    let presentation_id = item
        .get("id")
        .and_then(text)
        .ok_or_else(|| unexpected("ítem de OpenLP sin id"))?;
    let title = item.get("title").and_then(text).unwrap_or_default();
    let slides = item
        .get("slides")
        .and_then(Value::as_array)
        .ok_or_else(|| unexpected("ítem de OpenLP sin diapositivas"))?;
    let mut entries = Vec::with_capacity(slides.len());
    let mut slide_list = Vec::with_capacity(slides.len());
    for (position, slide) in slides.iter().enumerate() {
        let index = position as u32;
        // A number is OpenLP counting slides, not naming a verse.
        let label = match slide.get("tag") {
            Some(Value::String(tag)) => tag.trim().to_string(),
            _ => String::new(),
        };
        let body = slide
            .get("text")
            .and_then(text)
            .unwrap_or_default();
        slide_list.push(SlideInfo {
            index,
            group_label: base_label(&label).to_string(),
            text: slide_text(&body),
            title: false,
        });
        entries.push(StructureEntry {
            canonical: openlp_canonical(&label),
            group_label: label,
            aliases: Vec::new(),
            source: None,
            slide_count: 1,
            first_index: index,
        });
    }
    Ok(LyricsStructure {
        presentation_id,
        title,
        entries: merge_consecutive(entries),
        slides: slide_list,
    })
}

/// OpenLP's verse letters: V, C, B, P (pre-chorus), I, E as everywhere,
/// but "O" is "Other", not an outro.
fn openlp_canonical(tag: &str) -> Option<SectionId> {
    let letters = tag.trim_end_matches(|c: char| c.is_ascii_digit());
    if letters.eq_ignore_ascii_case("o") {
        return None;
    }
    canonical_section(tag)
}

/// LibreTracks' own numbering of a Holyrics song: the title slide is 0 and
/// the lyrics start at 1, whether or not Holyrics shows a title slide. The
/// client turns it into Holyrics' real index when sending, so plans never
/// depend on that setting.
pub const HOLYRICS_TITLE_INDEX: u32 = 0;
pub const HOLYRICS_FIRST_LYRIC: u32 = 1;

/// A Holyrics slide's text without chords: `styled_text` is the text as
/// projected; `text` carries chord lines (`//   F`).
fn holyrics_text(slide: &Value) -> String {
    let styled = slide.get("styled_text").and_then(text).unwrap_or_default();
    if !styled.trim().is_empty() {
        return slide_text(&styled);
    }
    let raw = slide.get("text").and_then(text).unwrap_or_default();
    let without_chords: Vec<&str> = raw
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect();
    slide_text(&without_chords.join("\n"))
}

/// Holyrics `GetLyrics` (+ `GetSlideDescriptions` for the user's names and
/// aliases): slides in `order` (1-based slide numbers; all of them in a row
/// when absent), consecutive slides with the same description form a group.
pub fn parse_holyrics(
    lyrics: &Value,
    descriptions: Option<&Value>,
) -> Result<LyricsStructure, LyricsError> {
    let lyrics = lyrics.get("data").unwrap_or(lyrics);
    let presentation_id = lyrics
        .get("id")
        .and_then(text)
        .ok_or_else(|| unexpected("canción de Holyrics sin id"))?;
    let title = lyrics.get("title").and_then(text).unwrap_or_default();
    let slides = lyrics
        .get("slides")
        .and_then(Value::as_array)
        .ok_or_else(|| unexpected("canción de Holyrics sin diapositivas"))?;
    let order: Vec<usize> = lyrics
        .get("order")
        .and_then(Value::as_str)
        .map(|order| {
            order
                .split(',')
                .filter_map(|number| number.trim().parse::<usize>().ok())
                .filter(|number| *number >= 1 && *number <= slides.len())
                .map(|number| number - 1)
                .collect()
        })
        .filter(|order: &Vec<usize>| !order.is_empty())
        .unwrap_or_else(|| (0..slides.len()).collect());
    let description_list: Vec<Value> = descriptions
        .map(|value| value.get("data").unwrap_or(value))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let aliases_of = |label: &str| -> Vec<String> {
        description_list
            .iter()
            .find(|entry| entry.get("name").and_then(Value::as_str) == Some(label))
            .map(|entry| {
                let mut names: Vec<String> = entry
                    .get("aliases")
                    .and_then(Value::as_array)
                    .map(|aliases| aliases.iter().filter_map(text).collect())
                    .unwrap_or_default();
                names.extend(entry.get("tag").and_then(text));
                names
            })
            .unwrap_or_default()
    };
    let mut entries: Vec<StructureEntry> = Vec::new();
    let mut slide_list: Vec<SlideInfo> = Vec::new();
    let mut previous_slide: Option<usize> = None;
    for (position, slide_index) in order.iter().enumerate() {
        let label = slides[*slide_index]
            .get("slide_description")
            .and_then(text)
            .unwrap_or_default();
        let index = position as u32 + HOLYRICS_FIRST_LYRIC;
        slide_list.push(SlideInfo {
            index,
            group_label: base_label(&label).to_string(),
            text: holyrics_text(&slides[*slide_index]),
            title: false,
        });
        let continues = entries.last().is_some_and(|last| {
            last.group_label == label
                && !label.is_empty()
                && previous_slide.is_some_and(|previous| previous + 1 == *slide_index)
        });
        previous_slide = Some(*slide_index);
        if continues {
            entries.last_mut().expect("checked").slide_count += 1;
            continue;
        }
        let aliases = aliases_of(&label);
        let canonical = canonical_section(base_label(&label))
            .or_else(|| aliases.iter().find_map(|alias| canonical_section(alias)));
        entries.push(StructureEntry {
            group_label: label,
            aliases,
            canonical,
            source: Some(slide_index.to_string()),
            slide_count: 1,
            first_index: index,
        });
    }
    // The title slide Holyrics shows before the lyrics. Whether it is there
    // depends on a Holyrics setting no API reads; the client drops it from
    // the list once it has seen it is not (see `clients::holyrics`).
    slide_list.insert(
        0,
        SlideInfo {
            index: HOLYRICS_TITLE_INDEX,
            group_label: String::new(),
            text: title.clone(),
            title: true,
        },
    );
    Ok(LyricsStructure {
        presentation_id,
        title,
        entries: merge_consecutive(entries),
        slides: slide_list,
    })
}

/// The group a label belongs to, without a part number some programs add
/// when a group repeats: FreeShow shows "Coro 1 1", "Coro 1 2" for "Coro 1"
/// twice in a row, others write "Chorus 1 (2)". A single number stays
/// ("Coro 2" is the second chorus, not a part).
pub fn base_label(label: &str) -> &str {
    let trimmed = label.trim();
    // "Chorus 1 (2)"
    if let Some(open) = trimmed.rfind('(') {
        let inside = trimmed[open + 1..].trim_end_matches(')').trim();
        if trimmed.ends_with(')') && !inside.is_empty() && inside.chars().all(|c| c.is_ascii_digit()) {
            return trimmed[..open].trim_end();
        }
    }
    // "Coro 1 2": two trailing numbers, the last is the part.
    let mut words = trimmed.rsplitn(3, char::is_whitespace);
    let last = words.next().unwrap_or_default();
    let middle = words.next().unwrap_or_default();
    let rest = words.next();
    let numeric = |word: &str| !word.is_empty() && word.chars().all(|c| c.is_ascii_digit());
    if rest.is_some() && numeric(last) && numeric(middle) {
        return trimmed[..trimmed.len() - last.len()].trim_end();
    }
    trimmed
}

/// The same group several times in a row ("Coro 1 1", "Coro 1 2"; or a
/// slide repeated in a layout) is ONE section with that many slides: the
/// section shows the first and its slide changes walk through the rest.
/// Only appearances that sit next to each other in the program's numbering
/// merge.
fn merge_consecutive(entries: Vec<StructureEntry>) -> Vec<StructureEntry> {
    let mut merged: Vec<StructureEntry> = Vec::with_capacity(entries.len());
    for mut entry in entries {
        let base = base_label(&entry.group_label).to_string();
        if let Some(last) = merged.last_mut() {
            let same_group = !base.is_empty() && base.to_lowercase() == last.group_label.to_lowercase();
            let same_slide = entry.source.is_some() && entry.source == last.source;
            let adjacent = last.first_index + last.slide_count == entry.first_index;
            if (same_group || same_slide) && adjacent {
                last.slide_count += entry.slide_count;
                for alias in entry.aliases {
                    if !last.aliases.contains(&alias) {
                        last.aliases.push(alias);
                    }
                }
                continue;
            }
        }
        entry.group_label = base;
        merged.push(entry);
    }
    merged
}
