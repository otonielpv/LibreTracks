//! Qué audio de la sesión no está, quién lo usa, y dónde podría estar.
//!
//! LibreTracks **referencia** el audio original en vez de copiarlo (escritorio
//! e iOS hoy; Android con el paso 07). Referenciar tiene un coste conocido: el
//! usuario mueve, renombra o borra el original y se entera en mitad de un
//! directo. Ableton, que es la referencia de producto de este proyecto,
//! referencia por defecto **y** trae un gestor de ficheros que faltan. Una cosa
//! no va sin la otra.
//!
//! Este módulo es el inventario. Deliberadamente **no repara nada**: quien
//! vuelve a enlazar es `DesktopSession::resolve_missing_file`, y siempre
//! porque el usuario lo ha pedido. La búsqueda automática **propone**, nunca
//! enlaza sola — un fichero con el mismo nombre no es necesariamente el mismo
//! fichero, y enlazar el equivocado en silencio es peor que no encontrarlo.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use libretracks_core::medley::clip_owner;
use libretracks_core::{Song, SongRegion};
use serde::Serialize;

use super::resolve_audio_file_path;

/// Un fichero de audio que la sesión referencia y que no está en disco.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MissingMediaEntry {
    /// La ruta tal y como la guarda la sesión: relativa a la carpeta de la
    /// sesión, o absoluta si referencia un original de fuera. Es la clave con
    /// la que `resolve_missing_file` vuelve a enlazar.
    pub file_path: String,
    /// Dónde se esperaba encontrarlo, ya resuelto. Es lo que el usuario
    /// necesita leer para entender qué ha pasado.
    pub expected_path: String,
    pub file_name: String,
    /// Las pistas que lo usan, sin repetir y en orden alfabético. Sin esto la
    /// pantalla dice «falta bateria.wav» y el usuario no sabe qué se va a
    /// quedar mudo.
    pub track_names: Vec<String>,
    /// Cuántos clips lo usan (puede haber varios en la misma pista).
    pub clip_count: usize,
    /// Las canciones que lo usan, en el orden de la sesión. Vacío si ningún
    /// clip cae dentro de una canción. Con un repertorio entero en la sesión,
    /// «falta Click.wav» no dice nada sin esto, y buscar en la carpeta de UNA
    /// canción desempata los nombres que se repiten en todas.
    pub songs: Vec<MissingMediaSong>,
    /// Ficheros con el mismo nombre encontrados en carpetas conocidas.
    /// Propuestas: la interfaz pide confirmación antes de enlazar ninguna.
    pub candidates: Vec<String>,
}

/// Una canción que usa un fichero que falta.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MissingMediaSong {
    pub id: String,
    pub name: String,
}

/// Si un vídeo que falta es un medio que reportar (plan video-mobile, paso 08
/// §2). En escritorio, siempre. En móvil también —allí ya se reproduce—,
/// salvo que la sesión se importara **a propósito** sin sus vídeos: entonces
/// los clips se conservan y llenar de avisos una sesión ligera no ayuda.
pub fn videos_reported(mobile: bool, videos_left_out: bool) -> bool {
    !mobile || !videos_left_out
}

/// La canción en la que cae `seconds`: la que empieza más tarde sin pasarse.
/// Es la regla posicional de `clip_owner`, para los clips de vídeo, que no
/// guardan dueño explícito.
fn region_at(song: &Song, seconds: f64) -> Option<&SongRegion> {
    song.regions
        .iter()
        .filter(|region| region.start_seconds <= seconds + 1e-9 && seconds < region.end_seconds)
        .max_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds))
}

/// Cada fichero que la sesión usa, con la pista y la canción que lo usan: los
/// clips de audio y, si `videos_play_here`, los de vídeo.
fn media_references(
    song: &Song,
    videos_play_here: bool,
) -> impl Iterator<Item = (&str, &str, Option<&SongRegion>)> {
    song.clips
        .iter()
        .map(move |clip| (clip.file_path.as_str(), clip.track_id.as_str(), clip_owner(song, clip)))
        .chain(
            song.video_clips
                .iter()
                .filter(move |_| videos_play_here)
                .map(move |clip| {
                    (
                        clip.file_path.as_str(),
                        clip.track_id.as_str(),
                        region_at(song, clip.timeline_start_seconds),
                    )
                }),
        )
}

