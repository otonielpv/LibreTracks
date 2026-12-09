//! Importar packs de cues de otros programas (plan `cue-library`, paso 03):
//! `.mid` (Standard MIDI File), `.alc` (clip suelto de Ableton) y `.als`
//! (sesión de Ableton, solo pistas MIDI del Arrangement). Devuelve una vista
//! previa y **no guarda nada**: el panel decide (D9, D10, D11, D16).
//!
//! El lector de Ableton es el de `external_project` (`scan_ableton_midi`), no
//! una copia. El de `.mid` es propio y pequeño (cabecera, pistas, running
//! status): no merece una dependencia que haya que compilar para Android e iOS.

use std::path::Path;

use libretracks_core::cue_library::{
    Anchor, CueBody, CueItem, MidiDestination, MusicalTime, Occurrence, PlacementRule,
    PortableAction, PortableMidiEvent, PortableMidiKind, PortableSection, CUE_PACK_FORMAT,
    CUE_PACK_VERSION,
};
use libretracks_core::mix_scene::MixScene;
use libretracks_core::section_vocab::canonical_section;
use libretracks_core::MidiEventKind;
use libretracks_project::cue_library::new_entry_id;
use serde::Serialize;

use crate::external_project::{scan_ableton_midi, AbletonCueScan};

/// Un clip a menos de una semicorchea (0,25 pulsos) de un locator es «el cue de
/// esa sección» (D10).
const LOCATOR_TOLERANCE_BEATS: f64 = 0.25;

/// Algo que el import no pudo traer o tuvo que omitir. La interfaz lo
/// traduce por `code`; `detail` es el nombre del fichero o del error.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CueImportWarning {
    pub code: String,
    pub file: String,
    pub count: u32,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CueImportPreview {
    pub items: Vec<CueItem>,
    pub rules: Vec<PlacementRule>,
    pub warnings: Vec<CueImportWarning>,
    /// Escenas embebidas de un `.ltcues` (los demás formatos no las traen).
    pub scenes: Vec<MixScene>,
    /// Nombre del pack de un `.ltcues`.
    pub pack_name: Option<String>,
}

fn warning(code: &str, file: &str, count: usize, detail: &str) -> CueImportWarning {
    CueImportWarning {
        code: code.to_string(),
        file: file.to_string(),
        count: count as u32,
        detail: detail.to_string(),
    }
}

/// Lee varios ficheros. Uno que falla no hunde a los demás: su error pasa a
/// ser un aviso `fileError`. Solo si fallan todos se devuelve el primer error.
pub fn read_cue_files(paths: &[String]) -> Result<CueImportPreview, String> {
    let mut preview = CueImportPreview::default();
    let mut first_error = None;
    let mut read_any = false;
    for path in paths {
        match read_cue_file(Path::new(path)) {
            Ok(one) => {
                read_any = true;
                preview.items.extend(one.items);
                preview.rules.extend(one.rules);
                preview.scenes.extend(one.scenes);
                if preview.pack_name.is_none() {
                    preview.pack_name = one.pack_name;
                }
                preview.warnings.extend(one.warnings);
            }
            Err(error) => {
                let name = file_name(Path::new(path));
                preview
                    .warnings
                    .push(warning("fileError", &name, 1, &error));
                first_error.get_or_insert(error);
            }
        }
    }
    match (read_any, first_error) {
        (false, Some(error)) => Err(error),
        _ => Ok(preview),
    }
}

/// Lee un fichero según su extensión.
pub fn read_cue_file(path: &Path) -> Result<CueImportPreview, String> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let name = file_name(path);
    match extension.as_str() {
        "mid" | "midi" => {
            let bytes =
                std::fs::read(path).map_err(|error| format!("no se pudo leer {name}: {error}"))?;
            import_midi_file(&bytes, &file_stem(path), &name)
        }
        "alc" => ableton_preview(&scan_ableton_midi(path, true)?, &file_stem(path), &name),
        "als" => ableton_preview(&scan_ableton_midi(path, false)?, &file_stem(path), &name),
        "ltcues" => {
            let bytes =
                std::fs::read(path).map_err(|error| format!("no se pudo leer {name}: {error}"))?;
            import_ltcues(&bytes, &name)
        }
        "alp" => Err(
            "Los Live Packs (.alp) son un formato cerrado de Ableton y no se pueden leer: \
             abre el pack en Ableton y arrastra aquí los clips (.alc) o la sesión (.als)."
                .to_string(),
        ),
        other => Err(format!("formato no reconocido: .{other}")),
    }
}

