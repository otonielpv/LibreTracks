//! Versión de referencia de una canción o sesión (plan `reference-mode`).
//!
//! Una referencia es la sesión «aplanada»: cada canción es un único WAV con su
//! mezcla, y se conserva todo lo que no es audio (regiones, marcas, tempos,
//! compases, tonalidades, letra, pistas MIDI y vídeo). Este módulo es la parte
//! pura: dado un `Song` y los WAV ya renderizados, devuelve el `Song` derivado.
//! No toca disco ni el motor; el render y el empaquetado viven en la app.

use libretracks_core::{
    default_audio_to, Clip, Song, Track, TrackKind,
};
use serde::{Deserialize, Serialize};

/// Versión del bloque `reference` del manifest.
pub const REFERENCE_VERSION: u32 = 1;

/// Id fijo de la pista de audio de la referencia.
pub const REFERENCE_TRACK_ID: &str = "reference-track";

/// Qué hace de un paquete una referencia. Aditivo en los dos manifests: un
/// lector antiguo lo ignora y abre una sesión normal con el WAV, sin bloqueo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceMeta {
    pub version: u32,
    /// Título de la canción o sesión de origen.
    pub source_title: String,
    /// Marca de tiempo (segundos desde epoch, en texto) del render.
    pub rendered_at: String,
}

impl ReferenceMeta {
    pub fn new(source_title: impl Into<String>) -> Self {
        let rendered_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs().to_string())
            .unwrap_or_else(|_| "0".to_string());
        Self {
            version: REFERENCE_VERSION,
            source_title: source_title.into(),
            rendered_at,
        }
    }
}

/// El WAV de la mezcla de una canción.
#[derive(Debug, Clone, PartialEq)]
pub struct ReferenceAudio {
    pub region_id: String,
    /// Ruta del WAV tal y como la guardará el clip (relativa a la sesión).
    pub file_path: String,
    /// Duración real del WAV, en segundos.
    pub duration_seconds: f64,
}

/// El fichero que activa el modo en la carpeta de una sesión.
pub const REFERENCE_FILE_NAME: &str = "reference.json";

/// Escribe `reference.json` en la carpeta de la sesión (atómico).
pub fn write_reference_file(
    song_dir: &std::path::Path,
    meta: &ReferenceMeta,
) -> Result<(), crate::ProjectError> {
    let json = serde_json::to_vec_pretty(meta)?;
    crate::write_file_atomically(&song_dir.join(REFERENCE_FILE_NAME), &json)?;
    Ok(())
}

/// Lee `reference.json`. Ausente o ilegible = sesión normal: un fichero
/// estropeado nunca debe dejar a alguien sin poder abrir su sesión.
pub fn read_reference_file(song_dir: &std::path::Path) -> Option<ReferenceMeta> {
    let json = std::fs::read(song_dir.join(REFERENCE_FILE_NAME)).ok()?;
    serde_json::from_slice(&json).ok()
}

/// Una canción de referencia dentro de una sesión normal (se importó un `.ltpkg`
/// de referencia). Solo esa región queda en solo lectura; el resto de la sesión
/// se edita como siempre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceRegion {
    pub region_id: String,
    pub source_title: String,
    #[serde(default)]
    pub rendered_at: String,
}

/// Fichero hermano de `reference.json` con las canciones bloqueadas.
pub const REFERENCE_REGIONS_FILE_NAME: &str = "reference-regions.json";

pub fn write_reference_regions(
    song_dir: &std::path::Path,
    regions: &[ReferenceRegion],
) -> Result<(), crate::ProjectError> {
    let path = song_dir.join(REFERENCE_REGIONS_FILE_NAME);
    if regions.is_empty() {
        let _ = std::fs::remove_file(path);
        return Ok(());
    }
    crate::write_file_atomically(&path, &serde_json::to_vec_pretty(regions)?)?;
    Ok(())
}

