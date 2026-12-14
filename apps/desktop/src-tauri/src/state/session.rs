//! Session/project lifecycle on `DesktopSession`: creating songs (blank or from
//! a template), saving (in place, as, and as a template), opening projects from
//! disk or dialog, resolving missing audio files, and the whole-session `.ltset`
//! package export/import.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use libretracks_core::mix_scene::{scenes_for_template, MixScene};
use libretracks_core::Song;
use libretracks_project::{
    load_song_from_file, save_song_to_file, serialize_song_document, ExtractedSessionPackage,
    ExtractedSongPackage, SidecarFile,
};

use tauri::AppHandle;

use crate::audio::engine::AudioController;
use crate::audio::automation::{save_automation, AutomationDocument, AUTOMATION_FILE_NAME};
use crate::infra::error::DesktopError;
use crate::platform::file_dialog::FileDialog;
use crate::models::TransportSnapshot;

use super::missing_media::{collect_missing_media, MissingMediaEntry};
use super::{
    build_empty_song, build_template_song, copy_project_audio_files, default_new_session_file_name,
    default_project_file_name, default_session_name, emit_project_load_progress,
    library_manifest_path, list_library_assets, project_root, read_library_manifest,
    resolve_audio_file_path,
    strip_song_to_template, timestamp_suffix, ui_locale, write_library_manifest,
    write_library_manifest_assets, AudioChangeImpact, DesktopSession, LIBRARY_MANIFEST_FILE_NAME,
};

/// What creating a project does when its `<name>/` folder already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExistingProjectDir {
    /// Fail and ask for another name — the desktop save dialog, where the user
    /// typed the name themselves.
    Refuse,
    /// Inflate into the folder unless it already holds a session. The mobile
    /// "choose folder" flow uses it when the user picked a folder named like the
    /// session, so it isn't nested as `<name>/<name>/`.
    ReuseIfNoSession,
}

fn dir_holds_ltsession(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ltsession"))
            })
        })
        .unwrap_or(false)
}

impl DesktopSession {
    pub fn ensure_song_loaded_for_external_import(
        &mut self,
        app: &AppHandle,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        if self.engine.song().is_some() {
            return Ok(());
        }

        let base_dir = project_root(app).join("imports");
        fs::create_dir_all(&base_dir)?;

        let mut attempt = 0_u32;
        let (song_dir, song_file_path) = loop {
            let suffix = timestamp_suffix();
            let folder_name = if attempt == 0 {
                format!("import-session-{suffix}")
            } else {
                format!("import-session-{suffix}-{attempt}")
            };
            let candidate_dir = base_dir.join(&folder_name);
            if !candidate_dir.exists() {
                break (
                    candidate_dir.clone(),
                    candidate_dir.join("import-session.ltsession"),
                );
            }
            attempt = attempt.saturating_add(1);
        };

        fs::create_dir_all(song_dir.join("audio"))?;
        fs::create_dir_all(song_dir.join("cache").join("waveforms"))?;
        write_library_manifest(&song_dir, &[])?;

        let song = build_empty_song(
            format!("song_import_{}", timestamp_suffix()),
            "Import Reaper/Ableton".to_string(),
        );
        save_song_to_file(&song_file_path, &song)?;
        self.load_song_from_path(song, song_dir, audio)?;
        self.song_file_path = Some(song_file_path);

        eprintln!("[libretracks-import] bootstrap empty session created for wizard import");

        Ok(())
    }

    pub fn create_song(
        &mut self,
        app: &AppHandle,
        audio: &AudioController,
    ) -> Result<Option<TransportSnapshot>, DesktopError> {
        let default_directory = project_root(app).join("songs");
        // The user picks the .ltsession name + parent location with the native
        // save dialog. We then create a project folder named after the file
        // stem and place the .ltsession (plus audio/, cache/) inside it —
        // Ableton-style. This means a user can pick "MyShow.ltsession" in
        // any folder without first having to create a MyShow/ subfolder.
        let target_pick = FileDialog::new()
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.createProject"))
            .set_directory(&default_directory)
            .add_filter("LibreTracks Session", &["ltsession"])
            .set_file_name(&default_new_session_file_name(audio))
            .save_file();

        let Some(target_pick) = target_pick else {
            return Ok(None);
        };

        self.create_song_at_path(target_pick, ExistingProjectDir::Refuse, audio)
            .map(Some)
    }

