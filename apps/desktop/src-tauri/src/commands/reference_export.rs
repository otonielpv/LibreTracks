//! "Exportar versión de referencia" (plan `reference-mode`, paso 01).
//!
//! Una canción o una sesión se exporta como paquete de referencia: un solo WAV
//! con la mezcla de cada canción, más todo lo que no es audio. Quien programa
//! MIDI o luces trabaja sobre eso, sin los stems.
//!
//! No se toca la sesión viva: se renderiza cada canción a una carpeta de
//! staging, se construye allí una sesión derivada (`build_reference_song`) y se
//! llama a los exportadores de paquetes de siempre. No hay formato nuevo: el
//! manifest lleva un bloque `reference` aditivo.

use std::path::{Path, PathBuf};

use libretracks_core::{AutomationAction, Song};
use libretracks_project::reference::{build_reference_song, ReferenceAudio, ReferenceMeta};
use libretracks_project::SessionPackageAudio;
use tauri::{AppHandle, Manager, State};

use crate::audio::automation::{save_automation, AutomationDocument, AUTOMATION_FILE_NAME};
use crate::commands::project::{pick_export_target_async, ExportTarget};
use crate::commands::render::{
    engine_renderer, render_cancelled, render_region_mix_wav, sanitize_file_name, ActiveRender,
    JobError, MixWavJob,
};
use crate::infra::error::DesktopError;
use crate::infra::settings::AppSettingsStore;
use crate::state::DesktopState;

/// Dónde cuelgan los WAV dentro de la sesión derivada.
const REFERENCE_AUDIO_DIR: &str = "audio/reference";
/// Margen libre que se deja en el disco además de lo que se escribe.
const HEADROOM_BYTES: u64 = 256 * 1024 * 1024;
/// Parte de la barra que ocupa el render; el resto es empaquetar.
const RENDER_SHARE: f64 = 0.70;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReferenceScope {
    Song(String),
    Session,
}

#[derive(Debug)]
pub(crate) enum ReferenceError {
    Cancelled,
    Failed(String),
}

impl From<JobError> for ReferenceError {
    fn from(error: JobError) -> Self {
        match error {
            JobError::Cancelled => ReferenceError::Cancelled,
            JobError::Failed(message) => ReferenceError::Failed(message),
        }
    }
}

impl From<libretracks_project::ProjectError> for ReferenceError {
    fn from(error: libretracks_project::ProjectError) -> Self {
        ReferenceError::Failed(error.to_string())
    }
}

impl From<std::io::Error> for ReferenceError {
    fn from(error: std::io::Error) -> Self {
        ReferenceError::Failed(error.to_string())
    }
}

/// Las automatizaciones que sobreviven en una referencia (D2): las que no
/// actúan sobre pistas de audio. Mezcla, EQ y escenas ya van horneadas en el
/// WAV; los saltos pierden su escena. Un cue sin acciones se va.
pub(crate) fn reference_automation(document: &AutomationDocument) -> AutomationDocument {
    let mut filtered = document.clone();
    filtered.mix_scenes.clear();
    filtered.track_after_id = None;
    for cue in &mut filtered.cues {
        cue.actions.retain_mut(|action| {
            // Una acción de una versión más nueva podría tocar la mezcla.
            if matches!(
                action,
                AutomationAction::ApplyScene { .. } | AutomationAction::Unknown(_)
            ) || action.track_id_mut().is_some() {
                return false;
            }
            if let AutomationAction::Jump { mix_scene_id, .. } = action {
                *mix_scene_id = None;
            }
            true
        });
    }
    filtered.cues.retain(|cue| !cue.actions.is_empty());
    filtered
}

/// Bytes que escribirán los WAV de estas canciones: 16 bits, estéreo.
pub(crate) fn estimated_reference_wav_bytes(song: &Song, region_ids: &[String], sample_rate: u32) -> u64 {
    let rate = u64::from(if sample_rate > 0 { sample_rate } else { 48_000 });
    song.regions
        .iter()
        .filter(|region| region_ids.contains(&region.id))
        .map(|region| {
            let seconds = (region.end_seconds - region.start_seconds).max(0.0);
            ((seconds * rate as f64).ceil() as u64).saturating_mul(2 * 2)
        })
        .fold(0u64, u64::saturating_add)
}

