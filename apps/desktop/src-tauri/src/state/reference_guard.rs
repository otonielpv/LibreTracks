//! Guardia del modo referencia (plan `reference-mode`, paso 02).
//!
//! Una sesión abierta desde un paquete de referencia (`reference.json` en su
//! carpeta) solo admite añadir y editar cues, clips MIDI y automatizaciones. El
//! bloqueo está en el backend, en tres barreras que no dependen unas de otras:
//!
//! 1. **Datos** ([`check`]): compara el `Song` anterior con el nuevo en
//!    `persist_song_update_internal`, por donde pasan todas las ediciones (UI,
//!    red, remote, MCP, deshacer). Es una comparación por diferencias, así que
//!    un comando nuevo no puede saltársela aunque nadie lo haya clasificado.
//! 2. **Cues** ([`check_cues`]): ninguna cue puede tocar la mezcla de pistas de
//!    audio (en una referencia no existen: van horneadas en el WAV).
//! 3. **Comandos** ([`command_allowed`]): lista de `scripts/link-commands.json`
//!    para lo que no pasa por el `Song` (importar audio, renderizar, borrar de
//!    la biblioteca...). Se aplica en el `invoke_handler` de Tauri y en
//!    `handle_invoke` (red, remote, MCP).
//!
//! Permitido en el `Song`: pistas MIDI (alta, baja, nombre, color, ruta,
//! habilitada) y sus clips. Todo lo demás devuelve
//! `DesktopError::ReferenceReadOnly`.

use std::sync::atomic::{AtomicBool, Ordering};

use libretracks_core::{AutomationAction, AutomationCue, Song, TrackKind};
use libretracks_project::reference::ReferenceRegion;

use crate::infra::error::DesktopError;
use crate::link::proxy_dispatch::{reference_allows, REFERENCE_BLOCKED};

/// Espejo global de «la sesión abierta es de referencia», para el punto de
/// control de comandos (que no tiene el candado de la sesión a mano). Solo hay
/// una sesión viva; la fuente de verdad es `DesktopSession.reference`.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn set_active(active: bool) {
    ACTIVE.store(active, Ordering::Release);
}

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// El `Song` sin lo que el modo deja editar.
fn without_editable(song: &Song) -> Song {
    let mut stripped = song.clone();
    stripped.tracks.retain(|track| track.kind != TrackKind::Midi);
    stripped.midi_clips.clear();
    stripped
}

/// Qué familia cambió, para el mensaje (la primera que difiera).
fn first_difference(previous: &Song, next: &Song) -> &'static str {
    if previous.tracks != next.tracks {
        "tracks"
    } else if previous.clips != next.clips {
        "clips"
    } else if previous.regions != next.regions {
        "regions"
    } else if previous.section_markers != next.section_markers {
        "markers"
    } else if previous.tempo_markers != next.tempo_markers
        || previous.time_signature_markers != next.time_signature_markers
        || previous.bpm != next.bpm
        || previous.time_signature != next.time_signature
    {
        "tempo"
    } else if previous.video_clips != next.video_clips {
        "video"
    } else {
        "song"
    }
}

/// Barrera de datos: rechaza cualquier diferencia fuera de lo permitido.
pub fn check(previous: &Song, next: &Song) -> Result<(), DesktopError> {
    let (before, after) = (without_editable(previous), without_editable(next));
    if before == after {
        return Ok(());
    }
    Err(DesktopError::ReferenceReadOnly {
        what: first_difference(&before, &after).to_string(),
    })
}

/// Barrera de cues: una acción que cambia la mezcla de audio no cabe aquí.
pub fn check_cues(cues: &[AutomationCue]) -> Result<(), DesktopError> {
    for cue in cues {
        for action in &cue.actions {
            let mut probe = action.clone();
            if matches!(
                probe,
                AutomationAction::ApplyScene { .. } | AutomationAction::SetSongVolume { .. }
            ) || probe.track_id_mut().is_some() {
                return Err(DesktopError::ReferenceReadOnly {
                    what: "mix".to_string(),
                });
            }
        }
    }
    Ok(())
}

/// Intervalos `[inicio, fin)` de las canciones bloqueadas, según `song`.
fn locked_ranges(locked: &[ReferenceRegion], song: &Song) -> Vec<(f64, f64)> {
    locked
        .iter()
        .filter_map(|entry| song.regions.iter().find(|region| region.id == entry.region_id))
        .map(|region| (region.start_seconds, region.end_seconds))
        .collect()
}

