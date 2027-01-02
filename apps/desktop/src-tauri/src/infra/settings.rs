use std::{collections::HashMap, fs, io, path::{Path, PathBuf}, sync::Mutex};

use libretracks_project::SongImportTrackMode;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::audio::engine::{
    AudioBackendKind, AudioBufferSizeRequest, AudioSampleFormat, OutputChannelRequest,
};

const SETTINGS_FILE_NAME: &str = "settings.json";

/// Linear gain, like every other aux voice. `2.0` (≈ +6 dB) is what the click
/// has always actually played at: the old model saved `0.8` and multiplied it
/// by a fixed 2.5 on the way to the engine. Keeping the audible level identical
/// across that change is the point — see `migrate_legacy_metronome_volume`.
fn default_metronome_volume() -> f64 {
    2.0
}

/// Fixed boost the click used to get between the saved setting and the engine.
pub(crate) const LEGACY_METRONOME_OUTPUT_GAIN: f64 = 2.5;

fn default_metronome_accent_enabled() -> bool {
    true
}

fn default_metronome_preset() -> i32 {
    0
}

fn default_metronome_pitch() -> f32 {
    0.0
}

fn default_metronome_subdivision() -> i32 {
    1
}

fn default_metronome_subdivision_gain() -> f32 {
    0.5
}

fn default_voice_guide_volume() -> f64 {
    1.0
}

fn default_voice_guide_lead_bars() -> i32 {
    1
}

fn default_voice_guide_count_in_enabled() -> bool {
    true
}

fn default_prerendered_pitch_bridge() -> bool {
    true
}

fn default_voice_guide_language() -> String {
    "es".to_string()
}

fn default_loop_clock_mode() -> String {
    "follow".into()
}

fn default_loop_quantize() -> String {
    "bar".into()
}

fn default_loop_follow_transport() -> bool {
    true
}

fn default_rhythm_volume() -> f64 {
    1.0
}

/// Long enough not to sound abrupt, short enough to follow the song.
fn default_pad_crossfade_seconds() -> f64 {
    2.0
}

fn default_pad_volume() -> f64 {
    1.0
}

fn default_pad_route() -> String {
    "master".into()
}

fn default_enabled_output_channels() -> Vec<usize> {
    vec![0, 1]
}

fn default_audio_route() -> String {
    "master".into()
}

fn default_bus_output() -> String {
    "auto".into()
}

fn default_voice_guide_route() -> String {
    "monitor".into()
}

fn default_global_jump_mode() -> String {
    "immediate".into()
}

fn default_global_jump_bars() -> u32 {
    4
}

fn default_song_jump_trigger() -> String {
    "immediate".into()
}

fn default_song_jump_bars() -> u32 {
    4
}

/// Default length of «Fade out y parar»: the 5 s Playback (MultiTracks) uses
/// for its own end-of-song fade.
pub const DEFAULT_FADE_OUT_STOP_SECONDS: f64 = 5.0;

fn default_library_mode() -> String {
    "folders".into()
}

/// Desktop keeps it on (so nobody loses it on update). A phone or tablet opens
/// no port until the user asks: there is no password on the remote.
fn default_remote_enabled() -> bool {
    !cfg!(any(target_os = "android", target_os = "ios"))
}

fn default_fade_out_stop_seconds() -> f64 {
    DEFAULT_FADE_OUT_STOP_SECONDS
}

fn default_fade_out_pause() -> bool {
    true
}

fn default_song_transition_mode() -> String {
    "instant".into()
}

fn default_vamp_mode() -> String {
    "section".into()
}

fn default_vamp_bars() -> u32 {
    4
}

fn default_crossfade_short_mode() -> String {
    "auto".to_string()
}

impl AppSettings {
    /// ¿Debe el motor usar el crossfade reducido? `auto` lo activa en móvil
    /// (Android e iOS), donde el detector de gama baja de la app es la
    /// plataforma; `on`/`off` lo fuerzan.
    pub fn crossfade_short_enabled(&self) -> bool {
        match self.crossfade_short_mode.as_str() {
            "on" => true,
            "off" => false,
            _ => cfg!(any(target_os = "android", target_os = "ios")),
        }
    }
}

fn default_timeline_navigation_scheme() -> String {
    "ableton".into()
}

fn default_timeline_playhead_follow_mode() -> String {
    "ahead".into()
}

fn default_import_merge_matching_tracks() -> bool {
    true
}

fn default_auto_color_new_tracks() -> bool {
    true
}

fn default_reference_imported_audio() -> bool {
    true
}

fn default_keep_midi_in_background() -> bool {
    true
}

fn default_auto_save_enabled() -> bool {
    true
}

fn default_midi_strips_follow_song() -> bool {
    true
}

fn default_auto_save_interval_minutes() -> u32 {
    5
}