/// Carpetas donde tiene sentido buscar un fichero que falta.
///
/// Dos fuentes, y ninguna necesita estado nuevo que persistir:
///
/// 1. **La carpeta de audio de la sesión**, que es donde vive todo lo que se
///    importó copiando.
/// 2. **La carpeta de los stems hermanos que SÍ están.** Si el usuario importó
///    veinte pistas de una carpeta y luego movió una, las otras diecinueve
///    siguen apuntando a esa carpeta: es la «última carpeta de import» sin
///    tener que recordarla en ningún sitio, y sobrevive a reinstalar.
pub fn known_search_dirs(song_dir: &Path, song: &Song) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec![song_dir.join("audio")];
    for (file_path, _, _) in media_references(song, true) {
        let resolved = resolve_audio_file_path(song_dir, file_path);
        // Sólo los que están: la carpeta de uno que falta no nos dice nada.
        if !resolved.is_file() {
            continue;
        }
        if let Some(parent) = resolved.parent() {
            let parent = parent.to_path_buf();
            if !dirs.contains(&parent) {
                dirs.push(parent);
            }
        }
    }
    dirs
}

/// Ficheros llamados `file_name` dentro de `dirs`, sin recursión.
///
/// Sin recursión a propósito: un barrido recursivo desde la carpeta de música
/// del usuario puede tardar minutos, y esto corre al abrir la sesión. Si no
/// está al lado de sus hermanos, el usuario lo busca a mano.
///
/// La comparación de nombre **ignora mayúsculas**: hay precedente en el repo
/// de sistemas de ficheros que las pliegan, y un candidato de más no hace
/// daño porque hay que confirmarlo.
pub fn find_candidates(file_name: &str, dirs: &[PathBuf]) -> Vec<String> {
    if file_name.is_empty() {
        return Vec::new();
    }
    let wanted = file_name.to_lowercase();
    let mut found: BTreeSet<String> = BTreeSet::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let matches = path
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.to_lowercase() == wanted);
            if matches {
                found.insert(path.to_string_lossy().into_owned());
            }
        }
    }
    found.into_iter().collect()
}

/// El inventario completo: qué falta, quién lo usa y qué candidatos hay.
///
/// Devuelve la lista vacía cuando no falta nada, que es el caso normal. **No
/// bloquea nada ni falla**: una sesión con ficheros que faltan se abre igual y
/// suena lo que pueda sonar — un músico que abre una sesión cinco minutos
/// antes de tocar necesita eso, no una pregunta.
pub fn collect_missing_media(song_dir: &Path, song: &Song) -> Vec<MissingMediaEntry> {
    let mobile = cfg!(any(target_os = "android", target_os = "ios"));
    collect_missing_media_with(
        song_dir,
        song,
        videos_reported(mobile, super::video_library::videos_left_out(song_dir)),
    )
}