/// `.ltcues` (D14): lectura tolerante. Una acción, un item o una regla que esta
/// versión no entiende se omite con un aviso en lugar de hundir el pack; un
/// `version` mayor se lee igual y avisa. Los ids de los items se renuevan para
/// que importar no pise lo que ya hay en la biblioteca.
pub fn import_ltcues(bytes: &[u8], file: &str) -> Result<CueImportPreview, String> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("{file} no es un pack de cues válido: {error}"))?;
    if value.get("format").and_then(serde_json::Value::as_str) != Some(CUE_PACK_FORMAT) {
        return Err(format!("{file} no es un pack de cues de LibreTracks"));
    }
    let mut preview = CueImportPreview::default();
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1) as u32;
    if version > CUE_PACK_VERSION {
        preview
            .warnings
            .push(warning("newerVersion", file, version as usize, ""));
    }

    let mut skipped_actions = 0usize;
    let mut skipped_items = 0usize;
    let mut id_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let raw_items = value
        .get_mut("items")
        .and_then(serde_json::Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    for mut raw in raw_items {
        if let Some(actions) = raw
            .pointer_mut("/body/actions")
            .and_then(serde_json::Value::as_array_mut)
        {
            let before = actions.len();
            actions.retain(|action| serde_json::from_value::<PortableAction>(action.clone()).is_ok());
            skipped_actions += before - actions.len();
        }
        match serde_json::from_value::<CueItem>(raw) {
            Ok(mut item) => {
                let fresh = new_entry_id("item");
                id_map.insert(std::mem::replace(&mut item.id, fresh.clone()), fresh);
                preview.items.push(item);
            }
            Err(_) => skipped_items += 1,
        }
    }
    let raw_rules = value
        .get_mut("rules")
        .and_then(serde_json::Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    for raw in raw_rules {
        match serde_json::from_value::<PlacementRule>(raw) {
            Ok(mut rule) => {
                rule.item_ids = rule
                    .item_ids
                    .iter()
                    .filter_map(|id| id_map.get(id).cloned())
                    .collect();
                if !rule.item_ids.is_empty() {
                    preview.rules.push(rule);
                }
            }
            Err(_) => skipped_items += 1,
        }
    }
    if let Some(scenes) = value.get("scenes") {
        preview.scenes = serde_json::from_value(scenes.clone()).unwrap_or_default();
    }
    preview.pack_name = value
        .get("name")
        .and_then(serde_json::Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(str::to_string);
    if skipped_actions > 0 {
        preview
            .warnings
            .push(warning("unknownActionsSkipped", file, skipped_actions, ""));
    }
    if skipped_items > 0 {
        preview
            .warnings
            .push(warning("unknownItemsSkipped", file, skipped_items, ""));
    }
    Ok(preview)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string()
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string()
}

// ---------------------------------------------------------------------------
// Ableton
// ---------------------------------------------------------------------------

/// El MIDI de Ableton (pulsos) como items y reglas deducidas de los locators.
fn ableton_preview(
    scan: &AbletonCueScan,
    stem: &str,
    file: &str,
) -> Result<CueImportPreview, String> {
    let mut preview = CueImportPreview::default();
    if scan.session_clips_skipped > 0 {
        preview.warnings.push(warning(
            "sessionClipsSkipped",
            file,
            scan.session_clips_skipped,
            "",
        ));
    }
    if scan.clips.is_empty() {
        return Err(format!("{file} no contiene clips MIDI en el Arrangement"));
    }

    // Un item por clip distinto; clips con los mismos eventos en la misma
    // pista se funden y suman posiciones.
    struct Fused {
        item: CueItem,
        positions: Vec<f64>,
    }
    let mut fused: Vec<Fused> = Vec::new();
    for clip in &scan.clips {
        let events: Vec<PortableMidiEvent> = clip
            .item
            .events
            .iter()
            .map(|event| PortableMidiEvent {
                at: MusicalTime::Quarters {
                    count: event.at_seconds.max(0.0),
                },
                // D11: Ableton no guarda el canal en el clip, lo pone la pista.
                channel: None,
                kind: portable_kind_in_beats(&event.kind),
            })
            .collect();
        let track_name = clip.track_name.clone().unwrap_or_default();
        let existing = fused.iter_mut().find(|candidate| {
            candidate.item.destination.as_ref().map(|d| d.track_name.as_str())
                == Some(track_name.as_str())
                && matches!(&candidate.item.body, CueBody::Midi { events: other, .. } if *other == events)
        });
        match existing {
            Some(found) => found.positions.push(clip.item.position_seconds),
            None => {
                let name = if clip.item.name.trim().is_empty() {
                    stem.to_string()
                } else {
                    clip.item.name.clone()
                };
                fused.push(Fused {
                    item: CueItem {
                        id: new_entry_id("item"),
                        name,
                        group: track_name.clone(),
                        color: None,
                        body: CueBody::Midi { events, lead: None },
                        destination: Some(MidiDestination {
                            track_name,
                            port: clip.port.clone(),
                            channel: clip.channel,
                        }),
                    },
                    positions: vec![clip.item.position_seconds],
                });
            }
        }
    }

    // Reglas (D10): cada posición cerca de un locator es un ancla de sección.
    // Sin sección reconocida en el nombre del locator, `SectionText`.
    let mut section_counts: Vec<(Option<PortableSection>, String, usize)> = Vec::new();
    let mut locator_keys: Vec<(Option<PortableSection>, String, usize)> = Vec::new();
    for (name, _) in &scan.locators {
        let section = canonical_section(name).map(PortableSection::from);
        let key_text = name.trim().to_lowercase();
        let nth = match section_counts
            .iter_mut()
            .find(|(s, text, _)| *s == section && (section.is_some() || *text == key_text))
        {
            Some(entry) => {
                entry.2 += 1;
                entry.2
            }
            None => {
                section_counts.push((section, key_text.clone(), 1));
                1
            }
        };
        locator_keys.push((section, key_text, nth));
    }
    let total_of = |section: Option<PortableSection>, text: &str| {
        section_counts
            .iter()
            .find(|(s, t, _)| *s == section && (section.is_some() || t == text))
            .map(|entry| entry.2)
            .unwrap_or(0)
    };

    for entry in &fused {
        // (sección o texto, aparición, desplazamiento en pulsos)
        let mut hits: Vec<(Option<PortableSection>, String, usize, f64)> = Vec::new();
        for position in &entry.positions {
            let nearest = scan
                .locators
                .iter()
                .enumerate()
                .map(|(index, (_, beat))| (index, position - beat))
                .filter(|(_, diff)| diff.abs() <= LOCATOR_TOLERANCE_BEATS)
                .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()));
            if let Some((index, diff)) = nearest {
                let (section, text, nth) = &locator_keys[index];
                let offset = if diff.abs() < 1e-6 { 0.0 } else { diff };
                hits.push((*section, text.clone(), *nth, offset));
            }
        }
        // Agrupa por ancla: si el item cae en TODAS las apariciones de una
        // sección con el mismo desplazamiento, una sola regla `All`.
        let mut done = vec![false; hits.len()];
        for index in 0..hits.len() {
            if done[index] {
                continue;
            }
            let (section, text, _, offset) = hits[index].clone();
            let same: Vec<usize> = (0..hits.len())
                .filter(|&other| {
                    hits[other].0 == section
                        && (section.is_some() || hits[other].1 == text)
                        && (hits[other].3 - offset).abs() < 1e-9
                })
                .collect();
            let total = total_of(section, &text);
            let covers_all = total > 1 && same.len() == total;
            let anchor_for = |nth: usize| match section {
                Some(section) => Anchor::Section {
                    section,
                    occurrence: if covers_all {
                        Occurrence::All
                    } else {
                        Occurrence::Nth { n: nth.min(255) as u8 }
                    },
                },
                None => Anchor::SectionText { text: text.clone() },
            };
            if covers_all || section.is_none() {
                for &other in &same {
                    done[other] = true;
                }
                preview.rules.push(rule(&entry.item.id, anchor_for(hits[index].2), offset));
            } else {
                done[index] = true;
                preview.rules.push(rule(&entry.item.id, anchor_for(hits[index].2), offset));
            }
        }
    }
    preview.items = fused.into_iter().map(|entry| entry.item).collect();
    Ok(preview)
}