/// A learned MIDI control. Lives in the core (plan midi-controllers, paso
/// 01) with its decisions; old `{status, data1, isCc}` entries still parse.
pub use libretracks_core::midi_control::{MidiBinding, TakeoverMode};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub selected_output_device: Option<String>,
    #[serde(default)]
    pub selected_audio_backend: Option<AudioBackendKind>,
    #[serde(default)]
    pub selected_output_device_id: Option<String>,
    #[serde(default)]
    pub selected_output_device_name: Option<String>,
    #[serde(default)]
    pub output_sample_rate: Option<u32>,
    #[serde(default)]
    pub output_buffer_size: AudioBufferSizeRequest,
    #[serde(default)]
    pub output_channel_mapping: OutputChannelRequest,
    #[serde(default)]
    pub output_sample_format: Option<AudioSampleFormat>,
    /// Android only: open the output stream in AAudio low-latency mode
    /// (Oboe `PerformanceMode::LowLatency`) instead of the default deep-buffer
    /// mode. Off by default because low-latency streams get small internal
    /// buffers that underran ("petardeo") on low-end phones; the user opts in
    /// when they have hardware that can take it (e.g. a USB interface). Ignored
    /// on desktop, which negotiates latency through buffer size.
    #[serde(default)]
    pub low_latency_output: bool,
    /// Reducir el trabajo de audio a un solo hilo.
    ///
    /// Es el interruptor de "si cruje, prueba esto" de la pestaña Diagnóstico.
    /// Apagado, el motor reparte el render entre varios hilos según la máquina
    /// (~3,7x más margen con 4 hilos, medido). Encendido, vuelve al camino de un
    /// solo hilo, que es el comportamiento de siempre.
    ///
    /// Existe porque el usuario que reportó el problema no tiene por qué saber
    /// abrir una terminal: la alternativa era una variable de entorno.
    #[serde(default)]
    pub audio_single_thread_render: bool,
    #[serde(default)]
    pub selected_midi_device: Option<String>,
    /// Port the timeline's MIDI tracks send to. Separate from
    /// `selected_midi_device` (input): sending to a lighting desk and receiving
    /// from a foot controller are independent choices.
    #[serde(default)]
    pub selected_midi_output_device: Option<String>,
    /// Port the control surface listens on for its LEDs and motor faders
    /// (plan midi-controllers, paso 06). Separate from the timeline's output:
    /// the lighting desk and the fader controller are different devices.
    #[serde(default)]
    pub midi_controller_output: Option<String>,
    /// The controller's strips drive only the active song's tracks, and go
    /// back to the first bank when the song changes. The UI applies it; Rust
    /// keeps it so a save from Rust does not drop it.
    #[serde(default = "default_midi_strips_follow_song")]
    pub midi_strips_follow_song: bool,
    /// `jump_marker_N` counts the sections of the song under the playhead, as
    /// the number keys do, instead of the whole session's. Off by default:
    /// pedals learned before this existed count the session.
    #[serde(default)]
    pub midi_marker_jumps_follow_song: bool,
    /// What a motorless fader does when it is not where its target is
    /// (Ableton's "Takeover Mode"). Absent in old settings: value scaling.
    #[serde(default)]
    pub midi_takeover_mode: TakeoverMode,
    #[serde(default)]
    pub suppress_missing_midi_device_warning: bool,
    /// iOS: RTP-MIDI network session (plan mobile-midi, paso 07). Off by
    /// default: turning it on is what makes iOS ask for local-network access.
    #[serde(default)]
    pub midi_network_session: bool,
    /// Publish "LibreTracks In" / "LibreTracks Out" for other apps on the same
    /// device (iOS paso 07, Android paso 10). Off by default.
    #[serde(default)]
    pub midi_virtual_port: bool,
    /// Android: addresses of the Bluetooth LE MIDI devices the user connected
    /// (plan mobile-midi, paso 06). Android only publishes a BLE MIDI device
    /// while an app holds it open, so they are reopened at startup and when
    /// the app comes back to the foreground. iOS remembers pairings itself.
    #[serde(default)]
    pub bluetooth_midi_devices: Vec<String>,
    /// Android: with the app in the background and the transport stopped, keep
    /// the MIDI input open so a pedal can still start the show with the screen
    /// off (plan mobile-midi, paso 08). On by default; off closes the input
    /// until the app returns.
    #[serde(default = "default_keep_midi_in_background")]
    pub keep_midi_in_background: bool,
    #[serde(default = "default_enabled_output_channels")]
    pub enabled_output_channels: Vec<usize>,
    /// Physical stereo pair of the Master bus: `auto` (first enabled pair) or
    /// `ext:a-b`, 0-based like the track routes.
    #[serde(default = "default_bus_output")]
    pub master_output: String,
    /// Same for the Monitor bus; `auto` is the next enabled pair.
    #[serde(default = "default_bus_output")]
    pub monitor_output: String,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub metronome_enabled: bool,
    #[serde(default = "default_metronome_volume")]
    pub metronome_volume: f64,
    #[serde(default = "default_audio_route")]
    pub metronome_output: String,
    #[serde(default = "default_metronome_accent_enabled")]
    pub metronome_accent_enabled: bool,
    /// Accent every main beat of a compound meter (1 and 4 of a 6/8).
    #[serde(default)]
    pub metronome_compound_accents: bool,
    #[serde(default = "default_metronome_preset")]
    pub metronome_accent_preset: i32,
    #[serde(default = "default_metronome_preset")]
    pub metronome_beat_preset: i32,
    #[serde(default = "default_metronome_pitch")]
    pub metronome_accent_pitch: f32,
    #[serde(default = "default_metronome_pitch")]
    pub metronome_beat_pitch: f32,
    #[serde(default = "default_metronome_subdivision")]
    pub metronome_subdivision: i32,
    #[serde(default = "default_metronome_preset")]
    pub metronome_subdivision_preset: i32,
    #[serde(default = "default_metronome_pitch")]
    pub metronome_subdivision_pitch: f32,
    #[serde(default = "default_metronome_subdivision_gain")]
    pub metronome_subdivision_gain: f32,
    #[serde(default)]
    pub voice_guide_enabled: bool,
    #[serde(default = "default_voice_guide_route")]
    pub voice_guide_output: String,
    #[serde(default = "default_voice_guide_volume")]
    pub voice_guide_volume: f64,
    #[serde(default = "default_voice_guide_lead_bars")]
    pub voice_guide_lead_bars: i32,
    #[serde(default = "default_voice_guide_count_in_enabled")]
    pub voice_guide_count_in_enabled: bool,
    /// How the count-in is laid out ("1 2 3 4", "1 · 2 · | 1 2 3 4", half
    /// time). Each song may override it (`SongRegion.voice_guide_count_style`).
    #[serde(default)]
    pub voice_guide_count_style: libretracks_core::VoiceGuideCountStyle,
    /// «Solo en saltos» (estilo AbleSet): al tocar en orden suena la guía
    /// grabada de la secuencia y la voz calla; al saltar, la voz anuncia el
    /// destino y la guía de la secuencia se silencia hasta el salto.
    #[serde(default)]
    pub voice_guide_jumps_only: bool,
    #[serde(default = "default_voice_guide_language")]
    pub voice_guide_language: String,
    /// The guide language the app picked by itself, to match the interface.
    /// While it equals `voice_guide_language` nobody has chosen another one and
    /// the frontend keeps the two in step. `None` in files from before this
    /// field: the frontend fills it in only if both languages already match.
    #[serde(default)]
    pub voice_guide_language_auto: Option<String>,
    /// Loops de batería (plan drum-loops): `follow` sigue el click de la
    /// canción, `free` usa su propia BPM.
    #[serde(default = "default_loop_clock_mode")]
    pub loop_clock_mode: String,
    /// BPM del modo libre fijada por tap; 0 = la del patrón.
    #[serde(default)]
    pub loop_free_bpm: f64,
    /// `bar` | `beat` | `immediate`.
    #[serde(default = "default_loop_quantize")]
    pub loop_quantize: String,
    /// El loop arranca con el play de la canción y para con su stop.
    #[serde(default = "default_loop_follow_transport")]
    pub loop_follow_transport: bool,
    #[serde(default = "default_pad_route")]
    pub loop_output: String,
    #[serde(default = "default_rhythm_volume")]
    pub loop_volume: f64,
    #[serde(default = "default_pad_route")]
    pub one_shot_output: String,
    #[serde(default = "default_rhythm_volume")]
    pub one_shot_volume: f64,
    /// Patrón de la biblioteca elegido en el panel (vacío = ninguno).
    #[serde(default)]
    pub active_loop_pattern_id: String,
    /// Banco de one shots visible (0..3 = A-D).
    #[serde(default)]
    pub active_one_shot_bank: u8,
    #[serde(default)]
    pub pad_enabled: bool,
    /// Installed pad folder name currently selected (empty = none).
    #[serde(default)]
    pub pad_id: String,
    /// Selected key, 0..11 (C..B).
    #[serde(default)]
    pub pad_key: i32,
    #[serde(default = "default_pad_volume")]
    pub pad_volume: f64,
    #[serde(default = "default_pad_route")]
    pub pad_output: String,
    /// Soft-entrance duration in seconds when the pad is enabled. 0 keeps the
    /// near-instant default entrance.
    #[serde(default)]
    pub pad_fade_in_seconds: f64,
    /// Soft-exit duration in seconds when the pad is disabled.
    #[serde(default)]
    pub pad_fade_out_seconds: f64,
    /// Seconds the old and the new pad overlap when the key or the pack
    /// changes. 0 swaps them almost instantly. Never goes through silence.
    #[serde(default = "default_pad_crossfade_seconds")]
    pub pad_crossfade_seconds: f64,
    /// Duración (s) que el asistente de medley propone para el fundido entre
    /// canciones (0 = ninguno). No se lee en ejecución: cada unión guarda la
    /// suya en los fundidos de sus canciones.
    #[serde(default)]
    pub default_crossfade_seconds: f64,
    /// Crossfade reducido para gama baja (plan crossfade, D14): `auto` (por
    /// defecto: activo en móvil), `on` o `off`. La saliente baja en medio
    /// segundo y deja de renderizarse; la posición de las canciones no cambia.
    #[serde(default = "default_crossfade_short_mode")]
    pub crossfade_short_mode: String,
    /// When true, the pad's key is driven by the song's tonic (the region under
    /// the playhead), following transpose changes, instead of the manual key
    /// grid. The frontend owns the mapping and pushes `pad_key`; this flag only
    /// persists the user's choice.
    #[serde(default)]
    pub pad_follow_song_key: bool,
    /// When true the pad follows the transport: it fades out (using
    /// `pad_fade_out_seconds`) when playback stops/pauses and comes back on
    /// play, WITHOUT clearing `pad_enabled` — the switch stays on. Default
    /// false: pads are otherwise decoupled from the transport and keep sounding
    /// between songs, which is the point of an ambient pad.
    #[serde(default)]
    pub pad_stop_with_transport: bool,
    #[serde(default = "default_global_jump_mode")]
    pub global_jump_mode: String,
    #[serde(default = "default_global_jump_bars")]
    pub global_jump_bars: u32,
    #[serde(default = "default_song_jump_trigger")]
    pub song_jump_trigger: String,
    #[serde(default = "default_song_jump_bars")]
    pub song_jump_bars: u32,
    #[serde(default = "default_song_transition_mode")]
    pub song_transition_mode: String,
    /// Which library the sidebar shows: "folders" (browse folders of the
    /// user's disk, the default) or "classic" (the session's imported assets
    /// with virtual folders, as before).
    #[serde(default = "default_library_mode")]
    pub library_mode: String,
    /// Disk folders added to the folder library ("places"). Global, not per
    /// session: the same sample folders serve every session.
    #[serde(default)]
    pub library_places: Vec<String>,
    /// AI assistant (MCP server, plan mcp-server). Off until the user turns
    /// it on. The access token is NOT here: settings are published to the
    /// remote, so it lives in its own file (`mcp/mod.rs`).
    #[serde(default)]
    pub mcp_enabled: bool,
    /// Remote web server (port 3030). On by default so nobody loses it on
    /// update; turning it off stops the listener and the session polling.
    #[serde(default = "default_remote_enabled")]
    pub remote_enabled: bool,
    /// Whether the Remote starts by itself when the app opens. `remote_enabled`
    /// (running now) is set from this at launch; the switch in the panel only
    /// changes the current run.
    #[serde(default = "default_remote_enabled")]
    pub remote_start_on_launch: bool,
    /// "viewer", "controller" or "editor": the same roles as a network guest.
    #[serde(default = "default_mcp_role")]
    pub mcp_role: String,
    /// Let editing tools run while the transport is playing (off by default).
    #[serde(default)]
    pub mcp_allow_edit_while_playing: bool,
    /// Tool sets the assistant does not see. Transport is off by default:
    /// it can start the music of a live set.
    #[serde(default = "default_mcp_disabled_sets")]
    pub mcp_disabled_sets: Vec<String>,
    /// Folders, besides the library places and the session, that the
    /// assistant may read from or write to.
    #[serde(default)]
    pub mcp_extra_roots: Vec<String>,
    /// Duration of the «Fade out y parar» live action, in seconds.
    #[serde(default = "default_fade_out_stop_seconds")]
    pub fade_out_stop_seconds: f64,
    #[serde(default = "default_fade_out_pause")]
    pub fade_out_pause: bool,
    #[serde(default = "default_vamp_mode")]
    pub vamp_mode: String,
    #[serde(default = "default_vamp_bars")]
    pub vamp_bars: u32,
    /// When true the transport pauses by itself at the end of each song
    /// (region) instead of rolling straight into the next one, so a set never
    /// jumps to the next song unannounced. Off by default: back-to-back
    /// playback is what every install did before this existed. A song jump the
    /// user queued for that boundary still happens.
    #[serde(default)]
    pub pause_at_song_end: bool,
    /// "Vamp between songs": at the end of each song the transport waits as
    /// with `pause_at_song_end`, but the click keeps going at that song's tempo
    /// and the pad keeps sounding until the user plays the next song. Off by
    /// default.
    #[serde(default)]
    pub vamp_between_songs: bool,
    /// Where the track and folder meters measure (`postFader`, the default and
    /// Ableton's choice; `postPan`; `preFader`). Global, not per session: it is
    /// how this user reads meters, not a property of a song. The master meter
    /// is not affected.
    #[serde(default)]
    pub track_meter_mode: lt_audio_engine_v2::TrackMeterMode,
    #[serde(default = "default_timeline_navigation_scheme")]
    pub timeline_navigation_scheme: String,
    #[serde(default = "default_timeline_playhead_follow_mode")]
    pub timeline_playhead_follow_mode: String,
    /// When true (default), importing a `.ltpkg` whose track name and kind
    /// already exist in the session appends its clips onto that existing track,
    /// keeping one lane per instrument across every song. When false each
    /// imported song brings its own tracks, even if two songs both call a track
    /// "Bateria" — what users who order their set song by song expect.
    ///
    /// Superseded by `song_track_layout`, which adds "a folder per song". Kept,
    /// and kept in step with it by [`AppSettings::sync_legacy_track_layout`], so a
    /// settings file still reads right in a version from before the layout.
    #[serde(default = "default_import_merge_matching_tracks")]
    pub import_merge_matching_tracks: bool,
    /// Where each song's tracks go when a song is imported or laid out from a
    /// template: `"shared"` (one lane per instrument for every song),
    /// `"songFolder"` (a folder per song) or `"separate"` (per-song tracks at
    /// the root). `None` — every settings file written before the field — is
    /// read from `import_merge_matching_tracks`; see
    /// [`AppSettings::track_layout`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_track_layout: Option<String>,
    /// The template a new song is laid out from, and that organises the stems
    /// dropped into it: `"builtin:band"` or the path of a `.lttemplate`. `None`
    /// (the default) = no template, and new songs and drops behave as they
    /// always did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_song_template: Option<String>,
    /// When true (default), a track created without an explicit colour gets one
    /// from the timeline palette, cycling through it so two tracks made in a
    /// row never share a colour. Off, new tracks keep the historical single
    /// grey — for the user who colours by hand and does not want to be painted
    /// over. Either way the colour is written into the track like any manual
    /// one: turning the switch off later repaints nothing.
    #[serde(default = "default_auto_color_new_tracks")]
    pub auto_color_new_tracks: bool,
    /// «Cambio de tono preparado» (equipos de gama baja): al cambiar de tono
    /// o de tempo con warp, el audio se prepara en segundo plano y se
    /// reproduce sin Bungee en el hilo de audio; mientras tanto sigue sonando
    /// el tono anterior. Apagado = tono al instante con Bungee, como siempre.
    /// Ver `audio::pitch_prerender`.
    #[serde(default)]
    pub prerendered_pitch: bool,
    /// Mientras el audio preparado no está listo, el clip suena con Bungee en
    /// directo (tono y saltos al instante, con más CPU unos segundos). Apagado
    /// = sigue con el tono anterior hasta que esté.
    #[serde(default = "default_prerendered_pitch_bridge")]
    pub prerendered_pitch_bridge: bool,
    /// When true (default) the frontend saves the loaded session on its own
    /// every `auto_save_interval_minutes`, so a crash or power cut costs at most
    /// one interval of work. The timer lives in the UI (it needs the project
    /// revision to know whether anything actually changed); these two fields
    /// only persist the user's choice.
    #[serde(default = "default_auto_save_enabled")]
    pub auto_save_enabled: bool,
    #[serde(default = "default_auto_save_interval_minutes")]
    pub auto_save_interval_minutes: u32,
    #[serde(default)]
    pub midi_mappings: HashMap<String, MidiBinding>,
    /// Custom location for the decoded-PCM cache (`.rf64` files written when a
    /// non-WAV source is decoded). `None` = OS default cache dir. Maps to the
    /// engine's `LIBRETRACKS_CACHE_DIR` env override.
    #[serde(default)]
    pub decoding_cache_dir: Option<String>,
    /// Maximum decoding-cache size in GiB. `None` = automatic policy (the engine
    /// uses 10% of free disk, min 4 GiB). Maps to `LIBRETRACKS_SOURCE_DISK_CACHE_MB`.
    #[serde(default)]
    pub decoding_cache_max_gb: Option<u32>,
    /// Android only: absolute path of the app-specific external directory the
    /// user picked for new sessions, as `getExternalFilesDirs` reports it.
    /// `None` = the primary volume, which is what every install had before this
    /// existed.
    ///
    /// Only NEW sessions land there: moving one between volumes is copying
    /// gigabytes, and doing that implicitly on a phone is not something the
    /// user asked for. The ones already on the other volume keep opening —
    /// `state::legacy_project_roots` lists every volume, not just the current
    /// one.
    #[serde(default)]
    pub session_storage_volume: Option<String>,
    /// Android only: reference the user's original audio instead of copying it
    /// into the session.
    ///
    /// Desktop and iOS have always referenced. Android copied — not by design,
    /// but because its picker returns a `content://` and the staged temp files
    /// were ephemeral. On by default: the missing-files manager that makes
    /// referencing safe is in place, and a copy per import is what filled the
    /// tester's phone.
    ///
    /// Turning it off goes back to copying, which is the right answer for
    /// someone who plans to delete the originals afterwards. Existing sessions
    /// are untouched either way: this only affects what a NEW import does.
    #[serde(default = "default_reference_imported_audio")]
    pub reference_imported_audio: bool,
    /// Video output (display, fit, idle screen, latency). Machine settings,
    /// not the song's: see libretracks_video::settings. Old files open with
    /// the output off.
    #[serde(default)]
    pub video_output: libretracks_video::settings::VideoOutputSettings,
    /// What placing a video with sound does with its audio (paso 11): ask,
    /// or the choice remembered from that question.
    #[serde(default)]
    pub video_audio_on_import: VideoAudioOnImport,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum VideoAudioOnImport {
    #[default]
    Ask,
    Extract,
    Skip,
}

