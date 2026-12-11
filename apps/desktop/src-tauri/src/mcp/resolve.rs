//! Name resolution for the assistant (D3): it says «Coro 2», «la 3» or
//! «Bajo» and gets an id, or the candidates when that is not enough to choose.
//! Pure and tested without an app. It reuses the repo's own vocabulary
//! (`section_vocab`) and stem matcher (`track_matching`), never a copy.

use libretracks_core::model::{implicit_start_section_id, Marker, MarkerCategory, Song, SongRegion, Track};
use libretracks_core::section_vocab::{canonical_section, marker_section_id};
use libretracks_core::track_matching::{fold_text, match_stems};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub name: String,
    /// 1-based position among the things being searched.
    pub position: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResolveError {
    Ambiguous {
        what: &'static str,
        query: String,
        candidates: Vec<Candidate>,
    },
    NotFound {
        what: &'static str,
        query: String,
        closest: Vec<Candidate>,
    },
}

fn candidates_json(list: &[Candidate]) -> Value {
    Value::Array(
        list.iter()
            .map(|c| json!({"id": c.id, "name": c.name, "position": c.position}))
            .collect(),
    )
}

impl ResolveError {
    pub fn to_value(&self) -> Value {
        match self {
            Self::Ambiguous {
                what,
                query,
                candidates,
            } => json!({
                "error": "ambiguous",
                "what": what,
                "query": query,
                "candidates": candidates_json(candidates),
                "hint": "Several match. Ask the user which one, or repeat the call with the exact id.",
            }),
            Self::NotFound {
                what,
                query,
                closest,
            } => json!({
                "error": "notFound",
                "what": what,
                "query": query,
                "closest": candidates_json(closest),
            }),
        }
    }

    /// Readable by a model (one line of JSON), for `ToolResult::error`.
    pub fn message(&self) -> String {
        self.to_value().to_string()
    }
}

struct Named {
    id: String,
    names: Vec<String>,
    position: usize,
}

fn candidate(item: &Named) -> Candidate {
    Candidate {
        id: item.id.clone(),
        name: item.names.first().cloned().unwrap_or_default(),
        position: item.position,
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let next = (row[j + 1] + 1).min(row[j] + 1).min(prev + cost);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

fn closest(items: &[Named], query: &str) -> Vec<Candidate> {
    let q = fold_text(query);
    let mut scored: Vec<(usize, &Named)> = items
        .iter()
        .map(|item| {
            let best = item
                .names
                .iter()
                .map(|n| {
                    let n = fold_text(n);
                    let d = levenshtein(&n, &q);
                    // A shared word is closer than raw edit distance says.
                    if n.contains(&q) || q.contains(&n) {
                        d.min(1)
                    } else {
                        d
                    }
                })
                .min()
                .unwrap_or(usize::MAX);
            (best, item)
        })
        .collect();
    scored.sort_by_key(|(d, item)| (*d, item.position));
    scored
        .into_iter()
        .take(3)
        .filter(|(d, _)| *d <= q.chars().count().max(4))
        .map(|(_, item)| candidate(item))
        .collect()
}

fn pick(
    what: &'static str,
    query: &str,
    items: &[Named],
    hits: Vec<usize>,
) -> Option<Result<usize, ResolveError>> {
    match hits.len() {
        0 => None,
        1 => Some(Ok(hits[0])),
        _ => Some(Err(ResolveError::Ambiguous {
            what,
            query: query.to_string(),
            candidates: hits.iter().map(|i| candidate(&items[*i])).collect(),
        })),
    }
}

/// id → exact name → folded name → unique prefix → substring.
fn resolve_named(what: &'static str, items: &[Named], query: &str) -> Result<usize, ResolveError> {
    let q = query.trim();
    let not_found = || ResolveError::NotFound {
        what,
        query: query.to_string(),
        closest: closest(items, q),
    };
    if q.is_empty() {
        return Err(not_found());
    }
    if let Some(i) = items.iter().position(|it| it.id == q) {
        return Ok(i);
    }
    let folded = fold_text(q);
    let levels: [Box<dyn Fn(&Named) -> bool>; 4] = [
        Box::new(|it| it.names.iter().any(|n| n == q)),
        Box::new(|it| it.names.iter().any(|n| fold_text(n) == folded)),
        Box::new(|it| it.names.iter().any(|n| fold_text(n).starts_with(&folded))),
        Box::new(|it| it.names.iter().any(|n| fold_text(n).contains(&folded))),
    ];
    for level in &levels {
        let hits: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, it)| level(it))
            .map(|(i, _)| i)
            .collect();
        if let Some(result) = pick(what, query, items, hits) {
            return result;
        }
    }
    Err(not_found())
}