fn rule(item_id: &str, anchor: Anchor, offset_beats: f64) -> PlacementRule {
    PlacementRule {
        id: new_entry_id("rule"),
        item_ids: vec![item_id.to_string()],
        anchor,
        offset: MusicalTime::Quarters {
            count: offset_beats,
        },
    }
}

/// Un evento cuyo tiempo y duraciones ya están en pulsos.
fn portable_kind_in_beats(kind: &MidiEventKind) -> PortableMidiKind {
    let beats = |count: f64| MusicalTime::Quarters {
        count: count.max(0.0),
    };
    match kind {
        MidiEventKind::Note {
            note,
            velocity,
            duration_seconds,
        } => PortableMidiKind::Note {
            note: *note,
            velocity: *velocity,
            duration: beats(*duration_seconds),
        },
        MidiEventKind::ControlChange { controller, value } => PortableMidiKind::ControlChange {
            controller: *controller,
            value: *value,
        },
        MidiEventKind::ProgramChange { program } => {
            PortableMidiKind::ProgramChange { program: *program }
        }
        MidiEventKind::ControlCurve {
            controller,
            from_value,
            to_value,
            duration_seconds,
        } => PortableMidiKind::ControlCurve {
            controller: *controller,
            from_value: *from_value,
            to_value: *to_value,
            duration: beats(*duration_seconds),
        },
    }
}