pub(crate) struct ReferenceExportInputs<'a> {
    pub scope: ReferenceScope,
    pub song_dir: &'a Path,
    /// La sesión tal como va a disco.
    pub song: &'a Song,
    pub automation: &'a AutomationDocument,
    pub settings: &'a crate::infra::settings::AppSettings,
    pub engine_rate: u32,
    pub staging_root: &'a Path,
    pub pads_dir: String,
    pub include_click: bool,
    pub output_path: &'a Path,
    pub cache_root: &'a Path,
    pub reference_track_name: &'a str,
    pub rhythm_user_dir: Option<PathBuf>,
    /// `(porcentaje, mensaje)`.
    pub progress: &'a dyn Fn(u8, String),
    /// Se llama con los bytes de los WAV ANTES de renderizar nada: falla con
    /// `InsufficientSpace` si no caben (WAV en staging y paquete en destino).
    pub space_check: &'a dyn Fn(u64, &Path, &Path) -> Result<(), libretracks_project::ProjectError>,
}

/// El disco real: los WAV viven en staging y otra copia va en el paquete.
pub(crate) fn real_space_check(
    wav_bytes: u64,
    staging: &Path,
    output: &Path,
) -> Result<(), libretracks_project::ProjectError> {
    std::fs::create_dir_all(staging).ok();
    libretracks_project::ensure_file_fits_volume(output, wav_bytes)?;
    let same_volume = libretracks_project::free_space_bytes(staging)
        .zip(libretracks_project::free_space_bytes(output))
        .is_some_and(|(left, right)| left == right);
    if same_volume {
        libretracks_project::ensure_free_space(output, wav_bytes.saturating_mul(2), HEADROOM_BYTES)
    } else {
        libretracks_project::ensure_free_space(staging, wav_bytes, HEADROOM_BYTES)?;
        libretracks_project::ensure_free_space(output, wav_bytes, HEADROOM_BYTES)
    }
}

/// El trabajo entero, síncrono: renderiza, construye la derivada y empaqueta.
/// El llamador tiene el `ActiveRender`. Falle o se cancele, no queda nada a
/// medias: ni la carpeta de staging ni el paquete de destino.
pub(crate) fn run_reference_export(
    inputs: &ReferenceExportInputs<'_>,
    mut render: impl FnMut(
        &lt_audio_engine_v2::RenderRequest,
        &mut dyn FnMut(f64) -> bool,
    ) -> Result<lt_audio_engine_v2::RenderReport, lt_audio_engine_v2::RenderError>,
) -> Result<(), ReferenceError> {
    let work_dir = inputs.staging_root.join(format!(
        "reference-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis())
            .unwrap_or(0)
    ));
    let result = run_in_work_dir(inputs, &work_dir, &mut render);
    let _ = std::fs::remove_dir_all(&work_dir);
    if result.is_err() {
        let _ = std::fs::remove_file(inputs.output_path);
    }
    result
}