fn overlaps(ranges: &[(f64, f64)], start: f64, end: f64) -> bool {
    ranges
        .iter()
        .any(|&(from, to)| start < to && end.max(start + f64::EPSILON) > from)
}

fn at(ranges: &[(f64, f64)], seconds: f64) -> bool {
    ranges.iter().any(|&(from, to)| seconds >= from && seconds < to)
}

/// Lo que hay dentro de las canciones bloqueadas, para compararlo antes y
/// después: clips de audio, marcas, tempos, compases y vídeo.
fn locked_content(song: &Song, ranges: &[(f64, f64)]) -> String {
    let mut clips: Vec<_> = song
        .clips
        .iter()
        .filter(|c| overlaps(ranges, c.timeline_start_seconds, c.timeline_start_seconds + c.duration_seconds))
        .collect();
    clips.sort_by(|a, b| a.id.cmp(&b.id));
    let mut markers: Vec<_> = song.section_markers.iter().filter(|m| at(ranges, m.start_seconds)).collect();
    markers.sort_by(|a, b| a.id.cmp(&b.id));
    let mut tempos: Vec<_> = song.tempo_markers.iter().filter(|m| at(ranges, m.start_seconds)).collect();
    tempos.sort_by(|a, b| a.id.cmp(&b.id));
    let mut signatures: Vec<_> = song.time_signature_markers.iter().filter(|m| at(ranges, m.start_seconds)).collect();
    signatures.sort_by(|a, b| a.id.cmp(&b.id));
    let mut video: Vec<_> = song
        .video_clips
        .iter()
        .filter(|c| overlaps(ranges, c.timeline_start_seconds, c.timeline_start_seconds + c.duration_seconds))
        .collect();
    video.sort_by(|a, b| a.id.cmp(&b.id));
    // Separados por familia para poder nombrar la que cambió.
    format!(
        "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
        serde_json::to_string(&clips).unwrap_or_default(),
        serde_json::to_string(&markers).unwrap_or_default(),
        serde_json::to_string(&tempos).unwrap_or_default(),
        serde_json::to_string(&signatures).unwrap_or_default(),
        serde_json::to_string(&video).unwrap_or_default(),
    )
}

/// Barrera de datos de una sesión normal con canciones de referencia: lo que
/// cae dentro de esas canciones no puede cambiar (audio, marcas, tempos,
/// compases, vídeo, la propia región), venga de donde venga la edición. Lo de
/// fuera, y las pistas MIDI y sus clips en todas partes, se edita como siempre.
/// Las pistas que llevan audio bloqueado pueden cambiar de volumen, panorama,
/// mute o nombre, pero no desaparecer ni cambiar de tipo o carpeta.
pub fn check_regions(
    locked: &[ReferenceRegion],
    previous: &Song,
    next: &Song,
) -> Result<(), DesktopError> {
    let refuse = |what: &str| Err(DesktopError::ReferenceReadOnly { what: what.to_string() });
    // Quitar la canción entera (o deshacer su importación) es una decisión
    // legítima: una región que ya no existe deja de estar bloqueada.
    let locked: Vec<ReferenceRegion> = locked
        .iter()
        .filter(|entry| next.regions.iter().any(|r| r.id == entry.region_id))
        .cloned()
        .collect();
    let before_ranges = locked_ranges(&locked, previous);
    if before_ranges.is_empty() {
        return Ok(());
    }

    // La propia región: ni moverla ni renombrarla.
    for entry in &locked {
        let Some(old) = previous.regions.iter().find(|r| r.id == entry.region_id) else { continue };
        if next.regions.iter().find(|r| r.id == entry.region_id) != Some(old) {
            return refuse("regions");
        }
    }
    let after_ranges = locked_ranges(&locked, next);

    let before = locked_content(previous, &before_ranges);
    let after = locked_content(next, &after_ranges);
    if before != after {
        let names = ["clips", "markers", "tempo", "tempo", "video"];
        let index = before
            .split('\u{1}')
            .zip(after.split('\u{1}'))
            .position(|(a, b)| a != b)
            .unwrap_or(0);
        return refuse(names[index]);
    }

    // Una pista con audio bloqueado no se borra ni se mueve de tipo o carpeta.
    for clip in previous.clips.iter().filter(|c| {
        overlaps(&before_ranges, c.timeline_start_seconds, c.timeline_start_seconds + c.duration_seconds)
    }) {
        let old = previous.tracks.iter().find(|t| t.id == clip.track_id);
        let new = next.tracks.iter().find(|t| t.id == clip.track_id);
        match (old, new) {
            (Some(old), Some(new)) if old.kind == new.kind && old.parent_track_id == new.parent_track_id => {}
            (None, _) => {}
            _ => return refuse("tracks"),
        }
    }

    // El tempo base manda hasta el primer marcador: si una canción bloqueada
    // empieza antes, cambiarlo la cambiaría a ella.
    let first_tempo = previous.tempo_markers.iter().map(|m| m.start_seconds).fold(f64::INFINITY, f64::min);
    let first_signature = previous
        .time_signature_markers
        .iter()
        .map(|m| m.start_seconds)
        .fold(f64::INFINITY, f64::min);
    let starts = before_ranges.iter().map(|&(from, _)| from).fold(f64::INFINITY, f64::min);
    if (previous.bpm != next.bpm && starts < first_tempo)
        || (previous.time_signature != next.time_signature && starts < first_signature)
    {
        return refuse("tempo");
    }
    Ok(())
}

