//! Rust mirror of the C++ EngineCommand types.
//! Serializes to the same JSON schema the C++ layer expects.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum EngineCommand {
    LoadSession {
        project_json: String,
    },

    Play,
    Pause,
    Stop,

    SeekAbsolute {
        frame: i64,
    },
    SeekRelative {
        delta_frames: i64,
    },

    JumpToMarker {
        marker_id: String,
    },
    JumpToRegion {
        region_id: String,
    },
    JumpToSong {
        song_id: String,
    },
    JumpToNextSong,
    JumpToPreviousSong,

    ScheduleJump {
        jump_id: String,
        target: JumpTarget,
        trigger: JumpTrigger,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger_frame: Option<i64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        suppress_seek_fade: bool,
    },
    CancelScheduledJump {
        jump_id: String,
    },
    CancelAllScheduledJumps,
    ReplaceScheduledJump {
        jump_id: String,
        new_target: JumpTarget,
        new_trigger: JumpTrigger,
    },

    SetTrackGain {
        track_id: String,
        gain: f32,
    },
    SetTrackPan {
        track_id: String,
        pan: f32,
    },
    /// EQ entero de la pista (plan track-eq, D8): el `TrackEq` del core tal
    /// cual (camelCase). `None` = quitar el EQ. El motor lo lee tolerante.
    /// Pista que alimenta el RTA del editor de EQ; vacío = apagado (el
    /// mezclador deja de copiar).
    SetTrackAnalyzer {
        #[serde(default)]
        track_id: String,
    },
    SetTrackEq {
        track_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eq: Option<serde_json::Value>,
        /// Rampa de cue (plan track-eq-2, E4): el cambio se recorre en este
        /// tiempo en vez de los ~10 ms de siempre. Ausente = el corto.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        smoothing_ms: Option<f64>,
    },
    /// EQ de máster de una canción (plan track-eq-2, E10), por región.
    /// `None` = quitarlo. El motor lo lee tolerante.
    SetSongMasterEq {
        region_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eq: Option<serde_json::Value>,
    },
    SetTrackMute {
        track_id: String,
        mute: bool,
    },
    SetTrackSolo {
        track_id: String,
        solo: bool,
    },
    SetTrackAudioRoute {
        track_id: String,
        audio_to: String,
    },
    SetTrackTransposeEnabled {
        track_id: String,
        enabled: bool,
    },
    StartMasterFade {
        target_gain: f32,
        duration_seconds: f64,
        /// Where the ramp starts; `None` = the current gain. Fade in from
        /// silence needs it: the mixer applies only the latest request per
        /// block, so a separate "go to 0" request can be coalesced away.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_gain: Option<f32>,
    },

    /// Redundancy pilot tone (step 08): a sine on one physical output,
    /// replacing the mix there. `channel` is 1-based, as on the interface.
    SetPilotTone {
        enabled: bool,
        channel: i32,
        frequency_hz: f64,
        level_db: f32,
    },

    SetMetronomeEnabled {
        enabled: bool,
    },
    SetMetronomeVolume {
        volume: f32,
    },
    SetMetronomeOutputRoute {
        route: String,
    },
    SetMetronomeConfig {
        enabled: bool,
        volume: f32,
        route: String,
        accent_enabled: bool,
        accent_preset: i32,
        beat_preset: i32,
        accent_pitch: f32,
        beat_pitch: f32,
        subdivision: i32,
        subdivision_preset: i32,
        subdivision_pitch: f32,
        subdivision_gain: f32,
        /// Accent every main beat of 6/8, 9/8, 12/8, not only beat 1.
        #[serde(default)]
        compound_accents: bool,
    },

    SetVoiceGuideConfig {
        enabled: bool,
        volume: f32,
        route: String,
        /// Bars of announcement/count-in before a marker (1..4).
        lead_bars: i32,
        /// false = speak the section name only, no beat count.
        count_in_enabled: bool,
        /// Global count layout (`lt::VoiceGuideCountStyle`: 0 = "1 2 3 4",
        /// 1 = "1 . 2 . | 1 2 3 4", 2 = half time). A song may override it
        /// with `RegionUpdate::voice_guide_count_style`.
        #[serde(default)]
        count_style: i32,
        /// «Solo en saltos» (estilo AbleSet): la voz solo anuncia los saltos
        /// programados y el motor calla las pistas con rol Guide mientras lo
        /// hace. Ausente = false (el comportamiento de siempre).
        #[serde(default)]
        jumps_only: bool,
    },

    /// Decode and install the voice-guide clip bank for a language. The engine
    /// reads `<voices_dir>/<lang>/{sections,counts}/*.wav`. Decoding happens off
    /// the audio thread; the new bank is swapped in atomically.
    LoadVoiceGuideBank {
        voices_dir: String,
        lang: String,
        /// Anuncios personalizados: los WAV de la carpeta de cues que una
        /// marca `custom_cue` dice por su nombre. Ver
        /// `libretracks_core::custom_cues`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        custom_cues: Vec<CustomCueSource>,
    },
    /// Play one recording through the voice guide's output, with or without
    /// the transport. An empty path stops it.
    PreviewVoiceCue {
        path: String,
    },

    /// Pause the transport by itself on the exact frame where a song (region)
    /// ends instead of rolling into the next one. Off by default. A jump due on
    /// that same boundary still wins. The mixer counts each such pause in the
    /// snapshot (`pitch.mixer_song_end_pause_count`) so the host can mirror it.
    SetPauseAtSongEnd {
        enabled: bool,
    },

    /// Physical stereo outputs of the Master and Monitor buses: `auto` (first
    /// and second enabled pair) or `ext:a-b`, 0-based like the track routes.
    /// Applied between blocks, without reopening the device.
    SetBusOutputs {
        master: String,
        monitor: String,
    },

    /// "Vamp between songs": pause on a song end like `SetPauseAtSongEnd`
    /// (counted in the same snapshot counter), but keep the click going at the
    /// ended song's tempo and meter, and a pad that stops with the transport
    /// sounding, until the next `Play`.
    SetSongGapVamp {
        enabled: bool,
    },

    /// Crossfade reducido (plan crossfade, D14): la saliente baja a silencio en
    /// medio segundo de la ventana y deja de renderizarse. Para gama baja.
    SetCrossfadeShort {
        enabled: bool,
    },

    /// Silence a holding vamp between songs without playing: a user Pause or
    /// Stop. Never sent for the host's own mirror of the song-end pause.
    EndSongGapVamp,

    /// Where the track (and folder) meters measure. A global app setting; the
    /// engine keeps it in an atomic the audio thread reads once per block. The
    /// master meter never changes.
    SetTrackMeterMode {
        mode: TrackMeterMode,
    },

    /// Set the ambient-pad config (enable/volume/route/key). Applied
    /// realtime-safely on the next audio block.
    SetPadConfig {
        enabled: bool,
        volume: f32,
        route: String,
        /// 0..11 (C..B) — the currently selected key.
        key: i32,
        /// Installed pad folder name (diagnostics only).
        #[serde(default)]
        pad_id: String,
        /// Soft-entrance duration in seconds; 0 keeps the near-instant default.
        #[serde(default)]
        fade_in_seconds: f32,
        /// Soft-exit duration in seconds on disable; 0 = near-instant.
        #[serde(default)]
        fade_out_seconds: f32,
        /// Seconds the old and new pad overlap on a key/pack change; 0 = fast swap.
        #[serde(default)]
        crossfade_seconds: f32,
        /// When true the pad follows the transport: silent while stopped/paused,
        /// audible again on play, without clearing `enabled`.
        #[serde(default)]
        stop_with_transport: bool,
    },

    /// Loops de batería (plan drum-loops): patrón elegido a mano. Se aplica en
    /// el siguiente bloque conservando la posición y el estado de las filas.
    SetLoopPattern {
        pattern: LoopEnginePattern,
    },
    /// Arranca o para el loop, cuantizado. `playing: true` despierta un stream
    /// suspendido.
    SetLoopTransport {
        playing: bool,
    },
    /// Cambia una fila (cuantizado). `None` deja el valor como está.
    SetLoopRow {
        row: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        variation: Option<i32>,
    },
    /// Todas las filas a una variación (cuantizado).
    SetLoopAllRows {
        variation: i32,
    },
    SetLoopConfig {
        /// `follow` | `free`
        clock_mode: String,
        /// >0 sustituye a la BPM del patrón en modo libre (tap).
        #[serde(default)]
        free_bpm: f64,
        /// `bar` | `beat` | `immediate`
        quantize: String,
        route: String,
        gain: f32,
        /// Arranca con el play de la canción y para con su stop.
        #[serde(default = "default_true")]
        follow_transport: bool,
    },
    /// Loops por canción: el motor carga el de cada región en el frame en que
    /// empieza.
    SetRegionLoops {
        regions: Vec<RegionLoopEngine>,
    },
    /// One shots: los 12 pads del banco activo. Disparar NO es un comando:
    /// va por `Engine::trigger`.
    SetOneShotBank {
        pads: Vec<Option<OneShotEnginePad>>,
    },
    SetOneShotConfig {
        route: String,
        gain: f32,
    },

    /// Decode a single ambient-pad key from disk and swap it into the renderer.
    /// The engine reads `<pads_dir>/<pad_id>/<key>.<ext>`. Decoding happens off
    /// the audio thread; the clip is swapped in atomically.
    LoadPadClip {
        pads_dir: String,
        pad_id: String,
        key: i32,
    },

    SetSongTranspose {
        song_id: String,
        semitones: i32,
    },
    SetRegionTranspose {
        region_id: String,
        semitones: i32,
    },
    /// Hot-toggle warp on a single region without rebuilding the session.
    /// The renderer reads warp_enabled / warp_source_bpm per block, so the
    /// new ratio takes effect on the next audio callback.
    SetRegionWarp {
        region_id: String,
        warp_enabled: bool,
        warp_source_bpm: f64,
    },
    /// Per-song master fader. The mixer multiplies the post-mix bus by this
    /// value while the playhead lies inside the region.
    SetRegionMasterGain {
        region_id: String,
        master_gain: f32,
        /// Seconds to walk there from where it sounds now. 0 = at once.
        #[serde(default)]
        ramp_seconds: f64,
    },
    /// Volume of some clips while their fader moves (the engine declicks it).
    SetClipsGain {
        clip_ids: Vec<String>,
        gain: f32,
    },
    SetSongRegions {
        song_id: String,
        regions: Vec<RegionUpdate>,
    },
    SetSongClips {
        song_id: String,
        clips: Vec<ClipUpdate>,
    },
    SetSongMarkers {
        song_id: String,
        markers: Vec<MarkerUpdate>,
    },
    SetSongTiming {
        song_id: String,
        bpm: f64,
        beats_per_bar: i32,
        beat_unit: i32,
        tempo_markers: Vec<TempoMarkerUpdate>,
        time_signature_markers: Vec<TimeSignatureMarkerUpdate>,
    },
    SetSongTimelineWindow {
        song_id: String,
        clips: Vec<ClipUpdate>,
        regions: Vec<RegionUpdate>,
        markers: Vec<MarkerUpdate>,
        bpm: f64,
        beats_per_bar: i32,
        beat_unit: i32,
        tempo_markers: Vec<TempoMarkerUpdate>,
        time_signature_markers: Vec<TimeSignatureMarkerUpdate>,
        /// True while a drag is IN PROGRESS (live, per-tick updates). The engine
        /// then skips the expensive Bungee warp-voice hard-retime (cursor reset
        /// + FIFO clear + fade-in) for moved clips — re-priming every tick of a
        /// big drag is what buzzes ("trrrr"). The final commit sends live=false
        /// so the voices retime cleanly once, at the drop position.
        #[serde(default)]
        live: bool,
    },

    /// Incrementally upsert a song's full track set WITHOUT a full LoadSession.
    /// The structural-edit path (add/remove/move tracks & clips, import audio)
    /// that replaces LoadSession for in-session changes: the engine copies the
    /// live session, replaces the named song's tracks, registers ONLY new
    /// sources (already-decoded ones are kept), and atomically swaps the session
    /// — so it never stalls the audio thread mid-playback. See
    /// docs/HANDOFF_import_while_playing_glitches.md.
    /// Decode→cache (+ same-pass waveform peaks) files WITHOUT a session, so
    /// preparation starts the moment a file is known (library import / OS drag),
    /// Ableton-style. Already-prepared sources are skipped. The engine's prep
    /// queue + source manager persist, so a later LoadSession reuses these.
    PrepareSources {
        sources: Vec<SourceRef>,
    },

    UpsertSongTracks {
        song_id: String,
        tracks: Vec<TrackUpsert>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sources: Vec<SourceRef>,
        // Carried so the command is a complete structural snapshot (any edit,
        // not just import, can route through it without losing region/marker/
        // timing changes). Reuses the existing update shapes.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        regions: Vec<RegionUpdate>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        markers: Vec<MarkerUpdate>,
        bpm: f64,
        beats_per_bar: i32,
        beat_unit: i32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tempo_markers: Vec<TempoMarkerUpdate>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        time_signature_markers: Vec<TimeSignatureMarkerUpdate>,
    },

    SetOutputDevice {
        device_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        active_channels: Vec<i32>,
    },
    SetSampleRate {
        sample_rate: i32,
    },
    SetBufferSize {
        buffer_size: i32,
    },
    /// Android only: toggle AAudio low-latency mode on the output stream. The
    /// backend reopens the device with the new PerformanceMode. A no-op on
    /// desktop backends, which don't expose this knob.
    SetLowLatency {
        enabled: bool,
    },
    /// Hilos del pool de render de audio. `0` = automático (decide la política
    /// del dispositivo). No es un mando de rendimiento para el músico: lo
    /// expone la pestaña Diagnóstico como control de resolución de problemas,
    /// para no obligar a nadie a lanzar la app desde una terminal con una
    /// variable de entorno. Ver
    /// docs/plans/completed/audio-thread-parallelism/09-politica-de-hilos.md
    SetRenderThreads {
        threads: i32,
    },
    /// Retry opening the last-requested output device after it died and the
    /// engine fell back to its internal silent clock (snapshot
    /// `device.fallback_active == true`). No-op while a hardware stream is
    /// healthy. Sent periodically by the device watchdog until audio returns.
    RecoverOutputDevice,
    /// Pause (`true`) or restart (`false`) the open output stream without
    /// closing it, to let a phone sleep while the app sits idle: a running
    /// AAudio stream holds the system's 'AudioMix' wakelock. The engine
    /// restarts the stream by itself on `Play` and on enabling the pad.
    /// Android host only — desktop backends take a paused stream for a dead
    /// device and switch to the fallback clock.
    SetOutputSuspended {
        suspended: bool,
    },
    /// Close and reopen the configured output device even when it looks
    /// healthy. Sent by the "Resume" prompt after a long idle suspension: a
    /// stream paused for hours can come back silent without reporting an
    /// error, and only a fresh one is known to sound.
    ReopenOutputDevice,
    /// Close the output device and leave it closed so the driver's settings
    /// window, which runs in another process, can use the hardware. Only while
    /// stopped, and always followed by `ReopenOutputDevice`.
    ReleaseOutputDevice,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegionUpdate {
    pub id: String,
    pub name: String,
    pub start_frame: i64,
    pub end_frame: i64,
    pub transpose_semitones: i32,
    #[serde(default)]
    pub warp_enabled: bool,
    /// 0.0 means "no warp" regardless of `warp_enabled`. Use this default when
    /// warp is disabled and the user has not configured a source BPM yet.
    #[serde(default)]
    pub warp_source_bpm: f64,
    /// Automatización de tempo dentro de la región (marcas que cambian la
    /// velocidad del audio), en fotogramas del motor. Vacío = un solo ritmo
    /// para toda la región. Ver `libretracks_core::warp_map` y
    /// `session/warp_map.h`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warp_segments: Vec<WarpSegmentUpdate>,
    /// Cambios de tono audibles dentro de la región, en fotogramas del motor
    /// (línea de tiempo). Vacío = una sola transposición.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pitch_changes: Vec<PitchChangeUpdate>,
    /// Per-song master fader gain. Defaults to unity if absent for back-compat
    /// with engine snapshots that predate the master fader.
    #[serde(default = "default_region_master_gain")]
    pub master_gain: f32,
    /// Song fade in / fade out in engine frames (0 = none). See SongMaster.
    #[serde(default)]
    pub fade_in_frames: i64,
    #[serde(default)]
    pub fade_out_frames: i64,
    /// This song's voice-guide count style (`lt::VoiceGuideCountStyle`), or
    /// -1 to follow the global `SetVoiceGuideConfig::count_style`.
    #[serde(default = "default_region_voice_guide_count_style")]
    pub voice_guide_count_style: i32,
    /// La canción sigue de corrido en la siguiente (un medley): ni la pausa
    /// al final de la canción ni el vamp entre canciones se paran aquí.
    #[serde(default, skip_serializing_if = "is_false")]
    pub flows_into_next: bool,
    /// Plan crossfade (paso 04): longitud en fotogramas de la ventana que abre
    /// esta región al solaparse con la anterior (0 = sin crossfade). Ver
    /// `Region::crossfade_in_frames` en session.h.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub crossfade_in_frames: i64,
    /// Plan crossfade-shape: curva (0 potencia igual, 1 lineal, 2 en S) y
    /// punto de cruce de la ventana. Con los valores por defecto no se
    /// serializan, así un comando sin forma no cambia ni un byte.
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub crossfade_curve: i32,
    #[serde(default = "half", skip_serializing_if = "is_half")]
    pub crossfade_crossing: f64,
}