fn default_mcp_disabled_sets() -> Vec<String> {
    vec!["transport".to_string()]
}

fn default_mcp_role() -> String {
    "editor".to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            selected_output_device: None,
            selected_audio_backend: None,
            selected_output_device_id: None,
            selected_output_device_name: None,
            output_sample_rate: None,
            output_buffer_size: AudioBufferSizeRequest::Default,
            output_channel_mapping: OutputChannelRequest::default(),
            output_sample_format: None,
            low_latency_output: false,
            audio_single_thread_render: false,
            selected_midi_device: None,
            selected_midi_output_device: None,
            midi_controller_output: None,
            midi_strips_follow_song: default_midi_strips_follow_song(),
            midi_marker_jumps_follow_song: false,
            midi_takeover_mode: TakeoverMode::default(),
            suppress_missing_midi_device_warning: false,
            midi_network_session: false,
            midi_virtual_port: false,
            bluetooth_midi_devices: Vec::new(),
            keep_midi_in_background: default_keep_midi_in_background(),
            enabled_output_channels: default_enabled_output_channels(),
            master_output: default_bus_output(),
            monitor_output: default_bus_output(),
            locale: None,
            metronome_enabled: false,
            metronome_volume: default_metronome_volume(),
            metronome_output: default_audio_route(),
            metronome_accent_enabled: default_metronome_accent_enabled(),
            metronome_compound_accents: false,
            metronome_accent_preset: default_metronome_preset(),
            metronome_beat_preset: default_metronome_preset(),
            metronome_accent_pitch: default_metronome_pitch(),
            metronome_beat_pitch: default_metronome_pitch(),
            metronome_subdivision: default_metronome_subdivision(),
            metronome_subdivision_preset: default_metronome_preset(),
            metronome_subdivision_pitch: default_metronome_pitch(),
            metronome_subdivision_gain: default_metronome_subdivision_gain(),
            voice_guide_enabled: false,
            voice_guide_output: default_voice_guide_route(),
            voice_guide_volume: default_voice_guide_volume(),
            voice_guide_lead_bars: default_voice_guide_lead_bars(),
            voice_guide_count_in_enabled: default_voice_guide_count_in_enabled(),
            voice_guide_count_style: libretracks_core::VoiceGuideCountStyle::default(),
            voice_guide_jumps_only: false,
            voice_guide_language: default_voice_guide_language(),
            voice_guide_language_auto: Some(default_voice_guide_language()),
            loop_clock_mode: default_loop_clock_mode(),
            loop_free_bpm: 0.0,
            loop_quantize: default_loop_quantize(),
            loop_follow_transport: default_loop_follow_transport(),
            loop_output: default_pad_route(),
            loop_volume: default_rhythm_volume(),
            one_shot_output: default_pad_route(),
            one_shot_volume: default_rhythm_volume(),
            active_loop_pattern_id: String::new(),
            active_one_shot_bank: 0,
            pad_enabled: false,
            pad_id: String::new(),
            pad_key: 0,
            pad_volume: default_pad_volume(),
            pad_output: default_pad_route(),
            pad_fade_in_seconds: 0.0,
            pad_fade_out_seconds: 0.0,
            pad_crossfade_seconds: default_pad_crossfade_seconds(),
            default_crossfade_seconds: 0.0,
            crossfade_short_mode: default_crossfade_short_mode(),
            pad_follow_song_key: false,
            pad_stop_with_transport: false,
            global_jump_mode: default_global_jump_mode(),
            global_jump_bars: default_global_jump_bars(),
            song_jump_trigger: default_song_jump_trigger(),
            song_jump_bars: default_song_jump_bars(),
            song_transition_mode: default_song_transition_mode(),
            fade_out_stop_seconds: default_fade_out_stop_seconds(),
            fade_out_pause: default_fade_out_pause(),
            library_mode: default_library_mode(),
            library_places: Vec::new(),
            mcp_enabled: false,
            remote_enabled: default_remote_enabled(),
            remote_start_on_launch: default_remote_enabled(),
            mcp_role: default_mcp_role(),
            mcp_allow_edit_while_playing: false,
            mcp_disabled_sets: default_mcp_disabled_sets(),
            mcp_extra_roots: Vec::new(),
            vamp_mode: default_vamp_mode(),
            vamp_bars: default_vamp_bars(),
            pause_at_song_end: false,
            vamp_between_songs: false,
            track_meter_mode: lt_audio_engine_v2::TrackMeterMode::PostFader,
            timeline_navigation_scheme: default_timeline_navigation_scheme(),
            timeline_playhead_follow_mode: default_timeline_playhead_follow_mode(),
            // A fresh install starts with each song's tracks on their own. The
            // serde default stays `true` so a settings file from before the
            // layout keeps merging: only users with no file at all get this.
            import_merge_matching_tracks: false,
            song_track_layout: Some("separate".to_string()),
            default_song_template: None,
            auto_color_new_tracks: default_auto_color_new_tracks(),
            prerendered_pitch: false,
            prerendered_pitch_bridge: true,
            auto_save_enabled: default_auto_save_enabled(),
            auto_save_interval_minutes: default_auto_save_interval_minutes(),
            midi_mappings: HashMap::new(),
            decoding_cache_dir: None,
            decoding_cache_max_gb: None,
            session_storage_volume: None,
            reference_imported_audio: default_reference_imported_audio(),
            video_output: Default::default(),
            video_audio_on_import: VideoAudioOnImport::Ask,
        }
    }
}