// ---------------------------------------------------------------------------
// Standard MIDI File
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Division {
    /// Pulsos por negra.
    Ppq(u16),
    /// Ticks por segundo (fotogramas por segundo x ticks por fotograma).
    Smpte(f64),
}

#[derive(Debug, Clone, PartialEq)]
enum SmfMessage {
    NoteOn { channel: u8, note: u8, velocity: u8 },
    NoteOff { channel: u8, note: u8 },
    ControlChange { channel: u8, controller: u8, value: u8 },
    ProgramChange { channel: u8, program: u8 },
}

#[derive(Debug, Default)]
struct SmfTrack {
    name: Option<String>,
    /// (tick absoluto, mensaje).
    messages: Vec<(u64, SmfMessage)>,
    sysex: usize,
    unsupported: usize,
    end_tick: u64,
}

#[derive(Debug)]
struct Smf {
    division: Division,
    tracks: Vec<SmfTrack>,
}

fn read_vlq(bytes: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut value: u64 = 0;
    for _ in 0..4 {
        let byte = *bytes.get(*pos).ok_or("fichero MIDI cortado")?;
        *pos += 1;
        value = (value << 7) | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err("longitud variable inválida en el fichero MIDI".to_string())
}

fn parse_smf(bytes: &[u8]) -> Result<Smf, String> {
    if bytes.len() < 14 || &bytes[0..4] != b"MThd" {
        return Err("no es un fichero MIDI estándar (falta la cabecera MThd)".to_string());
    }
    let header_len = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if header_len < 6 || bytes.len() < 8 + header_len {
        return Err("cabecera MIDI inválida".to_string());
    }
    let format = u16::from_be_bytes([bytes[8], bytes[9]]);
    let track_count = u16::from_be_bytes([bytes[10], bytes[11]]);
    let raw_division = u16::from_be_bytes([bytes[12], bytes[13]]);
    if format > 1 {
        return Err("solo se leen ficheros MIDI de formato 0 y 1".to_string());
    }
    let division = if raw_division & 0x8000 == 0 {
        if raw_division == 0 {
            return Err("división de tiempo MIDI inválida".to_string());
        }
        Division::Ppq(raw_division)
    } else {
        // Byte alto: fotogramas por segundo en complemento a dos (-24, -25,
        // -29 (29,97), -30); byte bajo: ticks por fotograma.
        let fps = match -(((raw_division >> 8) as u8) as i8) {
            29 => 29.97,
            other => f64::from(other),
        };
        let ticks = f64::from(raw_division & 0xff);
        if fps <= 0.0 || ticks <= 0.0 {
            return Err("división SMPTE inválida".to_string());
        }
        Division::Smpte(fps * ticks)
    };

    let mut pos = 8 + header_len;
    let mut tracks = Vec::new();
    while pos + 8 <= bytes.len() && tracks.len() < usize::from(track_count) {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_be_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]])
            as usize;
        let start = pos + 8;
        let end = start.saturating_add(len).min(bytes.len());
        pos = end;
        if id != b"MTrk" {
            continue;
        }
        tracks.push(parse_smf_track(&bytes[start..end])?);
    }
    if tracks.is_empty() {
        return Err("el fichero MIDI no tiene pistas".to_string());
    }
    Ok(Smf { division, tracks })
}