// ---- songs ------------------------------------------------------------------

/// «3», «#3», «3rd», «la tercera», «third», «the last».
fn ordinal(query: &str, count: usize) -> Option<usize> {
    const WORDS: &[(&[&str], usize)] = &[
        (&["primer", "primero", "primera", "first", "1st"], 1),
        (&["segundo", "segunda", "second", "2nd"], 2),
        (&["tercer", "tercero", "tercera", "third", "3rd"], 3),
        (&["cuarto", "cuarta", "fourth", "4th"], 4),
        (&["quinto", "quinta", "fifth", "5th"], 5),
        (&["sexto", "sexta", "sixth", "6th"], 6),
        (&["septimo", "septima", "seventh", "7th"], 7),
        (&["octavo", "octava", "eighth", "8th"], 8),
        (&["noveno", "novena", "ninth", "9th"], 9),
        (&["decimo", "decima", "tenth", "10th"], 10),
    ];
    let folded = fold_text(query);
    let words: Vec<&str> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !matches!(*w, "el" | "la" | "the" | "song" | "cancion" | "n" | "no" | "num" | "numero"))
        .collect();
    let [word] = words.as_slice() else {
        return None;
    };
    if matches!(*word, "ultimo" | "ultima" | "last") {
        return (count > 0).then_some(count);
    }
    let digits = word.trim_end_matches(|c: char| !c.is_ascii_digit());
    if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
        let n: usize = digits.parse().ok()?;
        return (1..=count).contains(&n).then_some(n);
    }
    WORDS
        .iter()
        .find(|(forms, _)| forms.contains(word))
        .map(|(_, n)| *n)
        .filter(|n| (1..=count).contains(n))
}

/// The songs (regions) in timeline order.
pub fn songs_in_order(song: &Song) -> Vec<&SongRegion> {
    let mut regions: Vec<&SongRegion> = song.regions.iter().collect();
    regions.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
    regions
}

pub fn resolve_song<'a>(song: &'a Song, query: &str) -> Result<&'a SongRegion, ResolveError> {
    let regions = songs_in_order(song);
    let items: Vec<Named> = regions
        .iter()
        .enumerate()
        .map(|(i, r)| Named {
            id: r.id.clone(),
            names: vec![r.name.clone()],
            position: i + 1,
        })
        .collect();
    // A song literally called «3» beats the third song.
    let exact = |level: &dyn Fn(&Named) -> bool| items.iter().filter(|it| level(it)).count();
    let folded = fold_text(query.trim());
    let named_exactly = exact(&|it| it.names.iter().any(|n| fold_text(n) == folded)) > 0
        || items.iter().any(|it| it.id == query.trim());
    if !named_exactly {
        if let Some(n) = ordinal(query, regions.len()) {
            return Ok(regions[n - 1]);
        }
    }
    resolve_named("song", &items, query).map(|i| regions[i])
}

// ---- sections ---------------------------------------------------------------

/// The section markers inside `region`, in time order.
pub fn markers_of<'a>(song: &'a Song, region: &SongRegion) -> Vec<&'a Marker> {
    let mut markers: Vec<&Marker> = song
        .section_markers
        .iter()
        .filter(|m| m.start_seconds >= region.start_seconds - 1e-6 && m.start_seconds < region.end_seconds)
        .collect();
    markers.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
    markers
}