/// Un cambio de tono audible: desde `frame`, la región suena a `semitones`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PitchChangeUpdate {
    pub frame: i64,
    pub semitones: i32,
}

/// Un tramo del mapa de warp en fotogramas del motor: la grabación de
/// `[source_start, source_end)` suena en `[view_start, view_end)`, con el
/// tempo que suena (lineal en vista) y el grabado (lineal en fuente).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WarpSegmentUpdate {
    pub view_start: f64,
    pub view_end: f64,
    pub source_start: f64,
    pub source_end: f64,
    pub target_start_bpm: f64,
    pub target_end_bpm: f64,
    pub source_start_bpm: f64,
    pub source_end_bpm: f64,
}

fn default_region_voice_guide_count_style() -> i32 {
    -1
}

fn is_zero_i64(value: &i64) -> bool {
    *value == 0
}

fn is_zero_i32(value: &i32) -> bool {
    *value == 0
}

fn half() -> f64 {
    0.5
}

fn is_half(value: &f64) -> bool {
    *value == 0.5
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_region_master_gain() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipUpdate {
    pub id: String,
    pub track_id: String,
    pub source_id: String,
    pub timeline_start_frame: i64,
    pub source_start_frame: i64,
    pub length_frames: i64,
    pub gain: f32,
    pub fade_in_frames: i64,
    pub fade_out_frames: i64,
    /// Control points of the fade curves; 0.5 / 0.5 = straight.
    #[serde(default = "default_half")]
    pub fade_in_curve_x: f32,
    #[serde(default = "default_half")]
    pub fade_in_curve_y: f32,
    #[serde(default = "default_half")]
    pub fade_out_curve_x: f32,
    #[serde(default = "default_half")]
    pub fade_out_curve_y: f32,
    #[serde(default)]
    pub semitones: i32,
    /// Audio con tono/warp ya preparado (ajuste «cambio de tono preparado»):
    /// el motor lo copia por Direct, sin voz Bungee. Ver `Clip::prerendered`
    /// en session.h.
    #[serde(default, skip_serializing_if = "is_false")]
    pub prerendered: bool,
    /// Plan crossfade (paso 04): id de la región dueña del clip dentro de la
    /// ventana de un crossfade. Ver `Clip::owner_region_id` en session.h.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_region_id: Option<String>,
}

/// A track in a `CmdUpsertSongTracks` command — full metadata plus its clips.
/// Clips are nested here (no `track_id`), unlike the flat `ClipUpdate`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackUpsert {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_unity_gain")]
    pub gain: f32,
    #[serde(default)]
    pub pan: f32,
    #[serde(default = "default_audio_route")]
    pub audio_to: String,
    /// Modo de canal: "stereo" | "mono" | "left" | "right". Vacío = estéreo.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub channel_mode: String,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
    /// Serialized token, e.g. "follows_song_or_region" | "never_transpose".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub transpose_behavior: String,
    /// Serialized token, e.g. "normal" | "click" | "guide".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// "audio" | "folder".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub parent_track_id: String,
    /// EQ de la pista (plan track-eq): el `TrackEq` del core en camelCase.
    /// Ausente = sin EQ. El upsert es la foto del modelo y manda sobre el valor
    /// en vivo (deshacer y rehacer viajan por aquí).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eq: Option<serde_json::Value>,
    #[serde(default)]
    pub clips: Vec<TrackClipUpdate>,
}