fn parse_smf_track(data: &[u8]) -> Result<SmfTrack, String> {
    let mut track = SmfTrack::default();
    let mut pos = 0usize;
    let mut tick: u64 = 0;
    let mut running: Option<u8> = None;
    while pos < data.len() {
        tick += read_vlq(data, &mut pos)?;
        let first = *data.get(pos).ok_or("fichero MIDI cortado")?;
        let status = if first & 0x80 != 0 {
            pos += 1;
            first
        } else {
            running.ok_or("fichero MIDI sin estado previo")?
        };
        match status {
            0xff => {
                let kind = *data.get(pos).ok_or("fichero MIDI cortado")?;
                pos += 1;
                let len = read_vlq(data, &mut pos)? as usize;
                let body = data.get(pos..pos + len).ok_or("fichero MIDI cortado")?;
                pos += len;
                match kind {
                    0x03 if track.name.is_none() => {
                        let name = String::from_utf8_lossy(body).trim().to_string();
                        track.name = Some(name).filter(|name| !name.is_empty());
                    }
                    0x2f => break,
                    _ => {}
                }
            }
            0xf0 | 0xf7 => {
                let len = read_vlq(data, &mut pos)? as usize;
                pos = pos.checked_add(len).ok_or("fichero MIDI cortado")?;
                track.sysex += 1;
            }
            0x80..=0xef => {
                running = Some(status);
                let channel = status & 0x0f;
                let needs_two = !matches!(status & 0xf0, 0xc0 | 0xd0);
                let data1 = *data.get(pos).ok_or("fichero MIDI cortado")?;
                pos += 1;
                let data2 = if needs_two {
                    let value = *data.get(pos).ok_or("fichero MIDI cortado")?;
                    pos += 1;
                    value
                } else {
                    0
                };
                let message = match status & 0xf0 {
                    0x90 if data2 > 0 => Some(SmfMessage::NoteOn {
                        channel,
                        note: data1,
                        velocity: data2,
                    }),
                    0x90 | 0x80 => Some(SmfMessage::NoteOff {
                        channel,
                        note: data1,
                    }),
                    0xb0 => Some(SmfMessage::ControlChange {
                        channel,
                        controller: data1,
                        value: data2,
                    }),
                    0xc0 => Some(SmfMessage::ProgramChange {
                        channel,
                        program: data1,
                    }),
                    _ => None,
                };
                match message {
                    Some(message) => track.messages.push((tick, message)),
                    None => track.unsupported += 1,
                }
            }
            _ => return Err("mensaje MIDI desconocido en el fichero".to_string()),
        }
    }
    track.end_tick = tick;
    Ok(track)
}