/// [`collect_missing_media`] with the video decision made by the caller.
pub fn collect_missing_media_with(
    song_dir: &Path,
    song: &Song,
    videos_play_here: bool,
) -> Vec<MissingMediaEntry> {
    // Agrupado por ruta: un mismo fichero usado por seis clips es UNA entrada
    // que hay que reparar una vez, no seis filas idénticas.
    struct Usage<'a> {
        clips: usize,
        tracks: BTreeSet<String>,
        songs: Vec<&'a SongRegion>,
    }
    let mut by_path: BTreeMap<String, Usage> = BTreeMap::new();
    for (file_path, track_id, region) in media_references(song, videos_play_here) {
        if resolve_audio_file_path(song_dir, file_path).is_file() {
            continue;
        }
        let track_name = song
            .tracks
            .iter()
            .find(|track| track.id == track_id)
            .map(|track| track.name.clone())
            .unwrap_or_default();
        let entry = by_path.entry(file_path.to_string()).or_insert_with(|| Usage {
            clips: 0,
            tracks: BTreeSet::new(),
            songs: Vec::new(),
        });
        entry.clips += 1;
        if !track_name.is_empty() {
            entry.tracks.insert(track_name);
        }
        if let Some(region) = region {
            if !entry.songs.iter().any(|known| known.id == region.id) {
                entry.songs.push(region);
            }
        }
    }

    if by_path.is_empty() {
        return Vec::new();
    }

    // Las carpetas se calculan UNA vez para todo el lote: la lista es la misma
    // para cada fichero y recorrerla por entrada multiplicaría el coste de
    // disco por el número de ficheros que faltan.
    let dirs = known_search_dirs(song_dir, song);

    // En el orden de la sesión, por la primera canción que lo usa: la
    // pantalla agrupa por canción. Los que no caen en ninguna, al final.
    let mut entries: Vec<(f64, MissingMediaEntry)> = by_path
        .into_iter()
        .map(|(file_path, mut usage)| {
            usage.songs.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
            let first_start = usage.songs.first().map_or(f64::INFINITY, |region| region.start_seconds);
            let expected = resolve_audio_file_path(song_dir, &file_path);
            let file_name = expected
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or(&file_path)
                .to_string();
            (first_start, MissingMediaEntry {
                candidates: find_candidates(&file_name, &dirs),
                expected_path: expected.to_string_lossy().into_owned(),
                file_name,
                file_path,
                track_names: usage.tracks.into_iter().collect(),
                clip_count: usage.clips,
                songs: usage
                    .songs
                    .into_iter()
                    .map(|region| MissingMediaSong {
                        id: region.id.clone(),
                        name: region.name.clone(),
                    })
                    .collect(),
            })
        })
        .collect();
    // Estable: dentro de una canción sigue el orden por ruta.
    entries.sort_by(|a, b| a.0.total_cmp(&b.0));
    entries.into_iter().map(|(_, entry)| entry).collect()
}

/// Hasta dónde baja [`list_files_under`]: una carpeta de multitracks típica es
/// `Repertorio/<canción>/<stems>` o, desde un proyecto de Reaper,
/// `<canción>/Media/<stems>`. Ocho niveles sobran y cortan un barrido
/// accidental desde la raíz del disco.
const FOLDER_SEARCH_MAX_DEPTH: usize = 8;
/// Tope de ficheros que se miran: elegir por error una carpeta enorme no debe
/// colgar la app minutos.
const FOLDER_SEARCH_MAX_FILES: usize = 200_000;

/// Los ficheros que hay debajo de `folder`, con recursión acotada.
///
/// A diferencia de [`find_candidates`], aquí la recursión es lo que se pide:
/// el usuario ha movido la carpeta entera de sus multitracks y señala la nueva;
/// cada stem está en la subcarpeta de su canción.
pub fn list_files_under(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending: Vec<(PathBuf, usize)> = vec![(folder.to_path_buf(), 0)];
    while let Some((dir, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                if depth + 1 < FOLDER_SEARCH_MAX_DEPTH {
                    pending.push((path, depth + 1));
                }
            } else if path.is_file() {
                files.push(path);
                if files.len() >= FOLDER_SEARCH_MAX_FILES {
                    return files;
                }
            }
        }
    }
    files
}

/// Qué se vuelve a enlazar tras buscar en una carpeta.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FolderRelinkPlan {
    /// Pares (ruta guardada en la sesión, fichero encontrado).
    pub mapping: Vec<(String, String)>,
    /// Ficheros que faltan con más de un candidato igual de bueno: no se
    /// enlazan, se quedan para que el usuario elija.
    pub ambiguous: usize,
}

/// Los componentes de una ruta, en minúsculas y empezando por el final.
fn reversed_components(path: &str) -> Vec<String> {
    path.split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .rev()
        .collect()
}