/// A clip inside a `TrackUpsert` (no `track_id`; the parent track owns it).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackClipUpdate {
    pub id: String,
    pub source_id: String,
    pub timeline_start_frame: i64,
    pub source_start_frame: i64,
    pub length_frames: i64,
    #[serde(default = "default_unity_gain")]
    pub gain: f32,
    #[serde(default)]
    pub fade_in_frames: i64,
    #[serde(default)]
    pub fade_out_frames: i64,
    /// Control points of the fade curves; 0.5 / 0.5 = straight.
    #[serde(default = "default_half")]
    pub fade_in_curve_x: f32,
    #[serde(default = "default_half")]
    pub fade_in_curve_y: f32,
    #[serde(default = "default_half")]
    pub fade_out_curve_x: f32,
    #[serde(default = "default_half")]
    pub fade_out_curve_y: f32,
    #[serde(default)]
    pub semitones: i32,
    /// Audio con tono/warp ya preparado (ajuste «cambio de tono preparado»):
    /// el motor lo copia por Direct, sin voz Bungee. Ver `Clip::prerendered`
    /// en session.h.
    #[serde(default, skip_serializing_if = "is_false")]
    pub prerendered: bool,
    /// Plan crossfade (paso 04): id de la región dueña del clip dentro de la
    /// ventana de un crossfade. Ver `Clip::owner_region_id` en session.h.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_region_id: Option<String>,
}