/// Barrera de cues con canciones de referencia: dentro de ellas, ninguna cue
/// toca la mezcla de audio (va horneada en el WAV). Fuera, todo vale.
pub fn check_cues_in_regions(
    locked: &[ReferenceRegion],
    song: &Song,
    cues: &[AutomationCue],
) -> Result<(), DesktopError> {
    let ranges = locked_ranges(locked, song);
    let inside: Vec<AutomationCue> = cues
        .iter()
        .filter(|cue| at(&ranges, cue.at_seconds))
        .cloned()
        .collect();
    check_cues(&inside)
}

/// Barrera de comandos para quien llega por red, remote o MCP (`handle_invoke`):
/// solo corre lo que la lista permite; lo no clasificado nace bloqueado.
pub fn proxied_command_allowed(command: &str) -> bool {
    !is_active() || reference_allows(command)
}

/// Barrera de comandos de la propia interfaz (el `invoke_handler` de Tauri).
/// Aquí solo se corta lo bloqueado explícitamente: las órdenes internas de los
/// plugins de Tauri (diálogos, eventos) no son comandos de la aplicación. Que
/// todo comando registrado esté en una de las dos listas lo exige el
/// generador (`npm run gen:link-proxy`) y un test.
pub fn local_command_blocked(command: &str) -> bool {
    is_active() && REFERENCE_BLOCKED.contains(&command)
}

/// Envuelve el manejador de comandos de Tauri con la barrera de comandos.
pub fn gate<R: tauri::Runtime>(
    inner: impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let command = invoke.message.command().to_string();
        if local_command_blocked(&command) {
            invoke
                .resolver
                .reject(blocked_command_error(&command).to_string());
            return true;
        }
        super::command_guard::run(&command, invoke, &inner)
    }
}