/// The sections an arrangement is built from, as (marker id, name), in order.
/// With a saved structure they are the original's (the timeline may show an
/// arranged copy); without one they come from the section marks, the same way
/// capture will derive them (a start section «Inicio» when the first mark is
/// not at the start). Capture still rejects any id it does not find, so a
/// drift here can fail a call but never write a wrong arrangement.
pub fn original_sections(song: &Song, region: &SongRegion) -> Vec<(String, String)> {
    if let Some(structure) = &region.structure {
        return structure
            .sections
            .iter()
            .map(|s| {
                let name = structure
                    .original
                    .section_markers
                    .iter()
                    .find(|m| m.id == s.marker_id)
                    .map_or_else(|| "Inicio".to_string(), |m| m.name.clone());
                (s.marker_id.clone(), name)
            })
            .collect();
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut last: Option<f64> = None;
    for marker in markers_of(song, region)
        .into_iter()
        .filter(|m| m.category() == MarkerCategory::Section)
    {
        let relative = marker.start_seconds - region.start_seconds;
        let start = if relative <= 0.05 { 0.0 } else { relative };
        if last.is_none() && start > 0.0 {
            out.push((implicit_start_section_id(&region.id), "Inicio".to_string()));
            last = Some(0.0);
        }
        if last.is_some_and(|l| start - l < 1e-3) {
            continue;
        }
        out.push((marker.id.clone(), marker.name.clone()));
        last = Some(start);
    }
    out
}

/// One section by id or by name (accents and case ignored). Two sections with
/// the same name are ambiguous: the message lists them with their ids.
pub fn resolve_original_section(sections: &[(String, String)], query: &str) -> Result<String, String> {
    let q = query.trim();
    if let Some((id, _)) = sections.iter().find(|(id, _)| id == q) {
        return Ok(id.clone());
    }
    let folded = fold_text(q);
    let hits: Vec<&(String, String)> = sections.iter().filter(|(_, n)| fold_text(n) == folded).collect();
    match hits.as_slice() {
        [one] => Ok(one.0.clone()),
        [] => Err(format!(
            "No section named '{q}'. Sections: {:?}",
            sections.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>()
        )),
        many => Err(format!(
            "Section '{q}' is ambiguous; use its id: {:?}",
            many.iter().map(|(id, n)| format!("{n} = {id}")).collect::<Vec<_>>()
        )),
    }
}

enum Pick {
    First,
    Last,
}

fn split_modifier(query: &str) -> (Option<Pick>, String) {
    let trimmed = query.trim();
    let mut words = trimmed.split_whitespace();
    if let Some(first) = words.next() {
        let rest: Vec<&str> = words.collect();
        if !rest.is_empty() {
            match fold_text(first).as_str() {
                "ultimo" | "ultima" | "last" => return (Some(Pick::Last), rest.join(" ")),
                "primer" | "primero" | "primera" | "first" => {
                    return (Some(Pick::First), rest.join(" "))
                }
                _ => {}
            }
        }
    }
    (None, trimmed.to_string())
}

/// Every marker of `region` the query names. «Verso» (no number) names all the
/// verses; «Coro 2» the chorus numbered 2, or else the second chorus;
/// «último Puente» the last bridge. A marker id or its exact name also works.
pub fn resolve_sections<'a>(
    song: &'a Song,
    region: &SongRegion,
    query: &str,
) -> Result<Vec<&'a Marker>, ResolveError> {
    let markers = markers_of(song, region);
    let items: Vec<Named> = markers
        .iter()
        .enumerate()
        .map(|(i, m)| Named {
            id: m.id.clone(),
            names: vec![m.name.clone()],
            position: i + 1,
        })
        .collect();
    if let Some(i) = markers.iter().position(|m| m.id == query.trim()) {
        return Ok(vec![markers[i]]);
    }
    let (pick_mode, rest) = split_modifier(query);
    if let Some(section) = canonical_section(&rest) {
        let same_kind: Vec<&Marker> = markers
            .iter()
            .copied()
            .filter(|m| marker_section_id(m).map(|s| s.kind) == Some(section.kind))
            .collect();
        let mut hits: Vec<&Marker> = match section.variant {
            Some(v) => same_kind
                .iter()
                .copied()
                .filter(|m| marker_section_id(m).and_then(|s| s.variant) == Some(v))
                .collect(),
            None => same_kind.clone(),
        };
        if hits.is_empty() {
            if let Some(v) = section.variant {
                // «Coro 2» with two plain «Coro» markers: the second one.
                if let Some(m) = same_kind.get(usize::from(v) - 1) {
                    hits = vec![*m];
                }
            }
        }
        if !hits.is_empty() {
            return Ok(match pick_mode {
                Some(Pick::Last) => vec![hits[hits.len() - 1]],
                Some(Pick::First) => vec![hits[0]],
                None => hits,
            });
        }
    }
    let hits: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| fold_text(&it.names[0]) == fold_text(&rest))
        .map(|(i, _)| i)
        .collect();
    if !hits.is_empty() {
        return Ok(hits.into_iter().map(|i| markers[i]).collect());
    }
    Err(ResolveError::NotFound {
        what: "section",
        query: query.to_string(),
        closest: closest(&items, &rest),
    })
}