/// Apply the decoding-cache preferences to the process environment so the audio
/// engine (which reads these env vars lazily on every cache operation) picks
/// them up. Call at startup before the engine is first used, and again whenever
/// the settings change — the native side re-reads `std::getenv` each call, so a
/// live update takes effect without restarting.
///
/// Note: changing the folder does NOT migrate existing `.rf64` files — the old
/// directory keeps its contents until purged (matches Ableton Live's behaviour).
/// The language the frontend is DISPLAYING, as it last reported it.
///
/// `AppSettings::locale` is only set when the user picks a language; while it
/// is unset the frontend follows the system (`navigator.language`, which on
/// Android honours the per-app language). The backend has no reliable way to
/// read that itself, so names it makes up ("Canción 1", "Nueva Sesion") came
/// out in English on a Spanish phone that had never touched the setting. Not
/// persisted: it is a fact about the running UI, not a preference.
static DISPLAYED_UI_LANGUAGE: Mutex<Option<String>> = Mutex::new(None);

impl AppSettings {
    /// The track layout in force. A value this version does not know (written
    /// by a newer one) falls back to the old switch rather than to a guess.
    pub fn track_layout(&self) -> SongImportTrackMode {
        match self.song_track_layout.as_deref() {
            Some("shared") => SongImportTrackMode::MergeIntoExisting,
            Some("separate") => SongImportTrackMode::KeepSeparate,
            Some("songFolder") => SongImportTrackMode::SongFolder,
            _ if self.import_merge_matching_tracks => SongImportTrackMode::MergeIntoExisting,
            _ => SongImportTrackMode::KeepSeparate,
        }
    }