/// Ausente o ilegible = ninguna canción bloqueada.
pub fn read_reference_regions(song_dir: &std::path::Path) -> Vec<ReferenceRegion> {
    std::fs::read(song_dir.join(REFERENCE_REGIONS_FILE_NAME))
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

/// El `Song` de referencia: sin pistas de audio originales, con una pista
/// «Referencia» que lleva un clip por canción en su región. Regiones, marcas,
/// tempos, compases, letra, MIDI y vídeo quedan igual.
///
/// Dos campos de región dejan de aplicar porque ya van horneados en el WAV:
/// la transposición y el warp (volverlos a aplicar sobre la mezcla la
/// transpondría dos veces).
pub fn build_reference_song(song: &Song, audio: &[ReferenceAudio], reference_track_name: &str) -> Song {
    let mut reference = song.clone();

    // Fuera todo lo que produce audio; MIDI y vídeo se quedan. Una pista
    // conservada que colgaba de una carpeta se queda sin padre.
    reference
        .tracks
        .retain(|track| !track.kind.reaches_audio_engine());
    for track in &mut reference.tracks {
        track.parent_track_id = None;
        track.song_region_id = track
            .song_region_id
            .take()
            .filter(|id| song.regions.iter().any(|region| &region.id == id));
    }
    reference.clips.clear();

    let mut clips = Vec::with_capacity(audio.len());
    for item in audio {
        let Some(region) = song.regions.iter().find(|region| region.id == item.region_id) else {
            continue;
        };
        clips.push(Clip { owner_region_id: None,
            id: format!("reference-clip-{}", item.region_id),
            track_id: REFERENCE_TRACK_ID.to_string(),
            file_path: item.file_path.clone(),
            timeline_start_seconds: region.start_seconds,
            source_start_seconds: 0.0,
            duration_seconds: item.duration_seconds,
            gain: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        });
    }
    reference.clips = clips;
    reference.tracks.insert(0, reference_track(reference_track_name));

    for region in &mut reference.regions {
        region.transpose_semitones = 0;
        region.warp_enabled = false;
        region.warp_source_bpm = None;
    }
    reference
}

fn reference_track(name: &str) -> Track {
    Track {
        id: REFERENCE_TRACK_ID.to_string(),
        name: name.to_string(),
        kind: TrackKind::Audio,
        parent_track_id: None,
        volume: 1.0,
        pan: 0.0,
        muted: false,
        solo: false,
        transpose_enabled: false,
        audio_to: default_audio_to(),
        channel_mode: Default::default(),
        color: None,
        auto_created: false,
        midi_port: None,
        midi_channel: 1,
        midi_enabled: true,
        collapsed: false,
        height_offset: None,
        match_aliases: Vec::new(),
        song_region_id: None,
        eq: None,
        guide: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::{MidiClip, SongRegion};

    fn region(id: &str, start: f64, end: f64) -> SongRegion {
        let mut region: SongRegion =
            serde_json::from_value(serde_json::json!({"id": id, "name": id, "startSeconds": start, "endSeconds": end}))
                .expect("region");
        region.key = Some("Dm".into());
        region
    }

    fn track(id: &str, kind: TrackKind, parent: Option<&str>) -> Track {
        let mut track = reference_track(id);
        track.id = id.to_string();
        track.kind = kind;
        track.parent_track_id = parent.map(str::to_string);
        track
    }

    fn song() -> Song {
        serde_json::from_value(serde_json::json!({
            "id": "s", "title": "Set", "artist": null, "key": null,
            "durationSeconds": 120.0, "tracks": [], "clips": [], "sectionMarkers": []
        }))
        .map(|mut song: Song| {
            song.regions = vec![region("a", 0.0, 60.0), region("b", 60.0, 120.0)];
            song.tracks = vec![
                track("folder", TrackKind::Folder, None),
                track("drums", TrackKind::Audio, Some("folder")),
                track("lights", TrackKind::Midi, Some("folder")),
            ];
            song.clips = vec![Clip { owner_region_id: None,
                id: "c1".into(),
                track_id: "drums".into(),
                file_path: "audio/drums.wav".into(),
                timeline_start_seconds: 0.0,
                source_start_seconds: 0.0,
                duration_seconds: 60.0,
                gain: 1.0,
                fade_in_seconds: None,
                fade_out_seconds: None,
                fade_in_curve: None,
                fade_out_curve: None,
                color: None,
            }];
            song.midi_clips = vec![MidiClip {
                id: "m1".into(),
                track_id: "lights".into(),
                timeline_start_seconds: 4.0,
                name: "Look".into(),
                events: vec![],
                color: None,
                lead: None,
                origin: None,
            }];
            song
        })
        .expect("song")
    }

    fn audio() -> Vec<ReferenceAudio> {
        vec![
            ReferenceAudio { region_id: "a".into(), file_path: "audio/reference/01.wav".into(), duration_seconds: 60.0 },
            ReferenceAudio { region_id: "b".into(), file_path: "audio/reference/02.wav".into(), duration_seconds: 60.0 },
        ]
    }

    #[test]
    fn keeps_everything_that_is_not_audio_identical() {
        let source = song();
        let built = build_reference_song(&source, &audio(), "Referencia");
        assert_eq!(built.id, source.id);
        assert_eq!(built.title, source.title);
        assert_eq!(built.bpm, source.bpm);
        assert_eq!(built.time_signature, source.time_signature);
        assert_eq!(built.duration_seconds, source.duration_seconds);
        assert_eq!(built.tempo_markers, source.tempo_markers);
        assert_eq!(built.time_signature_markers, source.time_signature_markers);
        assert_eq!(built.section_markers, source.section_markers);
        assert_eq!(built.regions, source.regions);
        assert_eq!(built.midi_clips, source.midi_clips);
        assert_eq!(built.video_clips, source.video_clips);
    }

    #[test]
    fn drops_original_audio_and_adds_one_reference_clip_per_song() {
        let built = build_reference_song(&song(), &audio(), "Referencia");
        assert!(built.tracks.iter().all(|track| track.kind != TrackKind::Folder));
        assert!(built.tracks.iter().all(|track| track.id != "drums"));
        let audio_tracks: Vec<_> = built.tracks.iter().filter(|track| track.kind == TrackKind::Audio).collect();
        assert_eq!(audio_tracks.len(), 1);
        assert_eq!(audio_tracks[0].name, "Referencia");
        assert_eq!(built.clips.len(), 2);
        assert_eq!(built.clips[0].file_path, "audio/reference/01.wav");
        assert_eq!(built.clips[0].timeline_start_seconds, 0.0);
        assert_eq!(built.clips[1].file_path, "audio/reference/02.wav");
        assert_eq!(built.clips[1].timeline_start_seconds, 60.0);
        assert!(built.clips.iter().all(|clip| clip.track_id == REFERENCE_TRACK_ID));
    }

    #[test]
    fn midi_track_survives_without_its_removed_folder() {
        let built = build_reference_song(&song(), &audio(), "Referencia");
        let lights = built.tracks.iter().find(|track| track.id == "lights").expect("midi track");
        assert_eq!(lights.parent_track_id, None);
    }

    #[test]
    fn transpose_and_warp_are_baked_so_they_are_reset() {
        let mut source = song();
        source.regions[0].transpose_semitones = 3;
        source.regions[0].warp_enabled = true;
        source.regions[0].warp_source_bpm = Some(100.0);
        let built = build_reference_song(&source, &audio(), "Referencia");
        assert_eq!(built.regions[0].transpose_semitones, 0);
        assert!(!built.regions[0].warp_enabled);
        assert_eq!(built.regions[0].warp_source_bpm, None);
        assert_eq!(built.regions[0].key, source.regions[0].key);
    }

    #[test]
    fn the_reference_file_round_trips_and_a_broken_one_is_a_normal_session() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(read_reference_file(dir.path()), None);
        let meta = ReferenceMeta::new("Set");
        write_reference_file(dir.path(), &meta).expect("write");
        assert_eq!(read_reference_file(dir.path()), Some(meta));
        std::fs::write(dir.path().join(REFERENCE_FILE_NAME), b"{ no es json").expect("break");
        assert_eq!(read_reference_file(dir.path()), None);
    }

    #[test]
    fn reference_regions_round_trip_and_an_empty_list_removes_the_file() {
        let dir = tempfile::tempdir().expect("dir");
        assert!(read_reference_regions(dir.path()).is_empty());
        let regions = vec![ReferenceRegion { region_id: "r1".into(), source_title: "Digno".into(), rendered_at: String::new() }];
        write_reference_regions(dir.path(), &regions).expect("write");
        assert_eq!(read_reference_regions(dir.path()), regions);
        write_reference_regions(dir.path(), &[]).expect("clear");
        assert!(!dir.path().join(REFERENCE_REGIONS_FILE_NAME).exists());
    }

    #[test]
    fn a_region_without_audio_gets_no_clip() {
        let built = build_reference_song(&song(), &audio()[..1], "Referencia");
        assert_eq!(built.clips.len(), 1);
    }
}