fn run_in_work_dir(
    inputs: &ReferenceExportInputs<'_>,
    work_dir: &Path,
    render: &mut impl FnMut(
        &lt_audio_engine_v2::RenderRequest,
        &mut dyn FnMut(f64) -> bool,
    ) -> Result<lt_audio_engine_v2::RenderReport, lt_audio_engine_v2::RenderError>,
) -> Result<(), ReferenceError> {
    let mut regions: Vec<_> = inputs.song.regions.iter().collect();
    regions.sort_by(|left, right| left.start_seconds.total_cmp(&right.start_seconds));
    if let ReferenceScope::Song(region_id) = &inputs.scope {
        regions.retain(|region| &region.id == region_id);
    }
    if regions.is_empty() {
        return Err(ReferenceError::Failed("Region not found".to_string()));
    }
    let region_ids: Vec<String> = regions.iter().map(|region| region.id.clone()).collect();

    // Antes de abrir un solo fichero.
    let wav_bytes = estimated_reference_wav_bytes(inputs.song, &region_ids, inputs.engine_rate);
    (inputs.space_check)(wav_bytes, inputs.staging_root, inputs.output_path)?;

    std::fs::create_dir_all(work_dir.join(REFERENCE_AUDIO_DIR))?;
    let automation = reference_automation(inputs.automation);
    // La automatización que se aplica al render es la ORIGINAL (con sus saltos
    // y mezclas): lo horneado en el WAV es lo que se oye en directo.
    let job_emit = |_: f64, _: &'static str| {};

    let width = regions.len().to_string().len().max(2);
    let mut audio = Vec::with_capacity(regions.len());
    let count = regions.len() as f64;
    (inputs.progress)(1, "Renderizando...".to_string());
    for (index, region) in regions.iter().enumerate() {
        if render_cancelled() {
            return Err(ReferenceError::Cancelled);
        }
        let file_name = format!("{:0width$} {}", index + 1, sanitize_file_name(&region.name), width = width);
        let relative = format!("{REFERENCE_AUDIO_DIR}/{file_name}.wav");
        let write_path = work_dir.join(&relative);
        let base = index as f64 / count;
        let emit_progress = |fraction: f64, _: &'static str| {
            let overall = (base + fraction.clamp(0.0, 1.0) / count) * RENDER_SHARE;
            (inputs.progress)((1.0 + overall * 97.0) as u8, format!("Renderizando {}/{}...", index + 1, regions.len()));
        };
        let _ = &job_emit;
        let job = MixWavJob {
            emit: &emit_progress,
            song_dir: inputs.song_dir,
            song: inputs.song,
            settings: inputs.settings,
            engine_rate: inputs.engine_rate,
            staging_root: inputs.staging_root,
            automation: Some(inputs.automation),
            pads_dir: inputs.pads_dir.clone(),
            include_click: inputs.include_click,
            pad_label: "Pad".to_string(),
        };
        render_region_mix_wav(&job, &region.id, &file_name, &write_path, &mut *render)?;
        let metadata = libretracks_project::read_wav_metadata(&write_path)?;
        audio.push(ReferenceAudio {
            region_id: region.id.clone(),
            file_path: relative,
            duration_seconds: metadata.duration_seconds,
        });
    }
    if render_cancelled() {
        return Err(ReferenceError::Cancelled);
    }

    // La sesión derivada: ni el audio ni la automatización de audio originales.
    let derived = build_reference_song(inputs.song, &audio, inputs.reference_track_name);
    save_automation(work_dir, &automation).map_err(|error| ReferenceError::Failed(error.to_string()))?;
    let sidecars = vec![libretracks_project::SidecarFile { file_name: AUTOMATION_FILE_NAME.to_string() }];
    let meta = ReferenceMeta::new(match &inputs.scope {
        ReferenceScope::Song(_) => regions[0].name.clone(),
        ReferenceScope::Session => inputs.song.title.clone(),
    });

    let package_progress = |done: usize, total: usize| {
        if total > 0 {
            let percent = 1.0 + (RENDER_SHARE + (1.0 - RENDER_SHARE) * done as f64 / total as f64) * 97.0;
            (inputs.progress)(percent as u8, format!("Empaquetando {done}/{total}..."));
        }
    };
    crate::rhythm::export_with_rhythm_samples(inputs.rhythm_user_dir.clone(), &derived, inputs.output_path, |song| {
        match &inputs.scope {
            ReferenceScope::Song(region_id) => libretracks_project::export_region_as_package_with_reference(
                inputs.cache_root,
                work_dir,
                song,
                region_id,
                inputs.output_path,
                SessionPackageAudio::Original,
                false,
                Some(&meta),
                package_progress,
            )
            .map(|_| ()),
            ReferenceScope::Session => libretracks_project::export_session_as_package_with_reference(
                inputs.cache_root,
                work_dir,
                song,
                &sidecars,
                inputs.output_path,
                SessionPackageAudio::Original,
                false,
                Some(&meta),
                package_progress,
            )
            .map(|_| ()),
        }
    })?;
    if render_cancelled() {
        return Err(ReferenceError::Cancelled);
    }
    Ok(())
}

fn reference_track_name() -> String {
    crate::infra::ui_text::ui_text("nativeDialogs.referenceTrackName")
}