    /// Bring the old merge switch in line with the layout the user chose, so
    /// an older version reading this file keeps merging only under "shared".
    /// Called on every save: the UI writes the layout, never the switch.
    pub fn sync_legacy_track_layout(&mut self) {
        if self.song_track_layout.is_some() {
            self.import_merge_matching_tracks =
                self.track_layout() == SongImportTrackMode::MergeIntoExisting;
        }
    }
}

pub fn set_displayed_ui_language(language: &str) {
    let language = language.trim().to_ascii_lowercase();
    if let Ok(mut current) = DISPLAYED_UI_LANGUAGE.lock() {
        *current = (!language.is_empty()).then_some(language);
    }
}

pub fn displayed_ui_language() -> Option<String> {
    DISPLAYED_UI_LANGUAGE.lock().ok().and_then(|current| current.clone())
}

pub fn default_decoding_cache_dir(app: &AppHandle) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local_app_data)
                .join("LibreTracks")
                .join("cache");
        }
    }

    // Android: next to the sessions, in the app-specific EXTERNAL dir — the
    // same place `state::project_root` picks, and for the same reason. The
    // generic branch below lands on INTERNAL storage, which is the volume that
    // fills up first on a modest phone, and the cache of a multi-GB session is
    // the heaviest thing we write. Sessions on one volume and their decoded
    // audio on another was never deliberate. Falls through when the external
    // volume is unavailable, exactly like the session root does.
    //
    // **The cache follows the chosen volume.** It is the heaviest thing the app
    // writes, so sending the sessions to the card and leaving the cache filling
    // up the internal storage would miss the point of choosing.
    #[cfg(target_os = "android")]
    {
        let selected = app
            .try_state::<AppSettingsStore>()
            .and_then(|store| store.current().ok())
            .and_then(|settings| settings.session_storage_volume);
        if let Some(external) =
            crate::platform::android_storage::selected_external_files_dir(selected.as_deref())
        {
            return external.join("cache");
        }
    }

    app.path()
        .app_local_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("LibreTracks"))
        .join("cache")
}

/// Cache roots this build no longer writes to, but earlier ones did.
///
/// Android moved the cache from internal storage to the app's external dir
/// (see above). Whatever the old builds left behind is then invisible to the
/// app: the size readout ignores it and "Clear cache" cannot reach it, so it
/// sits there forever on the volume that runs out of space first. Reporting
/// and purging still cover these, so the move does not strand gigabytes.
///
/// Empty on every other platform, and empty on Android when the fallback means
/// the legacy root IS the effective one.
pub fn legacy_decoding_cache_dirs(app: &AppHandle, effective: &Path) -> Vec<PathBuf> {
    #[cfg(target_os = "android")]
    {
        let internal = app
            .path()
            .app_local_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("LibreTracks"))
            .join("cache");
        if crate::state::same_dir(&internal, effective) {
            return Vec::new();
        }
        return vec![internal];
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, effective);
        Vec::new()
    }
}

pub fn effective_decoding_cache_dir(app: &AppHandle, settings: &AppSettings) -> PathBuf {
    settings
        .decoding_cache_dir
        .as_deref()
        .filter(|dir| !dir.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_decoding_cache_dir(app))
}

pub fn apply_decoding_cache_env(app: &AppHandle, settings: &AppSettings) {
    std::env::set_var(
        "LIBRETRACKS_CACHE_DIR",
        effective_decoding_cache_dir(app, settings),
    );
    match settings.decoding_cache_max_gb {
        // The engine override is expressed in MiB.
        Some(gb) => std::env::set_var(
            "LIBRETRACKS_SOURCE_DISK_CACHE_MB",
            (u64::from(gb) * 1024).to_string(),
        ),
        None => std::env::remove_var("LIBRETRACKS_SOURCE_DISK_CACHE_MB"),
    }
}

impl AppSettings {
    /// Convert a click volume saved under the old model into a linear gain.
    ///
    /// Until the click fader became a dB scale, the saved value was a 0..1
    /// slider position that the engine path multiplied by a fixed 2.5. The
    /// setting now IS the gain, so a stored `0.8` has to become `2.0` or every
    /// existing user's click would suddenly drop by ~8 dB on upgrade.
    ///
    /// `<= 1.0` is the tell: the old path clamped to 1.0 before scaling, so no
    /// legacy file can hold more than that, while any value the dB fader writes
    /// above unity is already a real gain. The one ambiguous case is exactly
    /// `1.0` (legacy maximum, or 0 dB written by the new fader) — it is treated
    /// as legacy, preserving the audible level for the many upgrading users at
    /// the cost of nudging a deliberate 0 dB up to +8 dB for the few who set it
    /// during 1.10, who can simply pull the fader back down.
    pub(crate) fn migrate_legacy_metronome_volume(&mut self) {
        if self.metronome_volume <= 1.0 {
            self.metronome_volume =
                (self.metronome_volume * LEGACY_METRONOME_OUTPUT_GAIN).clamp(0.0, 10.0);
        }
    }

    /// Bindings written by the old learn, folded into the canonical form
    /// ([`MidiBinding::migrated`]): a button stored from its note off fires
    /// on press again, `isCc` follows the status.
    pub(crate) fn migrate_midi_mappings(&mut self) {
        for binding in self.midi_mappings.values_mut() {
            *binding = binding.clone().migrated();
        }
    }
}

/// The commands that apply one panel live get the UI's whole copy of the
/// settings, taken when the user touched the control. By the time a slow one
/// ends (loading a pad key takes seconds on a phone) another setting may have
/// changed, so each keeps only the fields that are its own.
impl AppSettings {
    /// The click.
    pub fn copy_metronome_from(&mut self, from: &AppSettings) {
        self.metronome_enabled = from.metronome_enabled;
        self.metronome_volume = from.metronome_volume;
        self.metronome_output = from.metronome_output.clone();
        self.metronome_accent_enabled = from.metronome_accent_enabled;
        self.metronome_compound_accents = from.metronome_compound_accents;
        self.metronome_accent_preset = from.metronome_accent_preset;
        self.metronome_beat_preset = from.metronome_beat_preset;
        self.metronome_accent_pitch = from.metronome_accent_pitch;
        self.metronome_beat_pitch = from.metronome_beat_pitch;
        self.metronome_subdivision = from.metronome_subdivision;
        self.metronome_subdivision_preset = from.metronome_subdivision_preset;
        self.metronome_subdivision_pitch = from.metronome_subdivision_pitch;
        self.metronome_subdivision_gain = from.metronome_subdivision_gain;
    }

