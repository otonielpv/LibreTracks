//! Ids de marca únicos en toda la sesión.
//!
//! El motor rechaza la sesión ENTERA si dos marcas comparten id ("Duplicate
//! id"), y entonces la canción recién añadida no suena. Pasaba con dos
//! canciones importadas de Ableton o Reaper (las dos traían
//! `marker_import_intro`) y al importar dos veces el mismo `.ltpkg`.
//!
//! La letra, los acordes, los arreglos y los saltos guardados en ellos apuntan
//! a las marcas por id, así que renombrar una marca es renombrar también todo
//! lo que la nombra dentro de su canción: [`remap_region_marker_ids`].

use std::collections::{HashMap, HashSet};

use crate::automation::{AutomationAction, AutomationCue, AutomationJumpTarget};
use crate::model::{chart_link_marker_id, Marker, Song, SongRegion};

/// Id base viejo → id base nuevo. El sufijo `~n` de las repeticiones de un
/// arreglo se conserva.
pub type MarkerIdMap = HashMap<String, String>;

pub fn remap_marker_id(id: &mut String, map: &MarkerIdMap) {
    let base = chart_link_marker_id(id);
    if let Some(new_base) = map.get(base) {
        *id = format!("{new_base}{}", &id[base.len()..]);
    }
}

/// Los ids base que usa la sesión: los del timeline y los que guardan los
/// originales y bloques de los arreglos (que pueden volver al timeline).
pub fn used_marker_bases(song: &Song) -> HashSet<String> {
    let structures = song.regions.iter().filter_map(|r| r.structure.as_ref());
    song.section_markers
        .iter()
        .chain(structures.flat_map(|structure| {
            structure
                .original
                .section_markers
                .iter()
                .chain(structure.block_contents().flat_map(|c| c.cue_markers.iter()))
        }))
        .map(|marker| chart_link_marker_id(&marker.id).to_string())
        .collect()
}