fn import_midi_file(bytes: &[u8], stem: &str, file: &str) -> Result<CueImportPreview, String> {
    let smf = parse_smf(bytes)?;
    let mut preview = CueImportPreview::default();
    let musical_tracks: Vec<&SmfTrack> = smf
        .tracks
        .iter()
        .filter(|track| !track.messages.is_empty())
        .collect();
    let sysex: usize = smf.tracks.iter().map(|track| track.sysex).sum();
    let unsupported: usize = smf.tracks.iter().map(|track| track.unsupported).sum();
    if sysex > 0 {
        preview.warnings.push(warning("sysexSkipped", file, sysex, ""));
    }
    if unsupported > 0 {
        preview
            .warnings
            .push(warning("unsupportedMessages", file, unsupported, ""));
    }
    let many = musical_tracks.len() > 1;
    for (index, track) in musical_tracks.iter().enumerate() {
        let name = match (&track.name, many) {
            (Some(name), _) => name.clone(),
            (None, true) => format!("{stem} {}", index + 1),
            (None, false) => stem.to_string(),
        };
        let tick_time = |tick: u64| -> MusicalTime {
            match smf.division {
                Division::Ppq(ppq) => MusicalTime::Quarters {
                    count: tick as f64 / f64::from(ppq),
                },
                Division::Smpte(per_second) => MusicalTime::Seconds {
                    seconds: tick as f64 / per_second,
                },
            }
        };
        // D11: con un solo canal en la pista se descarta (manda el de la
        // pista MIDI de destino); con varios se conserva por evento.
        let mut channels: Vec<u8> = track
            .messages
            .iter()
            .map(|(_, message)| message_channel(message))
            .collect();
        channels.sort_unstable();
        channels.dedup();
        let keep_channel = channels.len() > 1;
        let channel_of = |message: &SmfMessage| keep_channel.then(|| message_channel(message) + 1);

        let mut events = Vec::new();
        // Notas abiertas por (canal, nota): índices en `events`.
        let mut open: Vec<(u8, u8, usize, u64)> = Vec::new();
        for (tick, message) in &track.messages {
            match message {
                SmfMessage::NoteOn {
                    channel,
                    note,
                    velocity,
                } => {
                    open.push((*channel, *note, events.len(), *tick));
                    events.push(PortableMidiEvent {
                        at: tick_time(*tick),
                        channel: channel_of(message),
                        kind: PortableMidiKind::Note {
                            note: *note,
                            velocity: *velocity,
                            duration: MusicalTime::zero(),
                        },
                    });
                }
                SmfMessage::NoteOff { channel, note } => {
                    if let Some(at) = open
                        .iter()
                        .position(|(c, n, _, _)| c == channel && n == note)
                    {
                        let (_, _, event_index, start) = open.remove(at);
                        set_note_duration(
                            &mut events[event_index],
                            diff_time(smf.division, start, *tick),
                        );
                    }
                }
                SmfMessage::ControlChange {
                    controller, value, ..
                } => events.push(PortableMidiEvent {
                    at: tick_time(*tick),
                    channel: channel_of(message),
                    kind: PortableMidiKind::ControlChange {
                        controller: *controller,
                        value: *value,
                    },
                }),
                SmfMessage::ProgramChange { program, .. } => events.push(PortableMidiEvent {
                    at: tick_time(*tick),
                    channel: channel_of(message),
                    kind: PortableMidiKind::ProgramChange { program: *program },
                }),
            }
        }
        // Notas que nadie cerró duran hasta el final de la pista.
        for (_, _, event_index, start) in open {
            set_note_duration(
                &mut events[event_index],
                diff_time(smf.division, start, track.end_tick),
            );
        }
        preview.items.push(CueItem {
            id: new_entry_id("item"),
            name,
            group: stem.to_string(),
            color: None,
            body: CueBody::Midi { events, lead: None },
            destination: None,
        });
    }
    if preview.items.is_empty() {
        return Err(format!("{file} no contiene notas ni mensajes MIDI importables"));
    }
    Ok(preview)
}

fn message_channel(message: &SmfMessage) -> u8 {
    match message {
        SmfMessage::NoteOn { channel, .. }
        | SmfMessage::NoteOff { channel, .. }
        | SmfMessage::ControlChange { channel, .. }
        | SmfMessage::ProgramChange { channel, .. } => *channel,
    }
}

fn diff_time(division: Division, from: u64, to: u64) -> MusicalTime {
    let ticks = to.saturating_sub(from) as f64;
    match division {
        Division::Ppq(ppq) => MusicalTime::Quarters {
            count: ticks / f64::from(ppq),
        },
        Division::Smpte(per_second) => MusicalTime::Seconds {
            seconds: ticks / per_second,
        },
    }
}

fn set_note_duration(event: &mut PortableMidiEvent, new_duration: MusicalTime) {
    if let PortableMidiKind::Note { duration, .. } = &mut event.kind {
        *duration = new_duration;
    }
}

#[cfg(test)]
#[path = "cue_import_tests.rs"]
mod tests;