    /// The voice guide.
    pub fn copy_voice_guide_from(&mut self, from: &AppSettings) {
        self.voice_guide_enabled = from.voice_guide_enabled;
        self.voice_guide_output = from.voice_guide_output.clone();
        self.voice_guide_volume = from.voice_guide_volume;
        self.voice_guide_lead_bars = from.voice_guide_lead_bars;
        self.voice_guide_count_in_enabled = from.voice_guide_count_in_enabled;
        self.voice_guide_count_style = from.voice_guide_count_style;
        self.voice_guide_jumps_only = from.voice_guide_jumps_only;
        self.voice_guide_language = from.voice_guide_language.clone();
        self.voice_guide_language_auto = from.voice_guide_language_auto.clone();
    }

    /// The ambient pad.
    pub fn copy_pad_from(&mut self, from: &AppSettings) {
        self.pad_enabled = from.pad_enabled;
        self.pad_id = from.pad_id.clone();
        self.pad_key = from.pad_key;
        self.pad_volume = from.pad_volume;
        self.pad_output = from.pad_output.clone();
        self.pad_fade_in_seconds = from.pad_fade_in_seconds;
        self.pad_fade_out_seconds = from.pad_fade_out_seconds;
        self.pad_crossfade_seconds = from.pad_crossfade_seconds;
        self.pad_follow_song_key = from.pad_follow_song_key;
        self.pad_stop_with_transport = from.pad_stop_with_transport;
    }
}

pub struct AppSettingsStore {
    settings: Mutex<AppSettings>,
    /// Bumped on every `set`, so a cache built from the settings (the MIDI
    /// binding index) knows when to rebuild without cloning them per message.
    revision: std::sync::atomic::AtomicU64,
}