/// A source file referenced by an upsert. The engine registers + enqueues it
/// for background decode only if its id isn't already known.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceRef {
    pub id: String,
    #[serde(default)]
    pub file_path: String,
}

fn default_unity_gain() -> f32 {
    1.0
}

fn default_audio_route() -> String {
    "master".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkerUpdate {
    pub id: String,
    pub name: String,
    pub frame: i64,
    /// Serialized snake_case `MarkerKind` token (e.g. "chorus", "custom"). The
    /// C++ engine maps it via `marker_kind_from_string`; an empty/unknown value
    /// falls back to Custom. Defaults to "custom" so older callers stay valid.
    #[serde(default = "default_marker_kind")]
    pub kind: String,
    /// Numbered section variant (0 = unnumbered base). Plays `<kind>_<n>.wav`
    /// with fallback to the base clip.
    #[serde(default)]
    pub variant: i32,
    /// Lane the user dragged this marker into: `"section"` or `"cue"`. Absent
    /// (the default, and what older callers send) means the engine derives the
    /// category from `kind`, as it always did. When present it flips the
    /// announcement style — a section becomes a one-shot, a cue gets a count-in
    /// — without changing which clip plays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_override: Option<String>,
    /// Anuncio personalizado (kind `"custom_cue"`): el nombre de su WAV.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_cue: Option<String>,
    /// Plan crossfade: región dueña de la marca dentro de la ventana de un
    /// crossfade (la saliente o la entrante). La voz guía no dice las marcas
    /// de la saliente mientras dura la ventana. Ausente = posicional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_region_id: Option<String>,
}

/// Un anuncio personalizado para el banco de voces: su nombre y su archivo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomCueSource {
    pub name: String,
    pub path: String,
}