/// Exactly one marker, or the candidates.
pub fn resolve_section<'a>(
    song: &'a Song,
    region: &SongRegion,
    query: &str,
) -> Result<&'a Marker, ResolveError> {
    let hits = resolve_sections(song, region, query)?;
    if hits.len() == 1 {
        return Ok(hits[0]);
    }
    let all = markers_of(song, region);
    Err(ResolveError::Ambiguous {
        what: "section",
        query: query.to_string(),
        candidates: hits
            .iter()
            .map(|m| Candidate {
                id: m.id.clone(),
                name: m.name.clone(),
                position: all.iter().position(|x| x.id == m.id).map_or(0, |p| p + 1),
            })
            .collect(),
    })
}

// ---- tracks -----------------------------------------------------------------

/// The tracks of `region` (its own and the shared ones), in arrangement order.
pub fn tracks_of<'a>(song: &'a Song, region: &SongRegion) -> Vec<&'a Track> {
    song.tracks
        .iter()
        .filter(|t| t.song_region_id.as_deref().is_none_or(|id| id == region.id))
        .collect()
}

pub fn resolve_track<'a>(
    song: &'a Song,
    region: &SongRegion,
    query: &str,
) -> Result<&'a Track, ResolveError> {
    let tracks = tracks_of(song, region);
    let items: Vec<Named> = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| Named {
            id: t.id.clone(),
            names: std::iter::once(t.name.clone())
                .chain(t.match_aliases.iter().cloned())
                .collect(),
            position: i + 1,
        })
        .collect();
    match resolve_named("track", &items, query) {
        Ok(i) => Ok(tracks[i]),
        Err(ResolveError::NotFound { .. }) => {
            // The same alias matcher that sorts dropped stems: «EG» finds
            // «Electric Guitar», «Bateria» finds «Drums».
            let lists: Vec<&[String]> = items.iter().map(|it| it.names.as_slice()).collect();
            match match_stems(&[query], Some(&region.name), &lists)[0] {
                Some(i) => Ok(tracks[i]),
                None => resolve_named("track", &items, query).map(|i| tracks[i]),
            }
        }
        Err(other) => Err(other),
    }
}

// ---- generic named things (scenes, cues, tempo marks) ------------------------