/// Un id base libre a partir de `base`; queda apuntado en `used`.
pub fn fresh_marker_base(base: &str, used: &mut HashSet<String>) -> String {
    let mut index = 2_u32;
    loop {
        let candidate = format!("{base}_{index}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        index += 1;
    }
}

/// Aplica `map` a todo lo que la región guarda por id de marca. No toca las
/// marcas del timeline, que viven en el `Song`.
pub fn remap_region_marker_ids(region: &mut SongRegion, map: &MarkerIdMap) {
    if map.is_empty() {
        return;
    }
    if let Some(chart) = &mut region.chart {
        for link in &mut chart.links {
            remap_marker_id(&mut link.marker_id, map);
        }
    }
    if let Some(lyrics) = &mut region.lyrics {
        let links = lyrics.links.iter_mut().flat_map(|link| {
            link.overrides
                .iter_mut()
                .map(|entry| &mut entry.marker_id)
                .chain(link.slides.iter_mut().map(|entry| &mut entry.marker_id))
        });
        let own = lyrics
            .steps
            .iter_mut()
            .map(|entry| &mut entry.marker_id)
            .chain(lyrics.sections.iter_mut().map(|entry| &mut entry.marker_id))
            .chain(lyrics.leads.iter_mut().map(|entry| &mut entry.marker_id));
        for id in links.chain(own) {
            remap_marker_id(id, map);
        }
    }
    if let Some(structure) = &mut region.structure {
        remap_markers(&mut structure.original.section_markers, map);
        for section in &mut structure.sections {
            remap_marker_id(&mut section.marker_id, map);
        }
        for block in structure
            .arrangements
            .iter_mut()
            .flat_map(|arrangement| arrangement.blocks.iter_mut())
        {
            remap_marker_id(&mut block.section_marker_id, map);
            if let Some(content) = &mut block.content {
                remap_markers(&mut content.cue_markers, map);
            }
        }
        for cue in structure.stored_automation_cues_mut() {
            remap_cue(cue, map);
        }
    }
}

fn remap_markers(markers: &mut [Marker], map: &MarkerIdMap) {
    for marker in markers {
        remap_marker_id(&mut marker.id, map);
    }
}

fn remap_cue(cue: &mut AutomationCue, map: &MarkerIdMap) {
    for action in &mut cue.actions {
        if let AutomationAction::Jump {
            target: AutomationJumpTarget::Marker { marker_id },
            ..
        } = action
        {
            remap_marker_id(marker_id, map);
        }
    }
}

/// Repara una sesión guardada con ids de marca repetidos. La primera marca en
/// el tiempo conserva el suyo (es la que encuentra cualquier búsqueda por id);
/// las de otra canción se renombran con todo lo que las nombra en ella.
/// Devuelve `true` si ha cambiado algo; una sesión sana queda intacta.
pub fn repair_duplicate_marker_ids(song: &mut Song) -> bool {
    let mut seen = HashSet::new();
    if song.section_markers.iter().all(|m| seen.insert(m.id.clone())) {
        return false;
    }

    let region_of = |song: &Song, marker: &Marker| {
        // La última que empieza antes: en una frontera la marca es de la que entra.
        song.regions
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                marker.start_seconds >= r.start_seconds - 1e-6
                    && marker.start_seconds < r.end_seconds
            })
            .max_by(|(_, a), (_, b)| a.start_seconds.total_cmp(&b.start_seconds))
            .map(|(index, _)| index)
    };
    let owners: Vec<Option<usize>> = song
        .section_markers
        .iter()
        .map(|marker| region_of(song, marker))
        .collect();

    let mut used = used_marker_bases(song);
    let mut first_owner: HashMap<String, Option<usize>> = HashMap::new();
    let mut maps: HashMap<Option<usize>, MarkerIdMap> = HashMap::new();
    for (marker, owner) in song.section_markers.iter().zip(&owners) {
        match first_owner.get(&marker.id) {
            None => {
                first_owner.insert(marker.id.clone(), *owner);
            }
            Some(first) if first != owner => {
                let base = chart_link_marker_id(&marker.id).to_string();
                maps.entry(*owner)
                    .or_default()
                    .entry(base.clone())
                    .or_insert_with(|| fresh_marker_base(&base, &mut used));
            }
            Some(_) => {}
        }
    }
    for (marker, owner) in song.section_markers.iter_mut().zip(&owners) {
        if let Some(map) = maps.get(owner) {
            remap_marker_id(&mut marker.id, map);
        }
    }
    for (owner, map) in &maps {
        if let Some(index) = owner {
            remap_region_marker_ids(&mut song.regions[*index], map);
        }
    }

    // Repetidas dentro de la misma canción: no hay forma de saber a cuál se
    // refería cada enlace, así que se quedan con la primera.
    let mut seen = HashSet::new();
    for marker in &mut song.section_markers {
        if !seen.insert(marker.id.clone()) {
            let base = chart_link_marker_id(&marker.id).to_string();
            marker.id = fresh_marker_base(&base, &mut used);
            seen.insert(marker.id.clone());
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(value: serde_json::Value) -> Song {
        serde_json::from_value(value).expect("song")
    }

    fn two_songs() -> Song {
        let region = |id: &str, start: f64| {
            serde_json::json!({
                "id": id, "name": id, "startSeconds": start, "endSeconds": start + 30.0,
                "transposeSemitones": 0,
                "lyrics": {
                    "links": [],
                    "steps": [{"markerId": "marker_import_intro~2", "offsetBeats": 4.0}]
                }
            })
        };
        let marker = |id: &str, at: f64| serde_json::json!({"id": id, "name": "Intro", "startSeconds": at});
        song(serde_json::json!({
            "id": "s", "title": "Set", "bpm": 120.0, "timeSignature": "4/4", "durationSeconds": 60.0,
            "tracks": [], "clips": [],
            "regions": [region("a", 0.0), region("b", 30.0)],
            "sectionMarkers": [
                marker("marker_import_intro", 0.0),
                marker("marker_import_intro", 30.0),
                marker("marker_import_intro~2", 40.0),
                marker("otra", 50.0),
                marker("otra", 55.0)
            ]
        }))
    }

    #[test]
    fn repairs_the_second_song_and_what_points_at_its_markers() {
        let mut song = two_songs();
        assert!(repair_duplicate_marker_ids(&mut song));
        let ids: Vec<&str> = song.section_markers.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            ["marker_import_intro", "marker_import_intro_2", "marker_import_intro_2~2", "otra", "otra_2"]
        );
        let step = |i: usize| song.regions[i].lyrics.as_ref().unwrap().steps[0].marker_id.clone();
        assert_eq!(step(0), "marker_import_intro~2");
        assert_eq!(step(1), "marker_import_intro_2~2");
    }

    #[test]
    fn a_healthy_song_is_left_untouched() {
        let mut song = two_songs();
        repair_duplicate_marker_ids(&mut song);
        let before = song.clone();
        assert!(!repair_duplicate_marker_ids(&mut song));
        assert_eq!(song, before);
    }
}