fn default_marker_kind() -> String {
    "custom".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempoMarkerUpdate {
    pub id: String,
    pub frame: i64,
    pub bpm: f64,
    /// Glides to the next tempo marker's bpm (`TempoMarker::ramp`).
    #[serde(default)]
    pub ramp: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeSignatureMarkerUpdate {
    pub id: String,
    pub frame: i64,
    pub beats_per_bar: i32,
    pub beat_unit: i32,
}

/// Metering point of the track meters (`lt::TrackMeterMode` in the engine).
/// Crosses the FFI as camelCase strings ("postFader", "postPan", "preFader");
/// the C++ parser falls back to post-fader for anything else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackMeterMode {
    /// After the track's own pan, volume, mute and solo (Ableton's meter). A
    /// muted track, or one silenced by another track's solo, reads 0. Parent
    /// folder faders are left out of the track meter and go into the folder's.
    #[default]
    PostFader,
    /// After the pan, before the volume (mute and solo do not move it).
    PostPan,
    /// The raw track input: what its clips deliver, before mono, pan and volume.
    PreFader,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JumpTarget {
    pub kind: JumpTargetKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum JumpTargetKind {
    Marker,
    Region,
    Song,
    NextSong,
    PreviousSong,
    Frame,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum JumpTrigger {
    Immediate,
    AtRegionEnd,
    AtSongEnd,
    AtFrame,
}

fn default_half() -> f32 {
    0.5
}

/// Patrón de loop resuelto para el motor: slots del banco de muestras,
/// ganancias lineales y un byte por paso (0 silencio, 1 suave, 2 normal,
/// 3 acento).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LoopEnginePattern {
    pub steps_per_beat: i32,
    pub beats_per_bar: i32,
    pub beat_unit: i32,
    pub bars: i32,
    pub free_bpm: f64,
    #[serde(default)]
    pub swing: f64,
    #[serde(default)]
    pub rows: Vec<LoopEngineRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LoopEngineRow {
    pub slot: i32,
    pub gain: f32,
    /// 0 = sin grupo de corte.
    #[serde(default)]
    pub choke_group: i32,
    pub variations: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LoopEngineRowState {
    pub enabled: bool,
    pub variation: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionLoopEngine {
    pub region_id: String,
    pub pattern: LoopEnginePattern,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub initial_rows: Vec<LoopEngineRowState>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OneShotEnginePad {
    pub slot: i32,
    pub gain: f32,
    /// `oneShot` | `gate`
    pub mode: String,
    /// `off` | `beat` | `bar`
    pub quantize: String,
    /// 0 = sin grupo de corte.
    #[serde(default)]
    pub choke_group: i32,
}

fn default_true() -> bool {
    true
}