/// Cuántos componentes finales comparten dos rutas (ya invertidas).
fn shared_suffix(a: &[String], b: &[String]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// Empareja cada fichero que falta con uno de `files` (LIB-14).
///
/// Elegir la carpeta ES la confirmación del usuario, así que lo inequívoco se
/// enlaza sin preguntar uno a uno: era la queja (170 stems enlazados a mano
/// tras mover la carpeta en un iPad). Lo dudoso NO: la regla del módulo
/// —enlazar el fichero equivocado en silencio es peor que no encontrarlo—
/// sigue en pie.
///
/// - Se compara el nombre ignorando mayúsculas, como [`find_candidates`].
/// - Si hay varios con ese nombre (`Click.wav` en cada canción de un
///   repertorio), gana el que comparte más carpetas finales con la ruta
///   esperada: `Viejo/Cancion A/Click.wav` → `Nuevo/Cancion A/Click.wav`.
///   Si empatan, es ambiguo.
/// - Si dos ficheros que faltan acaban en el mismo fichero encontrado,
///   ninguno se enlaza: también es ambiguo.
pub fn plan_folder_relink(missing: &[MissingMediaEntry], files: &[PathBuf]) -> FolderRelinkPlan {
    let mut by_name: BTreeMap<String, Vec<(String, Vec<String>)>> = BTreeMap::new();
    for file in files {
        let Some(name) = file.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let full = file.to_string_lossy().into_owned();
        let components = reversed_components(&full);
        by_name
            .entry(name.to_lowercase())
            .or_default()
            .push((full, components));
    }

    let mut ambiguous = 0;
    let mut chosen: Vec<(String, String)> = Vec::new();
    for entry in missing {
        let Some(found) = by_name.get(&entry.file_name.to_lowercase()) else {
            continue;
        };
        let expected = reversed_components(&entry.expected_path);
        let mut best: Option<&str> = None;
        let mut best_score = 0;
        let mut tied = false;
        for (path, components) in found {
            let score = shared_suffix(&expected, components);
            if best.is_none() || score > best_score {
                best = Some(path);
                best_score = score;
                tied = false;
            } else if score == best_score {
                tied = true;
            }
        }
        match best {
            Some(path) if !tied => chosen.push((entry.file_path.clone(), path.to_string())),
            Some(_) => ambiguous += 1,
            None => {}
        }
    }

    let mut uses: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, new_path) in &chosen {
        *uses.entry(new_path.as_str()).or_default() += 1;
    }
    let mapping: Vec<(String, String)> = chosen
        .iter()
        .filter(|(_, new_path)| uses[new_path.as_str()] == 1)
        .cloned()
        .collect();
    ambiguous += chosen.len() - mapping.len();

    FolderRelinkPlan { mapping, ambiguous }
}