/// Resolve among `(id, name)` pairs by name, id or 1-based order.
pub fn resolve_by_name(
    what: &'static str,
    entries: &[(String, String)],
    query: &str,
) -> Result<usize, ResolveError> {
    let items: Vec<Named> = entries
        .iter()
        .enumerate()
        .map(|(i, (id, name))| Named {
            id: id.clone(),
            names: vec![name.clone()],
            position: i + 1,
        })
        .collect();
    if let Ok(n) = query.trim().trim_start_matches('#').parse::<usize>() {
        let named = items.iter().any(|it| fold_text(&it.names[0]) == fold_text(query.trim()));
        if !named && (1..=entries.len()).contains(&n) {
            return Ok(n - 1);
        }
    }
    resolve_named(what, &items, query)
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::model::{Marker, MarkerKind, Song, SongRegion, Track, TrackKind};

    fn region(id: &str, name: &str, start: f64, end: f64) -> SongRegion {
        serde_json::from_value(json!({
            "id": id, "name": name, "startSeconds": start, "endSeconds": end
        }))
        .unwrap()
    }

    fn marker(id: &str, name: &str, at: f64, kind: MarkerKind, variant: Option<u8>) -> Marker {
        let mut m: Marker = serde_json::from_value(json!({
            "id": id, "name": name, "startSeconds": at, "digit": null
        }))
        .unwrap();
        m.kind = kind;
        m.variant = variant;
        m
    }

    fn track(id: &str, name: &str, aliases: &[&str], region: Option<&str>) -> Track {
        let mut t: Track = serde_json::from_value(json!({
            "id": id, "name": name, "kind": "audio", "parentTrackId": null,
            "volume": 1.0, "pan": 0.0, "muted": false, "solo": false
        }))
        .unwrap();
        t.kind = TrackKind::Audio;
        t.match_aliases = aliases.iter().map(|a| a.to_string()).collect();
        t.song_region_id = region.map(str::to_string);
        t
    }

    fn song() -> Song {
        let mut s: Song = serde_json::from_value(json!({
            "id": "s", "title": "T", "artist": null, "key": null, "bpm": 120.0,
            "durationSeconds": 600.0, "tracks": [], "clips": [], "sectionMarkers": []
        }))
        .unwrap();
        s.regions = vec![
            region("r2", "Way Maker", 100.0, 200.0),
            region("r1", "Gracia Sublime", 0.0, 100.0),
            region("r3", "Gracia Infinita", 200.0, 300.0),
        ];
        s.section_markers = vec![
            marker("m1", "Verso 1", 0.0, MarkerKind::Verse, Some(1)),
            marker("m2", "Coro", 10.0, MarkerKind::Chorus, None),
            marker("m3", "Verso 2", 20.0, MarkerKind::Verse, Some(2)),
            marker("m4", "Coro", 30.0, MarkerKind::Chorus, None),
            marker("m5", "Puente", 40.0, MarkerKind::Bridge, None),
            marker("m6", "Puente", 50.0, MarkerKind::Bridge, None),
            marker("m7", "Verso 1", 100.0, MarkerKind::Verse, Some(1)),
        ];
        s.tracks = vec![
            track("t1", "Electric Guitar 1", &["EG", "Electric Guitar"], Some("r1")),
            track("t2", "Electric Guitar 2", &["EG", "Electric Guitar"], Some("r1")),
            track("t3", "Bajo", &["Bass", "Bajo"], Some("r1")),
            track("t4", "Bateria", &["Drums", "Bateria"], None),
            track("t5", "Bajo", &[], Some("r2")),
        ];
        s
    }

    // C1
    #[test]
    fn section_spellings_resolve_to_the_same_marker() {
        let s = song();
        let r = resolve_song(&s, "Gracia Sublime").unwrap();
        // Verse 2 in every spelling of the vocabulary, any language.
        for q in ["Verso 2", "V2", "Verse 2", "verso 2", "VERSO 2"] {
            let m = resolve_section(&s, r, q).unwrap();
            assert_eq!(m.id, "m3", "{q}");
        }
        // The second plain «Coro» is «Coro 2».
        for q in ["Coro 2", "C2", "Chorus 2", "coro 2"] {
            assert_eq!(resolve_section(&s, r, q).unwrap().id, "m4", "{q}");
        }
        assert_eq!(resolve_section(&s, r, "último Puente").unwrap().id, "m6");
        assert_eq!(resolve_section(&s, r, "last bridge").unwrap().id, "m6");
        assert_eq!(resolve_section(&s, r, "primer Puente").unwrap().id, "m5");
        // «Coro» names all of them; asking for one is ambiguous.
        assert_eq!(resolve_sections(&s, r, "Coro").unwrap().len(), 2);
        // Markers of another song are not in scope.
        assert_eq!(resolve_sections(&s, r, "Verso 1").unwrap().len(), 1);
        assert_eq!(resolve_section(&s, r, "m5").unwrap().id, "m5");
    }

    // C2
    #[test]
    fn ambiguity_returns_candidates_and_never_chooses() {
        let s = song();
        let r = resolve_song(&s, "Gracia Sublime").unwrap();
        match resolve_section(&s, r, "Coro") {
            Err(ResolveError::Ambiguous { candidates, .. }) => {
                assert_eq!(candidates.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["m2", "m4"]);
            }
            other => panic!("expected ambiguity, got {other:?}"),
        }
        match resolve_song(&s, "Gracia") {
            Err(ResolveError::Ambiguous { candidates, .. }) => {
                assert_eq!(candidates.len(), 2);
                assert_eq!(candidates[0].name, "Gracia Sublime");
                assert_eq!(candidates[0].position, 1);
            }
            other => panic!("expected ambiguity, got {other:?}"),
        }
        match resolve_track(&s, r, "EG") {
            // Two guitars carry the alias: the user decides, not us.
            Err(ResolveError::Ambiguous { candidates, .. }) => assert_eq!(candidates.len(), 2),
            Ok(t) => panic!("must not pick {}", t.id),
            other => panic!("{other:?}"),
        }
        let value = resolve_song(&s, "Gracia").unwrap_err().to_value();
        assert_eq!(value["error"], "ambiguous");
        assert!(value["candidates"].as_array().unwrap().len() == 2);
    }

    #[test]
    fn songs_resolve_by_name_order_prefix_and_id() {
        let s = song();
        // Timeline order, not storage order: r1 starts first.
        assert_eq!(resolve_song(&s, "1").unwrap().id, "r1");
        assert_eq!(resolve_song(&s, "la tercera").unwrap().id, "r3");
        assert_eq!(resolve_song(&s, "2nd").unwrap().id, "r2");
        assert_eq!(resolve_song(&s, "última").unwrap().id, "r3");
        assert_eq!(resolve_song(&s, "way maker").unwrap().id, "r2");
        assert_eq!(resolve_song(&s, "WAY").unwrap().id, "r2");
        assert_eq!(resolve_song(&s, "r3").unwrap().id, "r3");
        assert_eq!(resolve_song(&s, "sublime").unwrap().id, "r1");
        assert!(matches!(resolve_song(&s, "9"), Err(ResolveError::NotFound { .. })));
        // A song really named «3» wins over the third one.
        let mut s2 = song();
        s2.regions[0].name = "3".into();
        assert_eq!(resolve_song(&s2, "3").unwrap().id, "r2");
    }

    // C3
    #[test]
    fn tracks_resolve_by_name_alias_and_scope() {
        let s = song();
        let r1 = resolve_song(&s, "Gracia Sublime").unwrap();
        assert_eq!(resolve_track(&s, r1, "Bass").unwrap().id, "t3");
        assert_eq!(resolve_track(&s, r1, "bajo").unwrap().id, "t3");
        // A shared track is visible from every song.
        assert_eq!(resolve_track(&s, r1, "Drums").unwrap().id, "t4");
        assert_eq!(resolve_track(&s, r1, "Electric Guitar 2").unwrap().id, "t2");
        // The other song's «Bajo» is not ambiguous here.
        let r2 = resolve_song(&s, "Way Maker").unwrap();
        assert_eq!(resolve_track(&s, r2, "Bajo").unwrap().id, "t5");
        // Unknown: the closest names, not a guess.
        match resolve_track(&s, r1, "Bjo") {
            Err(ResolveError::NotFound { closest, .. }) => {
                assert_eq!(closest[0].name, "Bajo");
            }
            Ok(t) => panic!("matched {}", t.id),
            other => panic!("{other:?}"),
        }
        match resolve_track(&s, r1, "Theremin") {
            Err(ResolveError::NotFound { closest, .. }) => assert!(closest.len() <= 3),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn generic_names_resolve_by_order_and_name() {
        let entries = vec![
            ("a".to_string(), "Alabanza".to_string()),
            ("b".to_string(), "Adoracion".to_string()),
        ];
        assert_eq!(resolve_by_name("scene", &entries, "2").unwrap(), 1);
        assert_eq!(resolve_by_name("scene", &entries, "alabanza").unwrap(), 0);
        assert!(matches!(
            resolve_by_name("scene", &entries, "A"),
            Err(ResolveError::Ambiguous { .. })
        ));
    }
}
