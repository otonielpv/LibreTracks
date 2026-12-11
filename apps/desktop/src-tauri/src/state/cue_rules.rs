//! Reglas por sección (plan `cue-library`, paso 06): aplicar un pack a varias
//! canciones de una vez, ver antes qué haría, y sacar un pack de una canción
//! ya montada.
//!
//! Reaplicar es seguro (D7): lo colocado antes por el mismo pack y que aún
//! conserva su `origin` se sustituye; lo editado a mano (sin `origin`) se queda.
//! Un hueco ocupado por algo editado a mano no se rellena otra vez: se detecta
//! por «mismo tipo, mismo nombre y misma posición». Si el usuario lo renombró o
//! lo movió, el hueco se considera libre y el pack coloca el suyo.

use std::collections::HashSet;

use libretracks_core::cue_library::{
    automation_cue_to_item, infer_rules, midi_clip_to_item, plan_rules, CueBody, CueItem, CuePack,
    InferEntry, PortableAction,
};
use libretracks_core::{Song, SongRegion};
use libretracks_project::cue_library::new_entry_id;
use serde::{Deserialize, Serialize};

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::cue_place::{
    AssignmentKind, Assigned, CueAssignment, Job, PlaceCueOutcome, Removals,
};
use super::DesktopSession;

/// Distancia (s) por debajo de la cual un clip o cue editado a mano «ocupa» el
/// hueco de un elemento del pack.
const SAME_SPOT_SECONDS: f64 = 0.05;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PlacedKind {
    Clip,
    Cue,
}

/// Algo que el pack colocaría.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlannedPlacement {
    pub item_id: String,
    pub item_name: String,
    pub rule_id: String,
    /// Segundos de fuente.
    pub at_seconds: f64,
    pub kind: PlacedKind,
}

/// Algo que ya está en la canción.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExistingPlacement {
    pub id: String,
    pub name: String,
    pub at_seconds: f64,
    pub kind: PlacedKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongPreview {
    pub region_id: String,
    pub region_name: String,
    pub to_place: Vec<PlannedPlacement>,
    /// Colocado antes por este pack y aún sin tocar: se sustituye.
    pub to_replace: Vec<ExistingPlacement>,
    /// Editado a mano: se queda y su hueco no se rellena.
    pub kept: Vec<ExistingPlacement>,
    /// Ninguna marca de esta canción casa con las reglas: no se toca.
    pub no_match: bool,
}