impl AppSettingsStore {
    pub fn new(settings: AppSettings) -> Self {
        Self {
            settings: Mutex::new(settings),
            revision: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Read without cloning the whole settings, plus the revision read.
    pub fn read<R>(&self, f: impl FnOnce(&AppSettings) -> R) -> Result<(R, u64), io::Error> {
        let settings = self
            .settings
            .lock()
            .map_err(|_| io::Error::other("settings state lock poisoned"))?;
        Ok((f(&settings), self.revision()))
    }

    /// Change in place under the lock (read-modify-write without a race
    /// against another writer). Returns whether anything changed.
    pub fn update(&self, f: impl FnOnce(&mut AppSettings)) -> Result<bool, io::Error> {
        let mut settings = self
            .settings
            .lock()
            .map_err(|_| io::Error::other("settings state lock poisoned"))?;
        let before = settings.clone();
        f(&mut settings);
        let changed = *settings != before;
        if changed {
            self.revision
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        Ok(changed)
    }

    pub fn current(&self) -> Result<AppSettings, io::Error> {
        self.settings
            .lock()
            .map(|settings| settings.clone())
            .map_err(|_| io::Error::other("settings state lock poisoned"))
    }

    pub fn set(&self, settings: AppSettings) -> Result<(), io::Error> {
        let mut current = self
            .settings
            .lock()
            .map_err(|_| io::Error::other("settings state lock poisoned"))?;
        *current = settings;
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(())
    }
}

pub fn load_app_settings(app: &AppHandle) -> Result<AppSettings, io::Error> {
    let settings_path = settings_file_path(app)?;
    if !settings_path.exists() {
        return Ok(AppSettings::default());
    }

    let contents = fs::read_to_string(settings_path)?;
    let mut settings: AppSettings =
        serde_json::from_str(&contents).map_err(|error| io::Error::other(error.to_string()))?;
    settings.migrate_legacy_metronome_volume();
    settings.migrate_midi_mappings();
    Ok(settings)
}

/// Build the settings used by a fresh process. The PAD's on/off switch is a
/// live-performance latch, not a durable preference: always start silent while
/// retaining the selected pad, key, routing, gain and fade configuration.
pub fn runtime_settings_for_startup(mut settings: AppSettings) -> AppSettings {
    settings.pad_enabled = false;
    settings
}

pub fn save_app_settings(app: &AppHandle, settings: &AppSettings) -> Result<PathBuf, io::Error> {
    let settings_path = settings_file_path(app)?;
    if let Some(parent_dir) = settings_path.parent() {
        fs::create_dir_all(parent_dir)?;
    }

    // Only the file needs the old switch in step: this process reads the
    // layout through `track_layout`, which prefers the new field.
    let mut settings = settings.clone();
    settings.sync_legacy_track_layout();
    let contents = serde_json::to_string_pretty(&settings)
        .map_err(|error| io::Error::other(error.to_string()))?;
    fs::write(&settings_path, contents)?;
    Ok(settings_path)
}

fn settings_file_path(app: &AppHandle) -> Result<PathBuf, io::Error> {
    let app_data_dir = app
        .path()
        .app_data_dir()
        .map_err(|error| io::Error::other(error.to_string()))?;
    Ok(app_data_dir.join(SETTINGS_FILE_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfade_short_mode_defaults_to_auto_and_on_off_force_it() {
        let legacy: AppSettings = serde_json::from_str("{}").expect("legacy settings");
        assert_eq!(legacy.crossfade_short_mode, "auto");
        // Auto = plataforma: en el escritorio de las pruebas, desactivado.
        assert_eq!(
            legacy.crossfade_short_enabled(),
            cfg!(any(target_os = "android", target_os = "ios"))
        );
        let on = AppSettings { crossfade_short_mode: "on".into(), ..AppSettings::default() };
        let off = AppSettings { crossfade_short_mode: "off".into(), ..AppSettings::default() };
        assert!(on.crossfade_short_enabled());
        assert!(!off.crossfade_short_enabled());
    }

    #[test]
    fn midi_marker_jumps_count_the_session_in_legacy_settings_and_round_trip() {
        let legacy: AppSettings = serde_json::from_str("{}").expect("legacy settings");
        assert!(!legacy.midi_marker_jumps_follow_song);
        let on: AppSettings =
            serde_json::from_str(r#"{"midiMarkerJumpsFollowSong":true}"#).expect("settings");
        let restored: AppSettings =
            serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(restored.midi_marker_jumps_follow_song);
    }

    #[test]
    fn fade_out_pause_defaults_for_legacy_settings_and_round_trips() {
        let legacy: AppSettings = serde_json::from_str("{}").expect("legacy settings");
        assert!(legacy.fade_out_pause);
        assert!(AppSettings::default().fade_out_pause);
        let settings: AppSettings = serde_json::from_str(r#"{"fadeOutPause":false}"#).expect("settings");
        assert!(!settings.fade_out_pause);
        let restored: AppSettings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert!(!restored.fade_out_pause);
    }

    #[test]
    fn displayed_ui_language_is_reported_and_cleared() {
        set_displayed_ui_language(" ES ");
        assert_eq!(displayed_ui_language().as_deref(), Some("es"));
        set_displayed_ui_language("");
        assert_eq!(displayed_ui_language(), None);
    }

    /// The meter point defaults to post-fader (Ableton), also for a settings
    /// file written before the setting existed, and persists as camelCase.
    #[test]
    fn track_meter_mode_defaults_to_post_fader_and_persists() {
        use lt_audio_engine_v2::TrackMeterMode;
        assert_eq!(
            AppSettings::default().track_meter_mode,
            TrackMeterMode::PostFader
        );

        let legacy: AppSettings = serde_json::from_str("{}").expect("legacy settings");
        assert_eq!(legacy.track_meter_mode, TrackMeterMode::PostFader);

        let saved = AppSettings {
            track_meter_mode: TrackMeterMode::PreFader,
            ..AppSettings::default()
        };
        let json = serde_json::to_value(&saved).expect("serialize");
        assert_eq!(json["trackMeterMode"], "preFader");
        let back: AppSettings = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back.track_meter_mode, TrackMeterMode::PreFader);

        let post_pan: AppSettings =
            serde_json::from_str(r#"{"trackMeterMode":"postPan"}"#).expect("postPan");
        assert_eq!(post_pan.track_meter_mode, TrackMeterMode::PostPan);
    }

    #[test]
    fn startup_turns_the_pad_off_without_losing_its_configuration() {
        let saved = AppSettings {
            pad_enabled: true,
            pad_id: "warm".into(),
            pad_key: 7,
            pad_volume: 1.8,
            pad_output: "out:3-4".into(),
            pad_fade_in_seconds: 2.5,
            pad_fade_out_seconds: 4.0,
            pad_crossfade_seconds: 3.0,
            pad_follow_song_key: true,
            pad_stop_with_transport: true,
            ..AppSettings::default()
        };
        let mut expected = saved.clone();
        expected.pad_enabled = false;

        assert_eq!(runtime_settings_for_startup(saved), expected);
    }

    /// Upgrading must not change how loud the click actually is: a legacy `0.8`
    /// played at `0.8 * 2.5 = 2.0`, so it has to land on exactly `2.0` now.
    #[test]
    fn legacy_metronome_volume_keeps_the_same_audible_level() {
        let mut settings = AppSettings {
            metronome_volume: 0.8,
            ..AppSettings::default()
        };
        settings.migrate_legacy_metronome_volume();
        assert_eq!(settings.metronome_volume, 2.0);

        let mut silent = AppSettings {
            metronome_volume: 0.0,
            ..AppSettings::default()
        };
        silent.migrate_legacy_metronome_volume();
        assert_eq!(silent.metronome_volume, 0.0);
    }

    /// Values the dB fader wrote above unity are already real gains and must be
    /// left exactly as they are — double-scaling them would be a loud surprise.
    #[test]
    fn migration_leaves_new_model_gains_untouched() {
        for gain in [1.5, 2.0, 5.0, 10.0] {
            let mut settings = AppSettings {
                metronome_volume: gain,
                ..AppSettings::default()
            };
            settings.migrate_legacy_metronome_volume();
            assert_eq!(settings.metronome_volume, gain);
        }
    }

    /// Running the migration twice must not compound (a settings file is loaded
    /// once per launch, but the guard is what makes that safe).
    #[test]
    fn migration_is_idempotent() {
        let mut settings = AppSettings {
            metronome_volume: 0.8,
            ..AppSettings::default()
        };
        settings.migrate_legacy_metronome_volume();
        let once = settings.metronome_volume;
        settings.migrate_legacy_metronome_volume();
        assert_eq!(settings.metronome_volume, once);
    }

    #[test]
    fn default_settings_match_the_documented_values() {
        let settings = AppSettings::default();
        assert!(!settings.metronome_enabled);
        // Linear gain now, not a 0..1 slider scaled by 2.5 on the way out.
        // 2.0 is the same audible level the old `0.8` produced.
        assert_eq!(settings.metronome_volume, 2.0);
        assert_eq!(settings.metronome_output, "master");
        assert_eq!(settings.voice_guide_output, "monitor");
        assert_eq!(settings.enabled_output_channels, vec![0, 1]);
        assert_eq!(settings.master_output, "auto");
        assert_eq!(settings.monitor_output, "auto");
        assert_eq!(settings.global_jump_mode, "immediate");
        assert_eq!(settings.global_jump_bars, 4);
        assert_eq!(settings.vamp_mode, "section");
        assert_eq!(settings.timeline_navigation_scheme, "ableton");
        assert!(!settings.import_merge_matching_tracks);
        assert_eq!(settings.song_track_layout.as_deref(), Some("separate"));
        assert_eq!(settings.track_layout(), SongImportTrackMode::KeepSeparate);
        assert!(settings.auto_color_new_tracks);
        assert!(settings.reference_imported_audio);
        assert!(settings.midi_mappings.is_empty());
    }

    #[test]
    fn import_merge_matching_tracks_defaults_to_true_for_older_settings_files() {
        // The field postdates existing installs; a settings file without it must
        // keep the historical merge-on-import behaviour rather than silently
        // switching every user to separate tracks.
        let settings: AppSettings = serde_json::from_str("{}").expect("defaults");
        assert!(settings.import_merge_matching_tracks);

        let settings: AppSettings =
            serde_json::from_str(r#"{ "importMergeMatchingTracks": false }"#).expect("explicit");
        assert!(!settings.import_merge_matching_tracks);
    }

    #[test]
    fn track_layout_is_read_from_the_old_merge_switch_until_one_is_chosen() {
        let settings: AppSettings = serde_json::from_str("{}").expect("defaults");
        assert_eq!(settings.track_layout(), SongImportTrackMode::MergeIntoExisting);

        let settings: AppSettings =
            serde_json::from_str(r#"{ "importMergeMatchingTracks": false }"#).expect("old off");
        assert_eq!(settings.track_layout(), SongImportTrackMode::KeepSeparate);

        // The layout, once chosen, wins over the old switch.
        let settings: AppSettings = serde_json::from_str(
            r#"{ "importMergeMatchingTracks": true, "songTrackLayout": "songFolder" }"#,
        )
        .expect("layout");
        assert_eq!(settings.track_layout(), SongImportTrackMode::SongFolder);

        // A layout from a newer version falls back to the switch.
        let settings: AppSettings = serde_json::from_str(
            r#"{ "importMergeMatchingTracks": false, "songTrackLayout": "fromTheFuture" }"#,
        )
        .expect("unknown layout");
        assert_eq!(settings.track_layout(), SongImportTrackMode::KeepSeparate);
    }

    #[test]
    fn saving_a_layout_keeps_the_old_switch_meaning_the_same() {
        let mut settings = AppSettings::default();
        settings.song_track_layout = Some("songFolder".into());
        settings.sync_legacy_track_layout();
        assert!(!settings.import_merge_matching_tracks);

        settings.song_track_layout = Some("shared".into());
        settings.sync_legacy_track_layout();
        assert!(settings.import_merge_matching_tracks);

        // Without a layout the switch is the user's own and is left alone.
        let mut settings = AppSettings::default();
        settings.song_track_layout = None;
        settings.import_merge_matching_tracks = false;
        settings.sync_legacy_track_layout();
        assert!(!settings.import_merge_matching_tracks);
        assert_eq!(settings.song_track_layout, None);
    }

    #[test]
    fn auto_color_new_tracks_defaults_to_on_for_older_settings_files() {
        // El ajuste llega después de las instalaciones existentes: un fichero
        // sin el campo tiene que quedarse en el comportamiento nuevo (colorear),
        // que es el que el propietario del producto eligió por defecto.
        let settings: AppSettings = serde_json::from_str("{}").expect("defaults");
        assert!(settings.auto_color_new_tracks);

        let settings: AppSettings =
            serde_json::from_str(r#"{ "autoColorNewTracks": false }"#).expect("explicit");
        assert!(!settings.auto_color_new_tracks);
    }

    #[test]
    fn referencing_imported_audio_defaults_to_on_for_older_settings_files() {
        // Llega después de las instalaciones existentes. Por defecto, referenciar:
        // el gestor de ficheros que faltan (paso 08) ya está, que es lo que hace
        // que referenciar sea seguro, y copiar es lo que llenaba el teléfono.
        let settings: AppSettings = serde_json::from_str("{}").expect("defaults");
        assert!(settings.reference_imported_audio);

        let settings: AppSettings =
            serde_json::from_str(r#"{ "referenceImportedAudio": false }"#).expect("explicit");
        assert!(!settings.reference_imported_audio);
    }

    #[test]
    fn auto_save_defaults_to_on_every_five_minutes_for_older_settings_files() {
        // Autosave postdates existing installs; a settings file without the
        // fields must still get the protection rather than silently staying off.
        let settings: AppSettings = serde_json::from_str("{}").expect("defaults");
        assert!(settings.auto_save_enabled);
        assert_eq!(settings.auto_save_interval_minutes, 5);

        let settings: AppSettings = serde_json::from_str(
            r#"{ "autoSaveEnabled": false, "autoSaveIntervalMinutes": 10 }"#,
        )
        .expect("explicit");
        assert!(!settings.auto_save_enabled);
        assert_eq!(settings.auto_save_interval_minutes, 10);
    }

    #[test]
    fn deserializing_an_empty_object_fills_every_default() {
        // The settings file may predate any given field; serde defaults keep
        // older files loadable. An empty object must yield the full defaults,
        // except the track layout: an old file keeps merging, while a fresh
        // install (no file) starts with separate tracks; and the guide
        // language, which only follows the interface on a fresh install.
        let settings: AppSettings = serde_json::from_str("{}").expect("defaults");
        assert_eq!(
            settings,
            AppSettings {
                import_merge_matching_tracks: true,
                song_track_layout: None,
                voice_guide_language_auto: None,
                ..AppSettings::default()
            }
        );
    }

    #[test]
    fn deserializing_a_partial_object_overrides_only_named_fields() {
        let json = r#"{ "metronomeEnabled": true, "globalJumpBars": 8 }"#;
        let settings: AppSettings = serde_json::from_str(json).expect("partial");
        assert!(settings.metronome_enabled);
        assert_eq!(settings.global_jump_bars, 8);
        // Untouched fields stay at their defaults.
        assert_eq!(settings.metronome_volume, 2.0);
        assert_eq!(settings.vamp_bars, 4);
    }

    #[test]
    fn settings_round_trip_through_json() {
        let mut settings = AppSettings::default();
        settings.locale = Some("es".into());
        settings.metronome_volume = 0.42;
        settings.midi_mappings.insert(
            "play".into(),
            MidiBinding::new(0x90, 60),
        );
        let json = serde_json::to_string(&settings).expect("serialize");
        let restored: AppSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(restored, settings);
    }

    #[test]
    fn camel_case_field_names_are_used_on_the_wire() {
        let json = serde_json::to_string(&AppSettings::default()).expect("serialize");
        assert!(json.contains("metronomeVolume"));
        assert!(json.contains("globalJumpMode"));
        assert!(!json.contains("metronome_volume"));
    }

    #[test]
    fn old_midi_mappings_load_and_migrate() {
        // The exact shapes the pre-plan learn wrote: CC, note on, note off.
        let json = r#"{ "midiMappings": {
            "param:metronome_volume": { "status": 176, "data1": 7, "isCc": true },
            "action:play": { "status": 144, "data1": 60, "isCc": false },
            "action:stop": { "status": 128, "data1": 61, "isCc": false }
        } }"#;
        let mut settings: AppSettings = serde_json::from_str(json).expect("old file");
        settings.migrate_midi_mappings();
        assert_eq!(settings.midi_mappings["param:metronome_volume"], MidiBinding::new(0xB0, 7));
        assert_eq!(settings.midi_mappings["action:play"], MidiBinding::new(0x90, 60));
        assert_eq!(settings.midi_mappings["action:stop"], MidiBinding::new(0x90, 61));
    }

    #[test]
    fn midi_binding_uses_camel_case_is_cc() {
        let json = serde_json::to_string(&MidiBinding::new(0xB0, 2))
        .expect("serialize");
        assert!(json.contains("isCc"));
    }

    #[test]
    fn decoding_cache_fields_default_to_none_and_survive_empty_object() {
        // Older settings files predate these fields; an empty object must still
        // deserialize and leave them unset (= OS default dir / automatic limit).
        let settings: AppSettings = serde_json::from_str("{}").expect("defaults");
        assert_eq!(settings.decoding_cache_dir, None);
        assert_eq!(settings.decoding_cache_max_gb, None);
    }

    #[test]
    fn decoding_cache_fields_round_trip() {
        let mut settings = AppSettings::default();
        settings.decoding_cache_dir = Some("D:/lt-cache".into());
        settings.decoding_cache_max_gb = Some(8);
        let json = serde_json::to_string(&settings).expect("serialize");
        assert!(json.contains("decodingCacheDir"));
        assert!(json.contains("decodingCacheMaxGb"));
        let restored: AppSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(restored, settings);
    }

    #[test]
    fn settings_store_reads_back_what_was_set() {
        let store = AppSettingsStore::new(AppSettings::default());
        assert_eq!(store.current().unwrap().metronome_volume, 2.0);

        let mut next = AppSettings::default();
        next.metronome_volume = 0.1;
        store.set(next).unwrap();
        assert_eq!(store.current().unwrap().metronome_volume, 0.1);
    }
}

#[cfg(test)]
mod copy_panel_settings_tests {
    use super::*;
    use serde_json::Value;

    /// Every field of the panel is copied, and nothing else: a field added to
    /// the settings and forgotten in the copy would be lost on save.
    fn copies_only(prefix: &str, copy: fn(&mut AppSettings, &AppSettings)) {
        let base = AppSettings::default();
        let mut other = serde_json::to_value(&base).unwrap();
        for (key, value) in other.as_object_mut().unwrap() {
            let changed = match value {
                Value::Bool(on) => Value::Bool(!*on),
                Value::Number(n) if n.is_f64() => (n.as_f64().unwrap() + 0.5).into(),
                Value::Number(n) => (n.as_i64().unwrap() + 1).into(),
                Value::String(_) if key == "voiceGuideCountStyle" => "halfTime".into(),
                Value::Null if key == "voiceGuideLanguageAuto" => "es".into(),
                Value::String(text) if key.starts_with(prefix) => format!("{text}x").into(),
                _ => continue,
            };
            *value = changed;
        }
        let other: AppSettings = serde_json::from_value(other).unwrap();
        let mut merged = base.clone();
        copy(&mut merged, &other);

        let base = serde_json::to_value(&base).unwrap();
        let other = serde_json::to_value(&other).unwrap();
        let merged = serde_json::to_value(&merged).unwrap();
        for (key, value) in merged.as_object().unwrap() {
            if key.starts_with(prefix) {
                assert_ne!(other[key], base[key], "{key} did not change in the test");
                assert_eq!(value, &other[key], "{key} was not copied");
            } else {
                assert_eq!(value, &base[key], "{key} is not part of the panel");
            }
        }
    }

    #[test]
    fn a_panel_only_writes_its_own_settings() {
        copies_only("metronome", AppSettings::copy_metronome_from);
        copies_only("voiceGuide", AppSettings::copy_voice_guide_from);
        copies_only("pad", AppSettings::copy_pad_from);
    }
}