/// Lo que falta en una canción, o todo con `None`. Para buscar en la carpeta
/// de UNA canción: dentro de ella `Click.wav` no se repite.
pub fn missing_for_song(missing: Vec<MissingMediaEntry>, song_id: Option<&str>) -> Vec<MissingMediaEntry> {
    match song_id {
        None => missing,
        Some(id) => missing
            .into_iter()
            .filter(|entry| entry.songs.iter().any(|song| song.id == id))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::{Clip, Track, TrackKind};
    use std::fs;
    use tempfile::tempdir;

    fn track(id: &str, name: &str) -> Track {
        Track {
            eq: None,
            id: id.to_string(),
            name: name.to_string(),
            kind: TrackKind::Audio,
            parent_track_id: None,
            volume: 1.0,
            pan: 0.0,
            muted: false,
            solo: false,
            transpose_enabled: true,
            audio_to: "master".to_string(),
            channel_mode: Default::default(),
            color: None,
            auto_created: false,
            midi_port: None,
            midi_channel: 1,
            midi_enabled: true,
            collapsed: false,
            height_offset: None,
            match_aliases: Vec::new(),
            guide: None,
            song_region_id: None,
        }
    }

    fn clip(id: &str, track_id: &str, file_path: &str) -> Clip {
        Clip { owner_region_id: None,
            id: id.to_string(),
            track_id: track_id.to_string(),
            file_path: file_path.to_string(),
            timeline_start_seconds: 0.0,
            source_start_seconds: 0.0,
            duration_seconds: 1.0,
            gain: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        }
    }

    fn song_with(tracks: Vec<Track>, clips: Vec<Clip>) -> Song {
        Song {
            id: "s".into(),
            title: "Sesion".into(),
            artist: None,
            key: None,
            bpm: 120.0,
            time_signature: "4/4".into(),
            duration_seconds: 12.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions: vec![],
            tracks,
            clips,
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![],
        }
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(path, b"RIFF").expect("write");
    }

    #[test]
    fn a_session_with_everything_in_place_reports_nothing() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        touch(&song_dir.join("audio").join("bateria.wav"));

        let song = song_with(
            vec![track("t1", "Bateria")],
            vec![clip("c1", "t1", "audio/bateria.wav")],
        );

        assert!(collect_missing_media(song_dir, &song).is_empty());
    }

    #[test]
    fn a_relative_file_that_is_gone_is_reported_with_the_tracks_that_use_it() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        fs::create_dir_all(song_dir.join("audio")).expect("mkdir");

        let song = song_with(
            vec![track("t1", "Bateria"), track("t2", "Coros")],
            vec![
                clip("c1", "t1", "audio/bateria.wav"),
                clip("c2", "t1", "audio/bateria.wav"),
                clip("c3", "t2", "audio/bateria.wav"),
            ],
        );

        let missing = collect_missing_media(song_dir, &song);
        assert_eq!(missing.len(), 1, "un fichero, una entrada, no una por clip");
        assert_eq!(missing[0].file_name, "bateria.wav");
        assert_eq!(missing[0].clip_count, 3);
        assert_eq!(missing[0].track_names, vec!["Bateria", "Coros"]);
        // La ruta esperada es absoluta y cuelga de la sesion. No se compara el
        // separador: la ruta guardada trae "/" y `join` no lo reescribe en
        // Windows, asi que sale "C:\...udio/bateria.wav" y da igual.
        assert!(missing[0].expected_path.ends_with("bateria.wav"));
        assert!(missing[0]
            .expected_path
            .starts_with(&song_dir.to_string_lossy().into_owned()));
    }

    #[test]
    fn an_absolute_file_that_is_gone_is_reported_too() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let outside = dir.path().join("fuera").join("voz.wav");

        let song = song_with(
            vec![track("t1", "Voz")],
            vec![clip("c1", "t1", &outside.to_string_lossy())],
        );

        let missing = collect_missing_media(song_dir, &song);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].file_name, "voz.wav");
        assert_eq!(missing[0].file_path, outside.to_string_lossy());
    }

    #[test]
    fn an_absolute_file_that_is_there_is_not_reported() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        let outside = dir.path().join("fuera").join("voz.wav");
        touch(&outside);

        let song = song_with(
            vec![track("t1", "Voz")],
            vec![clip("c1", "t1", &outside.to_string_lossy())],
        );

        assert!(collect_missing_media(song_dir, &song).is_empty());
    }

    /// El caso que hace útil la búsqueda automática: el usuario movió la
    /// carpeta entera, y los hermanos que sí están dicen a dónde.
    #[test]
    fn a_sibling_that_is_still_there_points_at_the_folder_the_rest_moved_to() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path().join("sesion");
        fs::create_dir_all(song_dir.join("audio")).expect("mkdir");
        let nueva = dir.path().join("Multitracks").join("Domingo");
        touch(&nueva.join("bajo.wav"));
        touch(&nueva.join("bateria.wav"));

        let song = song_with(
            vec![track("t1", "Bajo"), track("t2", "Bateria")],
            vec![
                // Éste sí está, y su carpeta es la pista para encontrar el otro.
                clip("c1", "t1", &nueva.join("bajo.wav").to_string_lossy()),
                // Éste apunta al sitio viejo.
                clip("c2", "t2", "audio/bateria.wav"),
            ],
        );

        let missing = collect_missing_media(&song_dir, &song);
        assert_eq!(missing.len(), 1);
        assert_eq!(
            missing[0].candidates,
            vec![nueva.join("bateria.wav").to_string_lossy().into_owned()],
            "el hermano que sigue en su sitio tiene que delatar la carpeta nueva"
        );
    }

    #[test]
    fn no_candidate_when_nothing_with_that_name_is_anywhere_known() {
        let dir = tempdir().expect("tempdir");
        let song_dir = dir.path();
        fs::create_dir_all(song_dir.join("audio")).expect("mkdir");

        let song = song_with(
            vec![track("t1", "Bateria")],
            vec![clip("c1", "t1", "audio/bateria.wav")],
        );

        let missing = collect_missing_media(song_dir, &song);
        assert_eq!(missing.len(), 1);
        assert!(
            missing[0].candidates.is_empty(),
            "proponer algo que no existe seria peor que no proponer nada"
        );
    }

    #[test]
    fn candidate_matching_folds_case_but_stays_in_the_folder() {
        let dir = tempdir().expect("tempdir");
        let hermana = dir.path().join("stems");
        touch(&hermana.join("VOZ.WAV"));
        // Una subcarpeta NO se mira: un barrido recursivo desde la carpeta de
        // musica del usuario tarda minutos y esto corre al abrir la sesion.
        touch(&hermana.join("mas_abajo").join("otra.wav"));

        assert_eq!(
            find_candidates("voz.wav", &[hermana.clone()]),
            vec![hermana.join("VOZ.WAV").to_string_lossy().into_owned()]
        );
        assert!(find_candidates("otra.wav", &[hermana]).is_empty());
    }

    #[test]
    fn a_directory_that_does_not_exist_is_skipped_not_an_error() {
        let dir = tempdir().expect("tempdir");
        assert!(find_candidates("voz.wav", &[dir.path().join("no-existe")]).is_empty());
    }

    #[test]
    fn a_missing_video_is_reported_with_its_track_on_desktop() {
        let dir = tempdir().expect("temp dir");
        let present = dir.path().join("visuales").join("fondo.mp4");
        touch(&present);
        let mut video_track = track("v1", "Letras");
        video_track.kind = TrackKind::Video;
        let mut song = song_with(vec![video_track], vec![]);
        let video = |id: &str, file_path: String| libretracks_core::VideoClip {
            id: id.to_string(),
            track_id: "v1".to_string(),
            file_path,
            timeline_start_seconds: 0.0,
            source_start_seconds: 0.0,
            duration_seconds: 4.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fit: None,
            color: None,
        };
        // Expected in a folder that no longer exists; the user moved it next
        // to its sibling.
        let gone = dir.path().join("antiguos").join("letras.mp4");
        song.video_clips = vec![
            video("a", present.to_string_lossy().into_owned()),
            video("b", gone.to_string_lossy().into_owned()),
        ];

        let missing = collect_missing_media(dir.path(), &song);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].file_name, "letras.mp4");
        assert_eq!(missing[0].track_names, vec!["Letras".to_string()]);
        assert!(missing[0].candidates.is_empty());

        let moved = dir.path().join("visuales").join("letras.mp4");
        touch(&moved);
        let missing = collect_missing_media(dir.path(), &song);
        assert_eq!(
            missing[0].candidates,
            vec![moved.to_string_lossy().into_owned()]
        );
    }

    fn session_with_one_video(dir: &Path) -> Song {
        let mut video_track = track("v1", "Letras");
        video_track.kind = TrackKind::Video;
        let mut song = song_with(vec![video_track], vec![]);
        song.video_clips = vec![libretracks_core::VideoClip {
            id: "a".into(),
            track_id: "v1".into(),
            file_path: "video/Cancion 1/Letras.mp4".into(),
            timeline_start_seconds: 0.0,
            source_start_seconds: 0.0,
            duration_seconds: 4.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fit: None,
            color: None,
        }];
        touch(&dir.join("video").join("Cancion 1").join("Letras.mp4"));
        song
    }

    /// Plan video-mobile, paso 08 C3: on a phone, a session imported without
    /// its videos on purpose reports none missing...
    #[test]
    fn a_phone_session_imported_without_videos_reports_none_missing() {
        let dir = tempdir().expect("temp dir");
        let song = session_with_one_video(dir.path());
        std::fs::remove_dir_all(dir.path().join("video")).unwrap();
        super::super::video_library::mark_videos_left_out(dir.path()).unwrap();
        let left_out = super::super::video_library::videos_left_out(dir.path());
        assert!(left_out);
        let missing = collect_missing_media_with(dir.path(), &song, videos_reported(true, left_out));
        assert!(missing.is_empty());
        // The desktop still reports them: there they can be relinked.
        assert_eq!(
            collect_missing_media_with(dir.path(), &song, videos_reported(false, left_out)).len(),
            1
        );
    }

    /// ...and one imported with them reports a video that is then deleted.
    #[test]
    fn a_phone_session_imported_with_videos_reports_a_deleted_one() {
        let dir = tempdir().expect("temp dir");
        let song = session_with_one_video(dir.path());
        let left_out = super::super::video_library::videos_left_out(dir.path());
        assert!(!left_out);
        assert!(collect_missing_media_with(dir.path(), &song, videos_reported(true, left_out)).is_empty());

        std::fs::remove_file(dir.path().join("video").join("Cancion 1").join("Letras.mp4")).unwrap();
        let missing = collect_missing_media_with(dir.path(), &song, videos_reported(true, left_out));
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].file_name, "Letras.mp4");
    }

    #[test]
    fn marking_the_videos_left_out_keeps_the_rest_of_the_library() {
        let dir = tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join("library.json"),
            br#"{"filePaths":["audio/a.wav"],"assets":[{"filePath":"audio/a.wav"}],"folders":[]}"#,
        )
        .unwrap();
        super::super::video_library::mark_videos_left_out(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("library.json")).unwrap();
        assert!(text.contains("audio/a.wav"));
        assert!(text.contains("videosLeftOut"));
    }

    fn missing_entry(file_path: &str, expected_path: &str) -> MissingMediaEntry {
        let file_name = expected_path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(expected_path)
            .to_string();
        MissingMediaEntry {
            file_path: file_path.to_string(),
            expected_path: expected_path.to_string(),
            file_name,
            track_names: Vec::new(),
            clip_count: 1,
            candidates: Vec::new(),
            songs: Vec::new(),
        }
    }

    #[test]
    fn a_whole_moved_folder_relinks_every_stem_including_repeated_names() {
        let dir = tempdir().expect("temp dir");
        let new_root = dir.path().join("Nuevo");
        for song in ["Cancion A", "Cancion B"] {
            for stem in ["Click.wav", "Bajo.wav"] {
                touch(&new_root.join(song).join(stem));
            }
        }
        let missing = vec![
            missing_entry("/Viejo/Cancion A/Click.wav", "/Viejo/Cancion A/Click.wav"),
            missing_entry("/Viejo/Cancion B/Click.wav", "/Viejo/Cancion B/Click.wav"),
            missing_entry("/Viejo/Cancion A/Bajo.wav", "/Viejo/Cancion A/Bajo.wav"),
        ];
        let plan = plan_folder_relink(&missing, &list_files_under(&new_root));
        assert_eq!(plan.ambiguous, 0);
        assert_eq!(plan.mapping.len(), 3);
        for (old, new) in &plan.mapping {
            let song = if old.contains("Cancion A") { "Cancion A" } else { "Cancion B" };
            let stem = old.rsplit('/').next().unwrap();
            assert_eq!(Path::new(new), new_root.join(song).join(stem));
        }
    }

    #[test]
    fn a_flattened_folder_relinks_by_name_ignoring_case() {
        let dir = tempdir().expect("temp dir");
        touch(&dir.path().join("BATERIA.wav"));
        let missing = vec![missing_entry("audio/bateria.wav", "C:\\Sesion\\audio\\bateria.wav")];
        let plan = plan_folder_relink(&missing, &list_files_under(dir.path()));
        assert_eq!(plan.mapping.len(), 1);
        assert_eq!(plan.mapping[0].0, "audio/bateria.wav");
        assert!(plan.mapping[0].1.ends_with("BATERIA.wav"));
    }

    #[test]
    fn equally_good_candidates_are_left_for_the_user() {
        let dir = tempdir().expect("temp dir");
        touch(&dir.path().join("X").join("Click.wav"));
        touch(&dir.path().join("Y").join("Click.wav"));
        let missing = vec![missing_entry("/Viejo/Z/Click.wav", "/Viejo/Z/Click.wav")];
        let plan = plan_folder_relink(&missing, &list_files_under(dir.path()));
        assert!(plan.mapping.is_empty());
        assert_eq!(plan.ambiguous, 1);
    }

    #[test]
    fn two_missing_files_never_share_one_found_file() {
        let dir = tempdir().expect("temp dir");
        touch(&dir.path().join("Click.wav"));
        let missing = vec![
            missing_entry("/Viejo/A/Click.wav", "/Viejo/A/Click.wav"),
            missing_entry("/Viejo/B/Click.wav", "/Viejo/B/Click.wav"),
        ];
        let plan = plan_folder_relink(&missing, &list_files_under(dir.path()));
        assert!(plan.mapping.is_empty());
        assert_eq!(plan.ambiguous, 2);
    }

    #[test]
    fn a_file_not_in_the_folder_is_simply_not_relinked() {
        let dir = tempdir().expect("temp dir");
        touch(&dir.path().join("otro.wav"));
        let missing = vec![missing_entry("/Viejo/bajo.wav", "/Viejo/bajo.wav")];
        let plan = plan_folder_relink(&missing, &list_files_under(dir.path()));
        assert_eq!(plan, FolderRelinkPlan::default());
    }

    fn region(id: &str, name: &str, start: f64, end: f64) -> libretracks_core::SongRegion {
        libretracks_core::SongRegion {
            crossfade_seconds: None,
            crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: id.into(),
            name: name.into(),
            start_seconds: start,
            end_seconds: end,
            transpose_semitones: 0,
            key: None,
            warp_enabled: false,
            warp_source_bpm: None,
            master: Default::default(),
            compact_column_width_rem: None,
            chart: None,
            cover_image: None,
            voice_guide_count_style: None,
            structure: None,
            pitch_changes: Vec::new(),
            medley: None,
        }
    }

    #[test]
    fn each_missing_file_says_which_songs_use_it_in_session_order() {
        let dir = tempdir().expect("temp dir");
        let mut song = song_with(
            vec![track("click", "Click")],
            vec![
                Clip { timeline_start_seconds: 40.0, ..clip("c2", "click", "/Viejo/B/Click.wav") },
                clip("c1", "click", "/Viejo/A/Click.wav"),
                Clip { timeline_start_seconds: 45.0, ..clip("c3", "click", "/Viejo/Comun.wav") },
                Clip { timeline_start_seconds: 5.0, ..clip("c4", "click", "/Viejo/Comun.wav") },
                Clip { timeline_start_seconds: 90.0, ..clip("c5", "click", "/Viejo/Suelto.wav") },
            ],
        );
        song.regions = vec![region("b", "Cancion B", 30.0, 60.0), region("a", "Cancion A", 0.0, 30.0)];

        let missing = collect_missing_media_with(dir.path(), &song, true);
        let songs_of = |name: &str| -> Vec<String> {
            missing
                .iter()
                .find(|entry| entry.file_path == name)
                .expect(name)
                .songs
                .iter()
                .map(|song| song.name.clone())
                .collect()
        };
        assert_eq!(songs_of("/Viejo/A/Click.wav"), ["Cancion A"]);
        assert_eq!(songs_of("/Viejo/B/Click.wav"), ["Cancion B"]);
        assert_eq!(songs_of("/Viejo/Comun.wav"), ["Cancion A", "Cancion B"]);
        assert!(songs_of("/Viejo/Suelto.wav").is_empty());
        let order: Vec<&str> = missing.iter().map(|entry| entry.file_path.as_str()).collect();
        assert_eq!(
            order,
            ["/Viejo/A/Click.wav", "/Viejo/Comun.wav", "/Viejo/B/Click.wav", "/Viejo/Suelto.wav"],
            "grouped by the first song that uses each, in session order",
        );
    }

    #[test]
    fn searching_one_songs_folder_breaks_the_tie_on_repeated_names() {
        let dir = tempdir().expect("temp dir");
        // Song folders renamed: the old parent names no longer help.
        touch(&dir.path().join("01 - Otra").join("Click.wav"));
        let mut a = missing_entry("/Viejo/A/Click.wav", "/Viejo/A/Click.wav");
        a.songs = vec![MissingMediaSong { id: "a".into(), name: "A".into() }];
        let mut b = missing_entry("/Viejo/B/Click.wav", "/Viejo/B/Click.wav");
        b.songs = vec![MissingMediaSong { id: "b".into(), name: "B".into() }];
        let files = list_files_under(&dir.path().join("01 - Otra"));

        let whole = plan_folder_relink(&[a.clone(), b.clone()], &files);
        assert!(whole.mapping.is_empty(), "both claim the one Click.wav");

        let only_a = plan_folder_relink(&missing_for_song(vec![a, b], Some("a")), &files);
        assert_eq!(only_a.mapping.len(), 1);
        assert_eq!(only_a.mapping[0].0, "/Viejo/A/Click.wav");
    }
}