async fn start(
    app: AppHandle,
    state: State<'_, DesktopState>,
    settings_store: State<'_, AppSettingsStore>,
    scope: ReferenceScope,
    include_click: bool,
    write_path: Option<PathBuf>,
) -> Result<bool, String> {
    let Some(active) = ActiveRender::acquire() else {
        return Err("Ya hay un renderizado en curso".to_string());
    };
    let (song_dir, song, automation) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        let song_dir = session.song_dir.clone().ok_or_else(|| "No song loaded".to_string())?;
        let song = session.song_for_disk().ok_or_else(|| "No song loaded".to_string())?;
        (song_dir, song, session.automation_document().clone())
    };
    let (suggested_name, extension, filter, title_key) = match &scope {
        ReferenceScope::Song(region_id) => {
            let name = song
                .regions
                .iter()
                .find(|region| &region.id == region_id)
                .map(|region| region.name.clone())
                .ok_or_else(|| "Region not found".to_string())?;
            (name, "ltpkg", "LibreTracks Package", "nativeDialogs.exportSong")
        }
        ReferenceScope::Session => (song.title.clone(), "ltset", "LibreTracks Set", "nativeDialogs.exportSession"),
    };
    let target = match write_path {
        Some(path) => ExportTarget::Path(path),
        None => {
            let picked = pick_export_target_async(
                &app,
                &crate::infra::ui_text::ui_text(title_key),
                filter,
                &[extension],
                &format!("{}.{extension}", sanitize_file_name(&suggested_name)),
            )
            .await?;
            match picked {
                Some(target) => target,
                None => return Ok(false),
            }
        }
    };

    let settings = settings_store.current().map_err(|error| error.to_string())?;
    let engine_rate = state.audio.current_sample_rate_capabilities().0;
    let pads_dir = app
        .path()
        .app_local_data_dir()
        .or_else(|_| app.path().app_data_dir())
        .map(|base| base.join("pads").to_string_lossy().into_owned())
        .unwrap_or_default();
    let staging_root = app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?
        .join("render-staging");
    let cache_root = crate::state::decoding_cache_root();
    let rhythm_user_dir = crate::rhythm::user_dir(&app);
    let track_name = reference_track_name();

    let worker_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _active = active;
        let write_path = target.write_path().to_path_buf();
        let progress_app = worker_app.clone();
        let progress = move |percent: u8, message: String| {
            crate::state::emit_session_export_progress(&progress_app, percent.min(98), message, false, None);
        };
        let inputs = ReferenceExportInputs {
            scope,
            song_dir: &song_dir,
            song: &song,
            automation: &automation,
            settings: &settings,
            engine_rate,
            staging_root: &staging_root,
            pads_dir,
            include_click,
            output_path: &write_path,
            cache_root: &cache_root,
            reference_track_name: &track_name,
            rhythm_user_dir,
            progress: &progress,
            space_check: &real_space_check,
        };
        match run_reference_export(&inputs, engine_renderer) {
            Ok(()) => {
                crate::state::emit_session_export_progress(&worker_app, 99, "Guardando paquete...".into(), false, None);
                target.finish(&worker_app)?;
                Ok(true)
            }
            Err(ReferenceError::Cancelled) => {
                let _ = std::fs::remove_file(&write_path);
                Ok(false)
            }
            Err(ReferenceError::Failed(error)) => {
                let _ = std::fs::remove_file(&write_path);
                Err(error)
            }
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Exporta una canción como `.ltpkg` de referencia. `false` si se cancela el
/// diálogo o el render. Cancelar: `cancel_render_song_audio`.
#[tauri::command]
pub async fn export_reference_package(
    app: AppHandle,
    region_id: String,
    include_click: bool,
    state: State<'_, DesktopState>,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<bool, String> {
    start(app, state, settings_store, ReferenceScope::Song(region_id), include_click, None).await
}

/// Exporta la sesión entera como `.ltset` de referencia.
#[tauri::command]
pub async fn export_reference_session(
    app: AppHandle,
    include_click: bool,
    state: State<'_, DesktopState>,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<bool, String> {
    start(app, state, settings_store, ReferenceScope::Session, include_click, None).await
}

/// Las dos anteriores directas a un fichero, sin diálogo (sin `region_id`, la
/// sesión entera). Para el asistente de IA.
#[tauri::command]
pub async fn export_reference_at(
    app: AppHandle,
    region_id: Option<String>,
    include_click: bool,
    write_path: String,
    state: State<'_, DesktopState>,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<bool, String> {
    let scope = region_id.map_or(ReferenceScope::Session, ReferenceScope::Song);
    start(app, state, settings_store, scope, include_click, Some(write_path.into())).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::{AutomationCue, AutomationJumpTarget};

    fn cue(id: &str, actions: Vec<AutomationAction>) -> AutomationCue {
        AutomationCue {
            id: id.into(),
            name: id.into(),
            at_seconds: 1.0,
            enabled: true,
            max_runs: None,
            actions,
            lead: None,
            origin: None,
        }
    }

    #[test]
    fn automation_keeps_only_what_does_not_act_on_audio_tracks() {
        let document = AutomationDocument {
            cues: vec![
                cue("mix", vec![AutomationAction::SetTrackMute { track_id: "t".into(), muted: true }]),
                cue("scene", vec![AutomationAction::ApplyScene { scene_id: "s".into(), ramp_seconds: None, mode: Default::default() }]),
                cue("mixed", vec![
                    AutomationAction::SetTrackSolo { track_id: "t".into(), solo: true },
                    AutomationAction::Wait { duration_seconds: 1.0 },
                ]),
                cue("jump", vec![AutomationAction::Jump {
                    target: AutomationJumpTarget::Frame { seconds: 4.0 },
                    transition: Default::default(),
                    mix_scene_id: Some("s".into()),
                }]),
            ],
            mix_scenes: vec![],
            track_present: true,
            track_after_id: Some("t".into()),
            track_enabled: true,
        };
        let filtered = reference_automation(&document);
        let ids: Vec<_> = filtered.cues.iter().map(|cue| cue.id.as_str()).collect();
        assert_eq!(ids, vec!["mixed", "jump"]);
        assert_eq!(filtered.cues[0].actions.len(), 1);
        assert!(matches!(&filtered.cues[1].actions[0], AutomationAction::Jump { mix_scene_id: None, .. }));
        assert!(filtered.mix_scenes.is_empty());
        assert_eq!(filtered.track_after_id, None);
    }

    #[test]
    fn wav_estimate_is_16_bit_stereo_per_selected_region() {
        let song: Song = serde_json::from_value(serde_json::json!({
            "id": "s", "title": "Set", "durationSeconds": 20.0, "tracks": [], "clips": [], "sectionMarkers": [],
            "regions": [
                {"id": "a", "name": "A", "startSeconds": 0.0, "endSeconds": 10.0},
                {"id": "b", "name": "B", "startSeconds": 10.0, "endSeconds": 20.0}
            ]
        }))
        .unwrap();
        assert_eq!(estimated_reference_wav_bytes(&song, &["a".into()], 48_000), 10 * 48_000 * 4);
        assert_eq!(estimated_reference_wav_bytes(&song, &["a".into(), "b".into()], 48_000), 20 * 48_000 * 4);
    }

    // ----- Integración con un motor falso que escribe WAV reales -----

    use lt_audio_engine_v2::{RenderError, RenderReport, RenderRequest, RenderedFile};
    use std::io::Read;


    fn write_wav(path: &Path, seconds: f64) {
        let spec = hound::WavSpec { channels: 2, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..(seconds * 48_000.0).round() as i64 * 2 {
            writer.write_sample(((i % 200) - 100) as i16 * 50).unwrap();
        }
        writer.finalize().unwrap();
    }

    /// Escribe, por salida, un WAV de la duración exacta pedida.
    fn fake_engine(
        request: &RenderRequest,
        _: &mut dyn FnMut(f64) -> bool,
    ) -> Result<RenderReport, RenderError> {
        let files = request
            .outputs
            .iter()
            .map(|output| {
                write_wav(Path::new(&output.path), request.end_seconds - request.start_seconds);
                RenderedFile { path: output.path.clone(), frames: 1, peak: 0.5, loudness: None }
            })
            .collect();
        Ok(RenderReport { files, missing_clips: 0, missing_files: vec![] })
    }

    fn fixture(dir: &Path) -> Song {
        std::fs::create_dir_all(dir.join("audio")).unwrap();
        write_wav(&dir.join("audio/drums.wav"), 1.0);
        serde_json::from_value(serde_json::json!({
            "id": "set", "title": "Set", "durationSeconds": 7.0,
            "regions": [
                {"id": "a", "name": "First", "startSeconds": 0.0, "endSeconds": 3.0},
                {"id": "b", "name": "Second", "startSeconds": 3.0, "endSeconds": 7.0}
            ],
            "tracks": [
                {"id": "drums", "name": "Drums", "kind": "audio", "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false, "audioTo": "master"},
                {"id": "lights", "name": "Lights", "kind": "midi", "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false, "audioTo": "master"}
            ],
            "clips": [{"id": "c1", "trackId": "drums", "filePath": "audio/drums.wav", "timelineStartSeconds": 0.0,
                "sourceStartSeconds": 0.0, "durationSeconds": 1.0, "gain": 1.0, "fadeInSeconds": null, "fadeOutSeconds": null}],
            "midiClips": [{"id": "m1", "trackId": "lights", "timelineStartSeconds": 1.0, "name": "Look", "events": []}],
            "sectionMarkers": [{"id": "mk", "name": "Drop", "startSeconds": 2.0, "kind": "custom"}]
        }))
        .unwrap()
    }

    struct Harness {
        dir: tempfile::TempDir,
        song: Song,
        settings: crate::infra::settings::AppSettings,
        automation: AutomationDocument,
        output: PathBuf,
    }

    impl Harness {
        fn new(extension: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let song = fixture(&dir.path().join("session"));
            let output = dir.path().join(format!("reference.{extension}"));
            Self { dir, song, settings: Default::default(), automation: AutomationDocument::default(), output }
        }

        fn run(
            &self,
            scope: ReferenceScope,
            space_check: &dyn Fn(u64, &Path, &Path) -> Result<(), libretracks_project::ProjectError>,
            render: impl FnMut(&RenderRequest, &mut dyn FnMut(f64) -> bool) -> Result<RenderReport, RenderError>,
        ) -> Result<(), ReferenceError> {
            let progress = |_: u8, _: String| {};
            let session_dir = self.dir.path().join("session");
            let staging = self.dir.path().join("staging");
            let cache = self.dir.path().join("cache");
            let inputs = ReferenceExportInputs {
                scope,
                song_dir: &session_dir,
                song: &self.song,
                automation: &self.automation,
                settings: &self.settings,
                engine_rate: 48_000,
                staging_root: &staging,
                pads_dir: String::new(),
                include_click: false,
                output_path: &self.output,
                cache_root: &cache,
                reference_track_name: "Referencia",
                rhythm_user_dir: None,
                progress: &progress,
                space_check,
            };
            run_reference_export(&inputs, render)
        }

        fn staging_is_empty(&self) -> bool {
            let staging = self.dir.path().join("staging");
            !staging.exists() || std::fs::read_dir(staging).unwrap().next().is_none()
        }
    }

    fn enough_space(_: u64, _: &Path, _: &Path) -> Result<(), libretracks_project::ProjectError> {
        Ok(())
    }

    fn entries(path: &Path) -> Vec<String> {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        (0..archive.len()).map(|i| archive.by_index(i).unwrap().name().to_string()).collect()
    }

    fn manifest(path: &Path) -> serde_json::Value {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut json = String::new();
        archive.by_name("manifest.json").unwrap().read_to_string(&mut json).unwrap();
        serde_json::from_str(&json).unwrap()
    }

    #[test]
    fn a_song_package_carries_one_wav_and_no_original_stems() {
        let _guard = crate::commands::render::RENDER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _active = ActiveRender::acquire().expect("free");
        let harness = Harness::new("ltpkg");
        harness.run(ReferenceScope::Song("a".into()), &enough_space, fake_engine).unwrap();
        let names = entries(&harness.output);
        let wavs: Vec<_> = names.iter().filter(|name| name.ends_with(".wav")).collect();
        assert_eq!(wavs.len(), 1, "{names:?}");
        assert!(names.iter().all(|name| !name.contains("drums")), "{names:?}");
        let manifest = manifest(&harness.output);
        assert_eq!(manifest["reference"]["version"], 1);
        assert_eq!(manifest["reference"]["sourceTitle"], "First");
        assert!(harness.staging_is_empty());
    }

    #[test]
    fn the_wav_lasts_as_long_as_the_song_region() {
        let _guard = crate::commands::render::RENDER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _active = ActiveRender::acquire().expect("free");
        let harness = Harness::new("ltpkg");
        harness.run(ReferenceScope::Song("b".into()), &enough_space, fake_engine).unwrap();
        let out = harness.dir.path().join("out");
        let extracted = libretracks_project::extract_song_package(&out, &harness.output, |_, _| {}).unwrap();
        // 4 s de canción, tolerancia de un fotograma.
        assert!((extracted.region_span_seconds() - 4.0).abs() < 1.0 / 48_000.0 + 1e-6, "{}", extracted.region_span_seconds());
    }

    #[test]
    fn a_session_package_has_one_wav_per_song_in_order_and_imports_with_current_code() {
        let _guard = crate::commands::render::RENDER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _active = ActiveRender::acquire().expect("free");
        let harness = Harness::new("ltset");
        harness.run(ReferenceScope::Session, &enough_space, fake_engine).unwrap();
        let names = entries(&harness.output);
        let wavs: Vec<_> = names.iter().filter(|name| name.ends_with(".wav")).cloned().collect();
        assert_eq!(wavs.len(), 2, "{names:?}");
        assert!(wavs[0].contains("01 First") && wavs[1].contains("02 Second"), "{wavs:?}");
        assert!(names.iter().all(|name| !name.contains("drums")), "{names:?}");
        assert_eq!(manifest(&harness.output)["reference"]["sourceTitle"], "Set");

        let target = harness.dir.path().join("opened");
        let extracted = libretracks_project::extract_session_package(&target, &harness.output, |_, _| {}).unwrap();
        // Opening it turns the read-only mode on: the file is in the new folder.
        assert_eq!(extracted.reference.as_ref().map(|r| r.source_title.as_str()), Some("Set"));
        assert_eq!(
            libretracks_project::reference::read_reference_file(&target),
            extracted.reference
        );
        let opened = libretracks_project::load_song_from_file(&extracted.song_file).unwrap();
        assert_eq!(opened.clips.len(), 2);
        assert_eq!(opened.clips[0].timeline_start_seconds, 0.0);
        assert_eq!(opened.clips[1].timeline_start_seconds, 3.0);
        assert!(opened.tracks.iter().any(|track| track.id == "lights"));
        assert_eq!(opened.section_markers, harness.song.section_markers);
        assert_eq!(opened.midi_clips, harness.song.midi_clips);
    }

    #[test]
    fn a_song_package_merges_into_a_session_with_the_current_importer() {
        let _guard = crate::commands::render::RENDER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _active = ActiveRender::acquire().expect("free");
        let harness = Harness::new("ltpkg");
        harness.run(ReferenceScope::Song("a".into()), &enough_space, fake_engine).unwrap();
        let out = harness.dir.path().join("out");
        let result = libretracks_project::import_song_package(
            &out, &harness.song, &harness.output, 100.0, libretracks_project::SongImportTrackMode::KeepSeparate,
        )
        .unwrap();
        assert!(result.song.clips.len() > harness.song.clips.len());
    }

    #[test]
    fn cancelling_halfway_leaves_neither_staging_nor_destination() {
        let _guard = crate::commands::render::RENDER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _active = ActiveRender::acquire().expect("free");
        let harness = Harness::new("ltset");
        let mut rendered = 0;
        let result = harness.run(ReferenceScope::Session, &enough_space, |request, progress| {
            rendered += 1;
            if rendered == 2 {
                crate::commands::render::cancel_render_song_audio();
                return Err(RenderError::Cancelled);
            }
            fake_engine(request, progress)
        });
        assert!(matches!(result, Err(ReferenceError::Cancelled)));
        assert!(!harness.output.exists());
        assert!(harness.staging_is_empty());
    }

    #[test]
    fn without_space_it_fails_before_rendering_anything() {
        let _guard = crate::commands::render::RENDER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _active = ActiveRender::acquire().expect("free");
        let harness = Harness::new("ltset");
        let mut calls = 0;
        let result = harness.run(
            ReferenceScope::Session,
            &|bytes, _, _| Err(libretracks_project::ProjectError::InsufficientSpace { needed_bytes: bytes, free_bytes: 0 }),
            |request, progress| {
                calls += 1;
                fake_engine(request, progress)
            },
        );
        assert!(matches!(result, Err(ReferenceError::Failed(message)) if message.to_lowercase().contains("space") || !message.is_empty()));
        assert_eq!(calls, 0);
        assert!(!harness.output.exists());
    }
}