    /// Heavy half of `create_song`: writes the project folder + .ltsession and
    /// loads it into the engine. Split out from the native dialog so the
    /// command layer can run this on a worker thread — running it on the main
    /// thread (as a sync Tauri command does) freezes the macOS run loop and
    /// hangs the window on the "Applying changes" overlay.
    pub fn create_song_at_path(
        &mut self,
        target_pick: PathBuf,
        existing_dir: ExistingProjectDir,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        // Title the session after the name the user typed in the save dialog,
        // like the template path below does.
        let title = target_pick
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_owned)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| default_session_name(ui_locale(audio).as_deref()).to_owned());
        let song_id = format!("song_{}", timestamp_suffix());
        let song = build_empty_song(song_id, title);
        self.create_song_at_path_with(target_pick, existing_dir, song, Vec::new(), audio)
    }

    /// Create a brand-new project at `target_pick` whose arrangement structure
    /// comes from a `.lttemplate` file (tracks, folder hierarchy and routing).
    /// The template is loaded, stripped of any residual clips/regions and given
    /// fresh entity ids/title so the resulting session is a clean slate ready to
    /// receive audio (see [`build_template_song`]).
    pub fn create_song_from_template_path(
        &mut self,
        template_path: PathBuf,
        target_pick: PathBuf,
        existing_dir: ExistingProjectDir,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let template_song = load_song_from_file(&template_path).map_err(|error| {
            DesktopError::AudioCommand(format!(
                "no se pudo leer la plantilla \"{}\": {error}",
                template_path.display()
            ))
        })?;

        let project_name = target_pick
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_owned)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| default_session_name(ui_locale(audio).as_deref()).to_owned());
        let song_id = format!("song_{}", timestamp_suffix());
        let song = build_template_song(template_song, song_id, project_name);
        let mix_scenes = template_mix_scenes(&template_path);

        self.create_song_at_path_with(target_pick, existing_dir, song, mix_scenes, audio)
    }

    /// Shared body for creating a new on-disk project (empty or from a
    /// template): builds the Ableton-style folder layout, writes the session
    /// document and loads it into the engine. `song` is whatever arrangement the
    /// caller wants the fresh project to start with.
    fn create_song_at_path_with(
        &mut self,
        target_pick: PathBuf,
        existing_dir: ExistingProjectDir,
        song: Song,
        mix_scenes: Vec<MixScene>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let parent_dir = target_pick.parent().map(Path::to_path_buf).ok_or_else(|| {
            DesktopError::AudioCommand("no se pudo determinar la carpeta destino".into())
        })?;
        let project_name = target_pick
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_owned)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                DesktopError::AudioCommand("el nombre del proyecto no es valido".into())
            })?;

        let song_dir = parent_dir.join(&project_name);
        let reusable = existing_dir == ExistingProjectDir::ReuseIfNoSession
            && song_dir.is_dir()
            && !dir_holds_ltsession(&song_dir);
        if song_dir.exists() && !reusable {
            return Err(DesktopError::AudioCommand(format!(
                "ya existe una carpeta llamada \"{}\" en esa ubicacion. Elige otro nombre.",
                project_name
            )));
        }
        let target_song_file = song_dir.join(format!("{}.ltsession", project_name));

        fs::create_dir_all(song_dir.join("audio"))?;
        fs::create_dir_all(song_dir.join("cache").join("waveforms"))?;
        write_library_manifest(&song_dir, &[])?;
        let automation = AutomationDocument {
            mix_scenes,
            ..AutomationDocument::default()
        };
        save_automation(&song_dir, &automation)
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;

        let save_started_at = Instant::now();
        save_song_to_file(&target_song_file, &song)?;
        self.perf_metrics.song_save_millis = save_started_at.elapsed().as_millis();
        self.load_song_from_path(song, song_dir, audio)?;
        self.song_file_path = Some(target_song_file);

        Ok(self.snapshot())
    }

    /// Serialize the currently loaded session as a portable `.lttemplate` file
    /// at `template_path`. Only the organizational structure is kept (tracks,
    /// folder hierarchy, routing, names and colors); clips, regions, markers and
    /// per-track mix are dropped so the template is a clean starting point.
    ///
    /// The session's mix scenes travel too (plan live-scenes, paso 07), in a
    /// `mixScenes` key next to the song: rules by song, folder or name make
    /// sense in any session, rules by track id do not and are left out (see
    /// `scenes_for_template`). An older app reads the song and ignores the
    /// key. Returns how many rules were left out.
    pub fn save_current_as_template(&self, template_path: PathBuf) -> Result<usize, DesktopError> {
        let song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let template = strip_song_to_template(song);
        let (mix_scenes, dropped_rules) = scenes_for_template(&self.automation.mix_scenes);
        if mix_scenes.is_empty() {
            save_song_to_file(&template_path, &template)?;
            return Ok(dropped_rules);
        }
        let mut document: serde_json::Value = serde_json::from_str(&serialize_song_document(&template)?)
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        document["mixScenes"] = serde_json::to_value(&mix_scenes)
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        let json = serde_json::to_string_pretty(&document)
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        if let Some(parent) = template_path.parent() {
            fs::create_dir_all(parent)?;
        }
        libretracks_project::write_file_atomically(&template_path, json.as_bytes())?;
        Ok(dropped_rules)
    }

    pub fn save_project(&mut self) -> Result<TransportSnapshot, DesktopError> {
        let song_file_path = self.current_song_file_path()?;
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let song = self.song_for_disk()
            .ok_or(DesktopError::NoSongLoaded)?;

        let save_started_at = Instant::now();
        save_song_to_file(&song_file_path, &song)?;
        save_automation(&song_dir, &self.automation)
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        self.perf_metrics.song_save_millis = save_started_at.elapsed().as_millis();
        Ok(self.snapshot())
    }

    /// Flush the loaded session to disk before it stops being the current one.
    ///
    /// Called when the session is about to be replaced (opening another
    /// project, creating one, importing a `.ltset`) and when the app is
    /// quitting. Best-effort by design: there is no user to answer a dialog at
    /// these moments, and a failure here must never block the quit or leave the
    /// app wedged with a half-loaded session — so we log and carry on rather
    /// than propagating. No-op when no session is loaded yet.
    pub fn save_current_session_before_close(&mut self) {
        if self.engine.song().is_none() || self.song_dir.is_none() {
            return;
        }
        if let Err(error) = self.save_project() {
            eprintln!("[libretracks-session] autosave before close failed: {error}");
        }
        // Android: soltar los descriptores de los `content://` que esta sesión
        // tenía abiertos. Mantienen vivo el fichero para el sistema, y
        // acumularlos de sesión en sesión es una fuga lenta. La siguiente los
        // vuelve a abrir cuando los necesite.
        #[cfg(target_os = "android")]
        crate::platform::android_content_uri::release_all();
    }

    /// Inventario de audio que la sesión referencia y no está en disco.
    ///
    /// Lista vacía cuando no falta nada, que es el caso normal. **No bloquea la
    /// apertura ni falla**: la sesión se abre igual y suena lo que pueda sonar.
    pub fn missing_media(&self) -> Result<Vec<MissingMediaEntry>, DesktopError> {
        let Some(song_dir) = self.song_dir.as_ref() else {
            return Ok(Vec::new());
        };
        let Some(song) = self.engine.song() else {
            return Ok(Vec::new());
        };
        Ok(collect_missing_media(song_dir, song))
    }

    /// Quitar de la sesión un fichero que falta: los clips (audio y vídeo) que
    /// lo usan y sus entradas de la biblioteca.
    ///
    /// Es la salida para lo que no se va a volver a enlazar —el fichero se
    /// borró a propósito—. Sin esto no había forma de librarse de él: la
    /// biblioteca se niega a borrar un audio que usa algún clip, y la pantalla
    /// de archivos que faltan solo sabía reenlazar. Un solo paso de deshacer
    /// devuelve los clips; las regiones se conservan aunque se queden vacías,
    /// porque perder una canción entera por un audio que falta sería peor.
    /// El disco no se toca: el fichero ya no está.
    pub fn remove_missing_file(
        &mut self,
        file_path: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        if resolve_audio_file_path(&song_dir, file_path).is_file() {
            return Err(DesktopError::AudioCommand(
                "the file is not missing: delete it from the library instead".into(),
            ));
        }

        let normalized = super::library::normalize_library_file_path(file_path);
        let names_it = |path: &str| super::library::normalize_library_file_path(path) == normalized;
        song.clips.retain(|clip| !names_it(&clip.file_path));
        song.video_clips.retain(|clip| !names_it(&clip.file_path));

        super::video_library::forget_video_entries(&song_dir, &normalized)?;
        if let Some(mut manifest) = read_library_manifest(&song_dir)? {
            manifest.file_paths.retain(|path| !names_it(path));
            manifest.assets.retain(|asset| !names_it(&asset.file_path));
            let manifest_json = serde_json::to_vec_pretty(&manifest)
                .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
            libretracks_project::write_file_atomically(
                &library_manifest_path(&song_dir),
                &manifest_json,
            )?;
        }
        self.waveform_cache.remove(&song_dir, &normalized);

        super::prune_auto_created_empty_tracks(&mut song);
        super::refresh_song_duration(&mut song);
        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;
        Ok(self.snapshot())
    }

    pub fn resolve_missing_file(
        &mut self,
        old_path: &str,
        new_path: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.relink_file_paths(&[(old_path.to_string(), new_path.to_string())], audio)
    }

    /// Repoint every reference to each `old` path at its `new` path, as ONE
    /// edit, and save: clips, video clips, the clips stored by arrangements,
    /// the library and the video library.
    ///
    /// Shared by relinking a missing file (one pair) and by collecting the
    /// session's external files into its folder (one pair per copied file).
    /// Paths are matched exactly as stored, which is how the planner reported
    /// them.
    pub fn relink_file_paths(
        &mut self,
        mapping: &[(String, String)],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let song_file_path = self.current_song_file_path()?;
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let by_old: std::collections::HashMap<&str, &str> = mapping
            .iter()
            .map(|(old, new)| (old.as_str(), new.as_str()))
            .collect();
        let repoint = |path: &mut String| {
            if let Some(new_path) = by_old.get(path.as_str()) {
                *path = (*new_path).to_string();
            }
        };

        for clip in song.clips.iter_mut() {
            repoint(&mut clip.file_path);
        }
        for clip in song.video_clips.iter_mut() {
            repoint(&mut clip.file_path);
        }
        // El original de un arreglo y sus bloques editados guardan sus
        // propios clips.
        for structure in song.structures_mut() {
            for clip in structure.stored_clips_mut() {
                repoint(&mut clip.file_path);
            }
            for clip in structure.stored_video_clips_mut() {
                repoint(&mut clip.file_path);
            }
        }
        for (old_path, new_path) in mapping {
            super::video_library::relink_video_entries(&song_dir, old_path, new_path)?;
        }

        if let Some(mut manifest) = read_library_manifest(&song_dir)? {
            for file_path in manifest.file_paths.iter_mut() {
                repoint(file_path);
            }
            for asset in manifest.assets.iter_mut() {
                repoint(&mut asset.file_path);
            }
            let manifest_json = serde_json::to_vec_pretty(&manifest)
                .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
            libretracks_project::write_file_atomically(
                &library_manifest_path(&song_dir),
                &manifest_json,
            )?;
        }

        // Waveforms now live in the global per-file cache keyed by the audio's
        // path+size+mtime. Renaming the audio simply maps to a different cache
        // entry: the new path migrates/regenerates on next load and the old
        // entry is reclaimed by the cache's purge — there is nothing per-project
        // to move here. We only drop the stale in-memory entry.
        for (old_path, _) in mapping {
            self.waveform_cache.remove(&song_dir, old_path);
        }
        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;

        let save_started_at = Instant::now();
        let saved_song = self.song_for_disk()
            .ok_or(DesktopError::NoSongLoaded)?;
        save_song_to_file(&song_file_path, &saved_song)?;
        self.perf_metrics.song_save_millis = save_started_at.elapsed().as_millis();

        Ok(self.snapshot())
    }

    pub fn save_project_as(&mut self) -> Result<Option<TransportSnapshot>, DesktopError> {
        let song = self.song_for_disk()
            .ok_or(DesktopError::NoSongLoaded)?;

        let target_pick = FileDialog::new()
            .add_filter("LibreTracks Session", &["ltsession"])
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.saveProjectAs"))
            .set_file_name(&default_project_file_name(&song.title))
            .save_file();

        let Some(target_pick) = target_pick else {
            return Ok(None);
        };

        self.save_project_as_to_path(target_pick).map(Some)
    }

    /// Heavy half of `save_project_as`: copies the project's audio and writes
    /// the new .ltsession. Split out from the native dialog so the command
    /// layer can run it on a worker thread instead of freezing the macOS main
    /// run loop. See [`create_song_at_path`](Self::create_song_at_path).
    pub fn save_project_as_to_path(
        &mut self,
        target_pick: PathBuf,
    ) -> Result<TransportSnapshot, DesktopError> {
        let source_song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let song = self.song_for_disk()
            .ok_or(DesktopError::NoSongLoaded)?;

        // Save As mirrors Create: the user picks <name>.ltsession in any
        // folder, and we create a <name>/ subfolder containing the session
        // file plus audio/ and cache/.
        let parent_dir = target_pick.parent().map(Path::to_path_buf).ok_or_else(|| {
            DesktopError::AudioCommand("no se pudo determinar la carpeta destino".into())
        })?;
        let project_name = target_pick
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_owned)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                DesktopError::AudioCommand("el nombre del proyecto no es valido".into())
            })?;

        let target_song_dir = parent_dir.join(&project_name);
        if target_song_dir.exists() && target_song_dir != source_song_dir {
            return Err(DesktopError::AudioCommand(format!(
                "ya existe una carpeta llamada \"{}\" en esa ubicacion. Elige otro nombre.",
                project_name
            )));
        }
        let target_song_file = target_song_dir.join(format!("{}.ltsession", project_name));

        let save_started_at = Instant::now();
        let library_assets = list_library_assets(&source_song_dir, Some(&song))?;
        let library_file_paths = library_assets
            .iter()
            .map(|asset| asset.file_path.clone())
            .collect::<Vec<_>>();
        copy_project_audio_files(
            &source_song_dir,
            &target_song_dir,
            &song,
            &library_file_paths,
        )?;
        write_library_manifest_assets(&target_song_dir, &library_assets)?;
        save_song_to_file(&target_song_file, &song)?;
        save_automation(&target_song_dir, &self.automation)
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        // "Save as" of a reference session is still a reference session.
        if let Some(reference) = &self.reference {
            libretracks_project::reference::write_reference_file(&target_song_dir, reference)?;
        }
        libretracks_project::reference::write_reference_regions(&target_song_dir, &self.reference_regions)?;
        self.perf_metrics.song_save_millis = save_started_at.elapsed().as_millis();

        self.song_dir = Some(target_song_dir.clone());
        self.song_file_path = Some(target_song_file);
        self.prime_waveform_cache(&target_song_dir, &song)?;

        Ok(self.snapshot())
    }

    /// Resolve the source data for a whole-session `.ltset` export: the live
    /// song dir, the in-memory song (so unsaved edits are captured), and the
    /// sidecar files that must travel with it. Automation is flushed to disk
    /// first so its sidecar reflects the current state, mirroring `save_project`.
    pub fn prepare_session_package_export(
        &self,
    ) -> Result<(PathBuf, Song, Vec<SidecarFile>), DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let song = self.song_for_disk()
            .ok_or(DesktopError::NoSongLoaded)?;

        // Flush automation so the bundled sidecar matches the live session.
        save_automation(&song_dir, &self.automation)
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;

        // `reference.json` travels as a sidecar (missing ones are skipped), so
        // a reference session exported again stays one when it is opened.
        let sidecars = vec![
            SidecarFile {
                file_name: libretracks_project::reference::REFERENCE_FILE_NAME.to_string(),
            },
            SidecarFile {
                file_name: libretracks_project::reference::REFERENCE_REGIONS_FILE_NAME.to_string(),
            },
            SidecarFile {
                file_name: LIBRARY_MANIFEST_FILE_NAME.to_string(),
            },
            SidecarFile {
                file_name: AUTOMATION_FILE_NAME.to_string(),
            },
        ];

        Ok((song_dir, song, sidecars))
    }

    /// Slow half of the `.ltset` import: inflate the archive into a freshly
    /// created project folder. Takes no `&self` and MUST run off the session
    /// lock — a full set is gigabytes, and holding the lock across it wedges
    /// every session-touching command (the UI goes unresponsive).
    ///
    /// `target_song_dir` must not already exist (the caller picks a
    /// name/location and we own the folder). Pair with
    /// [`Self::open_extracted_session_package`], which is the fast,
    /// session-bound half.
    pub fn extract_session_package_off_lock(
        app: &AppHandle,
        package_path: &Path,
        target_song_dir: &Path,
    ) -> Result<ExtractedSessionPackage, DesktopError> {
        Self::reject_existing_target_dir(target_song_dir)?;

        let progress = Self::extraction_progress_reporter(app);
        let mut file = std::fs::File::open(package_path)?;
        let options = super::video_library::package_extract_options(app, &mut file, target_song_dir);
        crate::rhythm::install_package_samples_from(app, &mut file);
        let extracted = libretracks_project::extract_session_package_from_reader_with_options(
            target_song_dir,
            file,
            options,
            progress,
        )
        .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        Self::remember_videos_left_out(&extracted);
        Ok(extracted)
    }

    /// Paso 08 §2 of plan video-mobile: a session whose videos stayed in the
    /// package on purpose says so in its `library.json`.
    fn remember_videos_left_out(extracted: &ExtractedSessionPackage) {
        if extracted.videos_left_out {
            if let Err(error) = super::video_library::mark_videos_left_out(&extracted.song_dir) {
                eprintln!("[libretracks-video] no se pudo anotar la sesión sin vídeos: {error}");
            }
        }
    }

    /// Same as [`Self::extract_session_package_off_lock`], but reading the
    /// package from an open handle instead of a path.
    ///
    /// Android's import uses this: the SAF gives us a descriptor, not a
    /// filesystem path, and copying the whole archive into private storage just
    /// to get a path cost 2.02 GiB of writes on a real set.
    /// See docs/plans/completed/android-low-end/04-import-sin-staging.md.
    // Only the Android import calls this, and a desktop `cargo check` does not
    // compile that branch — so it looks dead here while being load-bearing there.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn extract_session_package_from_reader_off_lock<R: std::io::Read + std::io::Seek>(
        app: &AppHandle,
        reader: R,
        target_song_dir: &Path,
    ) -> Result<ExtractedSessionPackage, DesktopError> {
        Self::reject_existing_target_dir(target_song_dir)?;

        let progress = Self::extraction_progress_reporter(app);
        let mut reader = reader;
        let options =
            super::video_library::package_extract_options(app, &mut reader, target_song_dir);
        crate::rhythm::install_package_samples_from(app, &mut reader);
        let extracted = libretracks_project::extract_session_package_from_reader_with_options(
            target_song_dir,
            reader,
            options,
            progress,
        )
        .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        Self::remember_videos_left_out(&extracted);
        Ok(extracted)
    }

    fn reject_existing_target_dir(target_song_dir: &Path) -> Result<(), DesktopError> {
        if target_song_dir.exists() {
            return Err(DesktopError::AudioCommand(format!(
                "ya existe una carpeta llamada \"{}\" en esa ubicacion. Elige otro nombre.",
                target_song_dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("proyecto")
            )));
        }
        Ok(())
    }

    /// Progress callback shared by both extraction routes.
    ///
    /// Decompression occupies the 8–40% band; audio prep takes over after.
    /// Emits only when the whole-number percent actually changes: a full set
    /// has thousands of entries and one IPC event each floods the WebView.
    fn extraction_progress_reporter(app: &AppHandle) -> impl FnMut(usize, usize) + '_ {
        emit_project_load_progress(app, 8, "Descomprimiendo sesion...".into(), 0, 0, 0, 0);
        let mut last_percent = 8u8;
        move |done, total| {
            if total > 0 {
                let percent = (8 + ((done as f64 / total as f64) * 32.0) as u32).min(40) as u8;
                if percent != last_percent {
                    last_percent = percent;
                    emit_project_load_progress(
                        app,
                        percent,
                        "Descomprimiendo sesion...".into(),
                        0,
                        0,
                        0,
                        0,
                    );
                }
            }
        }
    }

    /// Fast half of the `.ltset` import: open the already-inflated folder as a
    /// new session, replacing whatever was loaded. This is the "create at home,
    /// open at the venue" flow — it does NOT merge into the current session.
    pub fn open_extracted_session_package(
        &mut self,
        app: &AppHandle,
        audio: &AudioController,
        extracted: ExtractedSessionPackage,
    ) -> Result<TransportSnapshot, DesktopError> {
        // An Optimized package ships PCM baked at one rate. Match the device to
        // it BEFORE any source is registered, or the whole point is lost: the
        // engine would decode and resample every prepared file back to whatever
        // the driver happened to open at — the exact work this package exists to
        // have already done. Best-effort, like the session-wide alignment: a
        // driver that refuses just means we convert, as before.
        if let Some(rate) = extracted.prepared_sample_rate {
            let (engine_rate, supported) = audio.current_sample_rate_capabilities();
            if engine_rate != rate && (supported.is_empty() || supported.contains(&rate)) {
                if let Err(error) = audio.set_output_sample_rate(rate) {
                    crate::infra::error_log::write_error(&format!(
                        "could not switch to {rate} Hz for a prepared package: {error}"
                    ));
                }
            }
        }

        self.begin_open_project_from_path(app, audio, extracted.song_file)?;
        Ok(self.snapshot())
    }

    pub fn open_project_from_dialog(
        &mut self,
        app: &AppHandle,
        audio: &AudioController,
    ) -> Result<Option<TransportSnapshot>, DesktopError> {
        let song_file = FileDialog::new()
            .add_filter("LibreTracks Session", &["ltsession"])
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.selectSessionFile"))
            .pick_file();

        let Some(song_file) = song_file else {
            return Ok(None);
        };

        self.open_project_from_path(app, audio, song_file).map(Some)
    }

    pub fn open_project_from_path(
        &mut self,
        app: &AppHandle,
        audio: &AudioController,
        song_file: PathBuf,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.begin_open_project_from_path(app, audio, song_file)?;
        self.wait_for_project_audio_preparation(app, audio)?;

        Ok(self.snapshot())
    }

    pub fn begin_open_project_from_path(
        &mut self,
        app: &AppHandle,
        audio: &AudioController,
        song_file: PathBuf,
    ) -> Result<TransportSnapshot, DesktopError> {
        let song_dir = song_file
            .parent()
            .map(std::path::Path::to_path_buf)
            .ok_or_else(|| {
                DesktopError::AudioCommand("session.ltsession must live inside a folder".into())
            })?;

        // Take macOS folder access for the session we are about to open. Every
        // open path funnels through here, so this covers the file dialog, the
        // landing screen's recent sessions, `.ltset` import and templates alike.
        //
        // Acquired into a local for now and only moved into `self` once the new
        // session is actually loaded: the load first flushes and closes the
        // *previous* session (save_current_session_before_close writes into its
        // folder), so the outgoing grant must stay live until that is done.
        //
        // Re-bookmarking on each open keeps the stored grant fresh and records
        // one for sessions first opened through a path that never saw a dialog.
        // No-ops off macOS.
        crate::platform::macos_bookmarks::remember_folder(app, &song_dir);
        let folder_access = crate::platform::macos_bookmarks::acquire_folder(app, &song_dir);

        emit_project_load_progress(app, 5, "Leyendo archivo de proyecto...".into(), 0, 0, 0, 0);
        let (mut song, crossfade_recovery) =
            libretracks_project::load_song_from_file_with_recovery(&song_file)?;
        heal_song_duration_for_regions(&mut song);
        // Plan crossfade, paso 10: lo que una versión vieja descartó y se pudo
        // (o no) recuperar del libro. El frontend lo muestra con «Entendido».
        if !crossfade_recovery.is_empty() {
            let _ = tauri::Emitter::emit(app, "session:crossfade-recovery", &crossfade_recovery);
        }

        emit_project_load_progress(app, 10, "Proyecto leido.".into(), 0, 0, 0, 0);
        // Align the engine rate with this session's audio BEFORE registering
        // any source: sources are baked to the engine rate, so this is the last
        // moment the choice is free. Never fails the load.
        let user_pinned_rate = audio
            .current_settings()
            .ok()
            .and_then(|settings| settings.output_sample_rate);
        let sample_rate_notice =
            self.align_engine_sample_rate_to_session(app, audio, &song, &song_dir, user_pinned_rate);
        emit_project_load_progress(app, 14, "Cargando sesion de audio...".into(), 0, 0, 0, 0);
        self.load_song_from_path(song, song_dir, audio)?;

        // The previous session is now flushed and closed, so its grant can go.
        // This one has to outlive the load: playback streams audio off disk as
        // the playhead advances, so releasing the grant once loading finished
        // (as 1.10 did, by holding it in a local on the loader thread) put every
        // later read back under TCC and made macOS prompt for file access in the
        // middle of playback.
        self.folder_access = folder_access;

        if let Some(notice) = sample_rate_notice {
            emit_project_load_progress(app, 16, notice, 0, 0, 0, 0);
        }
        emit_project_load_progress(
            app,
            18,
            "Registrando fuentes de audio...".into(),
            0,
            0,
            0,
            0,
        );
        self.song_file_path = Some(song_file);

        Ok(self.snapshot())
    }

    /// Heavy half of the package-import flow: unpacks the .ltpkg and decodes
    /// its sources. Split out from the native dialog so the command layer can
    /// run it on a worker thread instead of freezing the macOS main run loop.
    /// See [`create_song_at_path`](Self::create_song_at_path).
    /// Read the destination dir for a package import. The caller uses this to
    /// run the slow decompression (`extract_song_package`) WITHOUT holding the
    /// session lock — see `start_import_song_package_from_path`.
    pub fn package_import_song_dir(&self) -> Result<PathBuf, DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        // Confirm a song is loaded now so the caller fails fast before doing the
        // expensive extraction; we re-clone the (possibly newer) song under the
        // lock when applying.
        self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        Ok(song_dir)
    }

    /// Merge an already-decompressed package (`extract_song_package`) into the
    /// current song. This is the fast, session-bound half of an import; the
    /// caller holds the session lock only for this call, never for the
    /// decompression that precedes it.
    pub fn import_song_from_extracted(
        &mut self,
        app: &AppHandle,
        audio: &AudioController,
        extracted: ExtractedSongPackage,
        insert_at_seconds: f64,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.song_dir.as_ref().ok_or(DesktopError::NoSongLoaded)?;
        self.engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        // Merge WITHOUT blocking on source decode. This phase repoints copied
        // audio, persists the structure (StructureRebuild → the engine's
        // incremental upsert), and primes the waveform cache — all fast — giving
        // the frontend a complete song (tracks + clips + waveform placeholders).
        // The sources are enqueued for background decode by the upsert; we do
        // NOT wait for them here. Play is progressive (decoded head audible, rest
        // silent — R5). Previously this also unzipped under the session lock,
        // which froze the UI for the whole import of a large package.
        let inserted =
            self.import_song_package_no_wait(app, extracted, insert_at_seconds, audio)?;

        Ok(inserted.snapshot)
    }
}

/// The mix scenes a `.lttemplate` carries (paso 07). A template from before
/// the plan has none; a key that does not parse is ignored rather than
/// failing the new session: the scenes are a bonus, the structure is the
/// template.
pub(super) fn template_mix_scenes(template_path: &Path) -> Vec<MixScene> {
    fs::read_to_string(template_path)
        .ok()
        .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
        .and_then(|document| document.get("mixScenes").cloned())
        .and_then(|scenes| serde_json::from_value(scenes).ok())
        .unwrap_or_default()
}

/// Sessions saved by «Nueva canción» before it refreshed the duration have
/// regions past `duration_seconds`, and the engine refuses the whole load with
/// "Region X is outside its song". Only grows the duration: a session whose
/// saved duration already covers its regions loads exactly as before.
pub(super) fn heal_song_duration_for_regions(song: &mut Song) {
    let max_region_end = song
        .regions
        .iter()
        .map(|region| region.end_seconds)
        .fold(0.0_f64, f64::max);
    if max_region_end > song.duration_seconds {
        song.duration_seconds = max_region_end;
    }
}