/// Una pregunta para el usuario: la misma referencia sin casar en todas las
/// canciones es **una** entrada, no una por canción.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UnresolvedGroup {
    pub kind: AssignmentKind,
    pub name: String,
    pub songs: usize,
    pub item_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PackPreview {
    pub songs: Vec<SongPreview>,
    pub unresolved: Vec<UnresolvedGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SongWithoutMatch {
    pub region_id: String,
    pub region_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyPackResult {
    pub snapshot: TransportSnapshot,
    pub outcome: PlaceCueOutcome,
    /// Canciones sin ninguna marca que case: no se han tocado.
    pub songs_without_match: Vec<SongWithoutMatch>,
    /// Lo editado a mano que se ha respetado.
    pub kept: usize,
    /// Lo colocado antes por el pack que se ha sustituido.
    pub replaced: usize,
}

/// El plan de una canción.
struct RegionPlan {
    region_id: String,
    region_name: String,
    jobs: Vec<Job>,
    preview: SongPreview,
}

fn in_region(region: &SongRegion, at: f64) -> bool {
    at >= region.start_seconds && at < region.end_seconds
}

impl DesktopSession {
    fn plan_pack(
        &self,
        song: &Song,
        pack: &CuePack,
        region_ids: &[String],
    ) -> Vec<RegionPlan> {
        let mut plans = Vec::new();
        for region_id in region_ids {
            let Some(region) = song.regions.iter().find(|region| &region.id == region_id) else {
                continue;
            };
            let placements = plan_rules(pack, song, std::slice::from_ref(region_id));
            let mut preview = SongPreview {
                region_id: region.id.clone(),
                region_name: region.name.clone(),
                to_place: Vec::new(),
                to_replace: Vec::new(),
                kept: Vec::new(),
                no_match: placements.is_empty(),
            };
            let mut jobs = Vec::new();
            if !placements.is_empty() {
                // Lo que este pack colocó antes y sigue con su origen.
                let pack_id = (!pack.id.is_empty()).then_some(pack.id.as_str());
                if let Some(pack_id) = pack_id {
                    for clip in &song.midi_clips {
                        if in_region(region, clip.timeline_start_seconds)
                            && clip.origin.as_ref().and_then(|o| o.pack_id.as_deref()) == Some(pack_id)
                        {
                            preview.to_replace.push(ExistingPlacement {
                                id: clip.id.clone(),
                                name: clip.name.clone(),
                                at_seconds: clip.timeline_start_seconds,
                                kind: PlacedKind::Clip,
                            });
                        }
                    }
                    for cue in &self.automation.cues {
                        if in_region(region, cue.at_seconds)
                            && cue.origin.as_ref().and_then(|o| o.pack_id.as_deref()) == Some(pack_id)
                        {
                            preview.to_replace.push(ExistingPlacement {
                                id: cue.id.clone(),
                                name: cue.name.clone(),
                                at_seconds: cue.at_seconds,
                                kind: PlacedKind::Cue,
                            });
                        }
                    }
                }
                for placement in placements {
                    let Some(item) = pack.items.iter().find(|item| item.id == placement.item_id) else {
                        continue;
                    };
                    let is_midi = matches!(item.body, CueBody::Midi { .. });
                    let kind = if is_midi { PlacedKind::Clip } else { PlacedKind::Cue };
                    // Hueco ocupado por algo editado a mano.
                    let taken = if is_midi {
                        song.midi_clips.iter().find(|clip| {
                            clip.origin.is_none()
                                && in_region(region, clip.timeline_start_seconds)
                                && clip.name == item.name
                                && (clip.timeline_start_seconds - placement.at_source_seconds).abs()
                                    < SAME_SPOT_SECONDS
                        })
                        .map(|clip| (clip.id.clone(), clip.name.clone(), clip.timeline_start_seconds))
                    } else {
                        self.automation.cues.iter().find(|cue| {
                            cue.origin.is_none()
                                && in_region(region, cue.at_seconds)
                                && cue.name == item.name
                                && (cue.at_seconds - placement.at_source_seconds).abs() < SAME_SPOT_SECONDS
                        })
                        .map(|cue| (cue.id.clone(), cue.name.clone(), cue.at_seconds))
                    };
                    if let Some((id, name, at_seconds)) = taken {
                        preview.kept.push(ExistingPlacement { id, name, at_seconds, kind });
                        continue;
                    }
                    preview.to_place.push(PlannedPlacement {
                        item_id: item.id.clone(),
                        item_name: item.name.clone(),
                        rule_id: placement.rule_id.clone(),
                        at_seconds: placement.at_source_seconds,
                        kind,
                    });
                    jobs.push(Job {
                        item: item.clone(),
                        at_source: placement.at_source_seconds,
                        pack_id: pack_id.map(str::to_string),
                        rule_id: Some(placement.rule_id.clone()),
                        region_id: Some(region.id.clone()),
                    });
                }
            }
            plans.push(RegionPlan {
                region_id: region.id.clone(),
                region_name: region.name.clone(),
                jobs,
                preview,
            });
        }
        plans
    }

    /// Qué haría `apply_cue_pack`, sin tocar nada.
    pub fn preview_cue_pack(
        &self,
        pack: &CuePack,
        region_ids: &[String],
        installed_pads: Option<&[(String, String)]>,
    ) -> Result<PackPreview, DesktopError> {
        let song = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        let plans = self.plan_pack(song, pack, region_ids);
        let mut working = song.clone();
        let jobs: Vec<Job> = plans.iter().flat_map(|plan| plan.jobs.iter().cloned()).collect();
        let batch = self.resolve_batch(&mut working, &jobs, None, &Assigned::default(), installed_pads)?;
        let mut unresolved: Vec<UnresolvedGroup> = Vec::new();
        let mut regions_seen: Vec<(AssignmentKind, String, HashSet<String>)> = Vec::new();
        for (report, region_id) in &batch.pending {
            let name_key = report.name.trim().to_lowercase();
            let seen = regions_seen
                .iter_mut()
                .find(|(kind, name, _)| *kind == report.kind && *name == name_key);
            match seen {
                Some((_, _, regions)) => {
                    regions.insert(region_id.clone());
                }
                None => regions_seen.push((report.kind, name_key.clone(), HashSet::from([region_id.clone()]))),
            }
            match unresolved
                .iter_mut()
                .find(|group| group.kind == report.kind && group.name.trim().to_lowercase() == name_key)
            {
                Some(group) => {
                    if !group.item_names.contains(&report.item_name) {
                        group.item_names.push(report.item_name.clone());
                    }
                }
                None => unresolved.push(UnresolvedGroup {
                    kind: report.kind,
                    name: report.name.clone(),
                    songs: 0,
                    item_names: vec![report.item_name.clone()],
                }),
            }
        }
        for group in &mut unresolved {
            let name_key = group.name.trim().to_lowercase();
            group.songs = regions_seen
                .iter()
                .find(|(kind, name, _)| *kind == group.kind && *name == name_key)
                .map_or(0, |(_, _, regions)| regions.len());
        }
        Ok(PackPreview {
            songs: plans.into_iter().map(|plan| plan.preview).collect(),
            unresolved,
        })
    }

    /// Aplica el pack a las canciones pedidas: quita lo que sustituye y coloca
    /// lo nuevo en **un** paso de deshacer. Las canciones sin ninguna marca que
    /// case no se tocan.
    pub fn apply_cue_pack(
        &mut self,
        pack: &CuePack,
        region_ids: &[String],
        assignments: &[CueAssignment],
        installed_pads: Option<&[(String, String)]>,
        target_track_id: Option<&str>,
        audio: &AudioController,
    ) -> Result<ApplyPackResult, DesktopError> {
        self.sync_position(audio)?;
        let song = self.engine.song().ok_or(DesktopError::NoSongLoaded)?.clone();
        let plans = self.plan_pack(&song, pack, region_ids);
        let mut removals = Removals::default();
        let mut jobs = Vec::new();
        let mut without = Vec::new();
        let (mut kept, mut replaced) = (0, 0);
        for plan in &plans {
            if plan.preview.no_match {
                without.push(SongWithoutMatch {
                    region_id: plan.region_id.clone(),
                    region_name: plan.region_name.clone(),
                });
                continue;
            }
            kept += plan.preview.kept.len();
            replaced += plan.preview.to_replace.len();
            for existing in &plan.preview.to_replace {
                match existing.kind {
                    PlacedKind::Clip => removals.clip_ids.insert(existing.id.clone()),
                    PlacedKind::Cue => removals.cue_ids.insert(existing.id.clone()),
                };
            }
            jobs.extend(plan.jobs.iter().cloned());
        }
        let (snapshot, outcome) =
            self.run_batch(&jobs, target_track_id, assignments, installed_pads, &removals, audio)?;
        if !outcome.needs_assignment.is_empty() {
            // Nada cambió: tampoco se sustituyó nada.
            return Ok(ApplyPackResult {
                snapshot,
                outcome,
                songs_without_match: without,
                kept: 0,
                replaced: 0,
            });
        }
        Ok(ApplyPackResult {
            snapshot,
            outcome,
            songs_without_match: without,
            kept,
            replaced,
        })
    }

    /// Un pack con lo montado en una canción: items (los iguales, fundidos),
    /// reglas por sección y las escenas que referencian. Sin ids, todo lo de la
    /// canción. No guarda nada.
    pub fn capture_cue_pack(
        &self,
        region_id: &str,
        clip_ids: Option<&[String]>,
        cue_ids: Option<&[String]>,
    ) -> Result<CuePack, DesktopError> {
        let song = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        let region = song
            .regions
            .iter()
            .find(|region| region.id == region_id)
            .ok_or_else(|| DesktopError::RegionNotFound(region_id.to_string()))?;

        let mut items: Vec<CueItem> = Vec::new();
        let mut entries: Vec<InferEntry> = Vec::new();
        let mut intern = |item: CueItem, at: f64, items: &mut Vec<CueItem>| {
            let existing = items.iter().find(|candidate| {
                candidate.name == item.name
                    && candidate.body == item.body
                    && candidate.destination == item.destination
            });
            let item_id = match existing {
                Some(candidate) => candidate.id.clone(),
                None => {
                    let id = item.id.clone();
                    items.push(item);
                    id
                }
            };
            entries.push(InferEntry { item_id, at_seconds: at });
        };
        for clip in &song.midi_clips {
            let wanted = match clip_ids {
                Some(ids) => ids.contains(&clip.id),
                None => in_region(region, clip.timeline_start_seconds),
            };
            if wanted {
                let item = midi_clip_to_item(song, clip, &new_entry_id("item"), "");
                intern(item, clip.timeline_start_seconds, &mut items);
            }
        }
        for cue in &self.automation.cues {
            let wanted = match cue_ids {
                Some(ids) => ids.contains(&cue.id),
                None => in_region(region, cue.at_seconds),
            };
            if wanted {
                let item =
                    automation_cue_to_item(song, &self.automation.mix_scenes, cue, &new_entry_id("item"), "");
                intern(item, cue.at_seconds, &mut items);
            }
        }
        entries.sort_by(|left, right| left.at_seconds.total_cmp(&right.at_seconds));

        let new_id = |kind: &str| new_entry_id(kind);
        let rules = infer_rules(song, region_id, &entries, &new_id);
        let mut pack = CuePack::new(&new_entry_id("pack"), &region.name);
        for item in &items {
            if let CueBody::Automation { actions, .. } = &item.body {
                for action in actions {
                    if let PortableAction::ApplyScene { scene, .. } | PortableAction::Jump {
                        mix_scene: Some(scene), ..
                    } = action
                    {
                        if let Some(embedded) = &scene.scene {
                            if !pack.scenes.iter().any(|known| known.name == embedded.name) {
                                pack.scenes.push(embedded.clone());
                            }
                        }
                    }
                }
            }
        }
        pack.items = items;
        pack.rules = rules;
        if self.reference.is_some() {
            pack.from_reference = Some(region.name.clone());
        }
        Ok(pack)
    }
}