/// El error que recibe quien llama a un comando bloqueado.
pub fn blocked_command_error(command: &str) -> DesktopError {
    DesktopError::ReferenceReadOnly {
        what: format!("command:{command}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::{Clip, MidiClip, Track};

    fn track(id: &str, kind: TrackKind) -> Track {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "kind": match kind {
                TrackKind::Midi => "midi", TrackKind::Audio => "audio",
                TrackKind::Folder => "folder", TrackKind::Video => "video" },
            "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false, "audioTo": "master"
        }))
        .unwrap()
    }

    fn song() -> Song {
        let mut song: Song = serde_json::from_value(serde_json::json!({
            "id": "s", "title": "Set", "durationSeconds": 60.0, "tracks": [], "clips": [], "sectionMarkers": [],
            "regions": [{"id": "a", "name": "A", "startSeconds": 0.0, "endSeconds": 60.0}]
        }))
        .unwrap();
        song.tracks = vec![track("ref", TrackKind::Audio), track("lights", TrackKind::Midi)];
        song.clips = vec![Clip { owner_region_id: None,
            id: "c".into(), track_id: "ref".into(), file_path: "audio/reference/01.wav".into(),
            timeline_start_seconds: 0.0, source_start_seconds: 0.0, duration_seconds: 60.0, gain: 1.0,
            fade_in_seconds: None, fade_out_seconds: None, fade_in_curve: None, fade_out_curve: None, color: None,
        }];
        song
    }

    fn midi_clip(id: &str, at: f64) -> MidiClip {
        MidiClip {
            id: id.into(), track_id: "lights".into(), timeline_start_seconds: at, name: id.into(),
            events: vec![], color: None, lead: None, origin: None,
        }
    }

    #[test]
    fn midi_tracks_and_clips_may_change() {
        let before = song();
        let mut after = before.clone();
        after.midi_clips.push(midi_clip("m1", 4.0));
        after.tracks.push(track("more", TrackKind::Midi));
        after.tracks[1].name = "Renamed".into();
        after.tracks[1].color = Some("#ff0000".into());
        after.tracks[1].midi_enabled = false;
        assert!(check(&before, &after).is_ok());
        // ...y quitarlas.
        assert!(check(&after, &before).is_ok());
    }

    #[test]
    fn every_other_family_is_refused_with_its_name() {
        let before = song();
        let cases: Vec<(&str, Box<dyn Fn(&mut Song)>)> = vec![
            ("tracks", Box::new(|s| s.tracks[0].volume = 0.5)),
            ("tracks", Box::new(|s| s.tracks.push(track("new", TrackKind::Audio)))),
            ("clips", Box::new(|s| s.clips[0].gain = 0.5)),
            ("clips", Box::new(|s| s.clips.clear())),
            ("regions", Box::new(|s| s.regions[0].end_seconds = 30.0)),
            ("markers", Box::new(|s| s.section_markers.push(libretracks_core::Marker { owner_region_id: None,
                id: "m".into(), name: "x".into(), start_seconds: 1.0, digit: None,
                kind: libretracks_core::MarkerKind::Custom, variant: None, color: None,
                category_override: None, cue_name: None,
            }))),
            ("tempo", Box::new(|s| s.bpm = 90.0)),
            ("tracks", Box::new(|s| s.tracks[1].kind = TrackKind::Audio)),
        ];
        for (what, edit) in cases {
            let mut after = before.clone();
            edit(&mut after);
            match check(&before, &after) {
                Err(DesktopError::ReferenceReadOnly { what: got }) => assert_eq!(got, what),
                other => panic!("{what}: {other:?}"),
            }
        }
    }

    fn two_songs() -> (Song, Vec<ReferenceRegion>) {
        let mut song = song();
        song.regions = serde_json::from_value(serde_json::json!([
            {"id": "a", "name": "A", "startSeconds": 0.0, "endSeconds": 30.0},
            {"id": "b", "name": "B", "startSeconds": 30.0, "endSeconds": 60.0}
        ]))
        .unwrap();
        song.tracks.push(track("normal", TrackKind::Audio));
        song.clips[0].duration_seconds = 30.0;
        let mut second = song.clips[0].clone();
        second.id = "cb".into();
        second.track_id = "normal".into();
        second.timeline_start_seconds = 30.0;
        song.clips.push(second);
        let locked = vec![ReferenceRegion { region_id: "a".into(), source_title: "A".into(), rendered_at: String::new() }];
        (song, locked)
    }

    fn marker(id: &str, at: f64) -> libretracks_core::Marker {
        libretracks_core::Marker { owner_region_id: None,
            id: id.into(), name: id.into(), start_seconds: at, digit: None,
            kind: libretracks_core::MarkerKind::Custom, variant: None, color: None,
            category_override: None, cue_name: None,
        }
    }

    #[test]
    fn a_locked_song_refuses_edits_inside_it_and_allows_the_rest() {
        let (before, locked) = two_songs();
        let refused: Vec<(&str, Box<dyn Fn(&mut Song)>)> = vec![
            ("clips", Box::new(|s| s.clips[0].gain = 0.5)),
            ("clips", Box::new(|s| s.clips[0].timeline_start_seconds = 5.0)),
            ("clips", Box::new(|s| s.clips.retain(|c| c.id != "c"))),
            ("markers", Box::new(|s| s.section_markers.push(marker("m", 10.0)))),
            ("tempo", Box::new(|s| s.tempo_markers.push(libretracks_core::TempoMarker {
                id: "t".into(), start_seconds: 10.0, bpm: 90.0, ramp: false, source_bpm: None,
            }))),
            ("regions", Box::new(|s| s.regions[0].end_seconds = 25.0)),
            ("regions", Box::new(|s| s.regions[0].name = "X".into())),
            ("tracks", Box::new(|s| s.tracks.retain(|t| t.id != "ref"))),
        ];
        for (what, edit) in refused {
            let mut after = before.clone();
            edit(&mut after);
            match check_regions(&locked, &before, &after) {
                Err(DesktopError::ReferenceReadOnly { what: got }) => {
                    // El nombre exacto puede variar si una edición toca dos familias.
                    assert!(!got.is_empty(), "{what}");
                }
                other => panic!("{what}: {other:?}"),
            }
        }
        let allowed: Vec<(&str, Box<dyn Fn(&mut Song)>)> = vec![
            ("clip of the other song", Box::new(|s| s.clips[1].gain = 0.5)),
            ("marker in the other song", Box::new(|s| s.section_markers.push(marker("m", 40.0)))),
            ("tempo in the other song", Box::new(|s| s.tempo_markers.push(libretracks_core::TempoMarker {
                id: "t".into(), start_seconds: 40.0, bpm: 90.0, ramp: false, source_bpm: None,
            }))),
            ("other song region", Box::new(|s| s.regions[1].name = "Otra".into())),
            ("reference track fader", Box::new(|s| s.tracks[0].volume = 0.5)),
            ("midi clip inside the locked song", Box::new(|s| s.midi_clips.push(midi_clip("m1", 4.0)))),
            ("new audio track", Box::new(|s| s.tracks.push(track("n2", TrackKind::Audio)))),
        ];
        for (what, edit) in allowed {
            let mut after = before.clone();
            edit(&mut after);
            assert!(check_regions(&locked, &before, &after).is_ok(), "{what}");
        }
    }

    #[test]
    fn removing_the_whole_locked_song_is_allowed() {
        let (before, locked) = two_songs();
        let mut after = before.clone();
        after.regions.retain(|r| r.id != "a");
        after.clips.retain(|c| c.id != "c");
        assert!(check_regions(&locked, &before, &after).is_ok());
    }

    #[test]
    fn the_base_tempo_is_locked_only_when_it_governs_a_locked_song() {
        let (before, locked) = two_songs();
        let mut after = before.clone();
        after.bpm = 100.0;
        assert!(check_regions(&locked, &before, &after).is_err());
        let mut with_marker = before.clone();
        with_marker.tempo_markers.push(libretracks_core::TempoMarker { id: "t0".into(), start_seconds: 0.0, bpm: 80.0, ramp: false, source_bpm: None });
        let mut changed = with_marker.clone();
        changed.bpm = 100.0;
        // Un marcador en 0 ya manda: el tempo base no afecta a la canción bloqueada.
        assert!(check_regions(&locked, &with_marker, &changed).is_ok());
    }

    #[test]
    fn cues_with_a_mix_action_are_refused_only_inside_a_locked_song() {
        let (song, locked) = two_songs();
        let cue = |at: f64| AutomationCue {
            id: "c".into(), name: "c".into(), at_seconds: at, enabled: true, max_runs: None,
            actions: vec![AutomationAction::SetTrackMute { track_id: "t".into(), muted: true }],
            lead: None, origin: None,
        };
        assert!(check_cues_in_regions(&locked, &song, &[cue(10.0)]).is_err());
        assert!(check_cues_in_regions(&locked, &song, &[cue(40.0)]).is_ok());
    }

    #[test]
    fn cues_cannot_touch_the_audio_mix() {
        let cue = |actions| AutomationCue {
            id: "c".into(), name: "c".into(), at_seconds: 0.0, enabled: true, max_runs: None,
            actions, lead: None, origin: None,
        };
        assert!(check_cues(&[cue(vec![AutomationAction::Wait { duration_seconds: 1.0 }])]).is_ok());
        assert!(check_cues(&[cue(vec![AutomationAction::SetTrackMute { track_id: "t".into(), muted: true }])]).is_err());
        assert!(check_cues(&[cue(vec![AutomationAction::ApplyScene {
            scene_id: "s".into(), ramp_seconds: None, mode: Default::default(),
        }])]).is_err());
    }
}

impl super::DesktopSession {
    /// Las ediciones en el sitio del motor (`song_mut`) no pasan por la
    /// barrera de datos: en modo referencia solo valen para pistas MIDI.
    /// Se llama ANTES de apilar historial, para no dejar un paso vacío.
    pub(super) fn ensure_reference_track_editable(&self, track_id: &str) -> Result<(), DesktopError> {
        if self.reference.is_none() {
            return Ok(());
        }
        let is_midi = self
            .engine
            .song()
            .and_then(|song| song.tracks.iter().find(|track| track.id == track_id))
            .is_none_or(|track| track.kind == TrackKind::Midi);
        if is_midi {
            Ok(())
        } else {
            Err(DesktopError::ReferenceReadOnly { what: "tracks".to_string() })
        }
    }

    /// Edición en el sitio que una referencia no admite de ninguna manera.
    pub(super) fn ensure_not_reference(&self, what: &str) -> Result<(), DesktopError> {
        if self.reference.is_some() {
            Err(DesktopError::ReferenceReadOnly { what: what.to_string() })
        } else {
            Ok(())
        }
    }
}
