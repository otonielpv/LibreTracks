use serde::{Deserialize, Serialize};

fn default_song_bpm() -> f64 {
    120.0
}

fn default_song_time_signature() -> String {
    "4/4".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub songs: Vec<Song>,
    pub setlists: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Song {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub key: Option<String>,
    #[serde(default = "default_song_bpm")]
    pub bpm: f64,
    #[serde(default = "default_song_time_signature")]
    pub time_signature: String,
    pub duration_seconds: f64,
    #[serde(default)]
    pub tempo_markers: Vec<TempoMarker>,
    #[serde(default)]
    pub time_signature_markers: Vec<TimeSignatureMarker>,
    #[serde(default)]
    pub regions: Vec<SongRegion>,
    pub tracks: Vec<Track>,
    pub clips: Vec<Clip>,
    /// MIDI clips, kept in a list of their own rather than mixed into `clips`:
    /// they carry messages instead of audio, and every consumer of `clips`
    /// (mixer, waveforms, warp) would have to learn to skip them. Songs saved
    /// before MIDI tracks existed deserialize to an empty list.
    #[serde(default)]
    pub midi_clips: Vec<MidiClip>,
    /// Video clips, in a list of their own for the same reason as
    /// `midi_clips`: they carry pictures, not audio, and every consumer of
    /// `clips` (mixer, waveforms, warp, render) would have to learn to skip
    /// them. Songs saved before video tracks existed deserialize to an empty
    /// list. An empty list is left out on save so a song without video stays
    /// a valid v7 document that 1.12.x opens.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub video_clips: Vec<VideoClip>,
    pub section_markers: Vec<Marker>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TempoMarker {
    pub id: String,
    pub start_seconds: f64,
    pub bpm: f64,
    /// The tempo glides from `bpm` here to the next tempo marker's, which it
    /// reaches exactly there (a ramp, as a sloped segment of Ableton's tempo
    /// automation). Linear in time. Without a next marker it holds `bpm`.
    /// Older sessions have no field: a step, as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ramp: bool,
    /// Tempo de la GRABACIÓN desde esta marca, a velocidad original (como el
    /// `warp_source_bpm` de la región, pero a partir de aquí). Con él la marca
    /// cambia la velocidad del audio, como la automatización de tempo de
    /// Ableton: el audio suena a `bpm` donde fue grabado a `source_bpm`, y los
    /// pulsos de la grabación se conservan (ver `warp_map`).
    ///
    /// `None` —y lo que deserializan las sesiones de antes— es una marca que
    /// DESCRIBE la grabación: su tempo original se deduce del ritmo de warp de
    /// su región (`bpm / ratio`), así que no cambia la velocidad del audio,
    /// como siempre. Solo cuenta dentro de una región con warp; en la marca
    /// del arranque de la región manda `warp_source_bpm`. Con `ramp`, el tempo
    /// original también se desliza hasta el `source_bpm` de la marca siguiente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_bpm: Option<f64>,
}

/// El tono audible de una canción: la transposición con la que arranca y sus
/// cambios de tono (posiciones relativas a su inicio).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct PitchMap {
    pub transpose: i32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<PitchChange>,
}

impl PitchMap {
    /// La transposición que suena en `offset`.
    pub fn transpose_at(&self, offset: f64) -> i32 {
        self.changes
            .iter()
            .filter(|change| change.offset_seconds <= offset + 1e-6)
            .max_by(|a, b| a.offset_seconds.total_cmp(&b.offset_seconds))
            .map_or(self.transpose, |change| change.semitones)
    }
}

/// Un cambio de tono audible dentro de una canción (ver
/// `SongRegion::pitch_changes`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PitchChange {
    pub id: String,
    /// Segundos de fuente desde el inicio de la región.
    pub offset_seconds: f64,
    /// Transposición total desde aquí (no relativa al cambio anterior).
    pub semitones: i32,
}

impl SongRegion {
    /// Quita el crossfade con la anterior: los segundos Y la forma (sin
    /// segundos no hay forma). Todo sitio que borra el crossfade pasa por aquí.
    pub fn clear_crossfade(&mut self) {
        self.crossfade_seconds = None;
        self.crossfade_shape = None;
    }

    /// Transposición que suena en `offset` (segundos de fuente desde el
    /// inicio): la del último cambio de tono en o antes de él, o la de la
    /// canción.
    /// Su mapa de tono (para capturar el original de un arreglo).
    pub fn pitch_map(&self) -> PitchMap {
        PitchMap {
            transpose: self.transpose_semitones,
            changes: self.pitch_changes.clone(),
        }
    }

    pub fn transpose_at(&self, offset: f64) -> i32 {
        self.pitch_changes
            .iter()
            .filter(|change| change.offset_seconds <= offset + 1e-6)
            .max_by(|a, b| a.offset_seconds.total_cmp(&b.offset_seconds))
            .map_or(self.transpose_semitones, |change| change.semitones)
    }

    /// El tramo `[start, end)` (segundos de TIMELINE de fuente) de los cambios
    /// de tono: la transposición con la que arranca y los cambios de dentro,
    /// con posiciones desde `start`. Para partir o recortar una canción sin
    /// que cambie lo que suena.
    pub fn pitch_between(&self, start: f64, end: f64) -> (i32, Vec<PitchChange>) {
        let from = start - self.start_seconds;
        let to = end - self.start_seconds;
        let initial = self.transpose_at(from);
        let changes = self
            .pitch_changes
            .iter()
            .filter(|change| change.offset_seconds > from + 1e-6 && change.offset_seconds < to - 1e-6)
            .map(|change| PitchChange {
                offset_seconds: change.offset_seconds - from,
                ..change.clone()
            })
            .collect();
        (initial, changes)
    }

    /// Tras cambiar `start_seconds`/`end_seconds` en sitio: los cambios de
    /// tono vuelven a su instante (como `rebase_key_changes`). Si el inicio
    /// avanzó por encima de alguno, la canción arranca con el tono que regía.
    pub fn rebase_pitch_changes(&mut self, previous_start: f64) {
        if self.pitch_changes.is_empty() {
            return;
        }
        let current_start = self.start_seconds;
        let current_end = self.end_seconds;
        self.start_seconds = previous_start;
        let (initial, changes) = self.pitch_between(current_start, current_end);
        self.start_seconds = current_start;
        if current_start > previous_start {
            self.transpose_semitones = initial;
        }
        self.pitch_changes = changes;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongRegion {
    pub id: String,
    pub name: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    #[serde(default)]
    pub transpose_semitones: i32,
    /// The song's original musical key (e.g. `"Dm"`, `"F#"`). Pure display
    /// metadata: the effective key shown to the user is this value transposed
    /// by `transpose_semitones`. `None` when unset. Sessions saved before this
    /// field deserialize to `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// When true, every track in this region is time-stretched so the audio's
    /// original tempo (`warp_source_bpm`) aligns with the timeline's effective
    /// tempo. Pitch is preserved. Warp applies to the whole region — it is
    /// not per-track and not gated by `transpose_semitones`.
    #[serde(default)]
    pub warp_enabled: bool,
    /// BPM of the source audio at unity speed. Kept as `Option` even when
    /// warp is disabled so toggling off and back on preserves the user's
    /// configured value.
    #[serde(default)]
    pub warp_source_bpm: Option<f64>,
    #[serde(default)]
    pub master: SongMaster,
    /// Width, in rem, of this song's column in the compact view. Pure view
    /// state — it has no effect on playback, the timeline, or any export.
    /// `None` (the default, and what pre-existing sessions deserialize to)
    /// means "use the view's default width", so a project the user never
    /// resized keeps looking exactly as it did before this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_column_width_rem: Option<f64>,
    /// Crossfade con la canción ANTERIOR del medley, en segundos (plan
    /// crossfade). En el fichero las regiones nunca se solapan: la entrante
    /// empieza donde acaba la saliente y este campo dice cuánto se solapan en
    /// memoria (`crossfade::expand_crossfades`). Una versión vieja lo ignora y
    /// abre las canciones seguidas, sin crossfade. `None` = sin crossfade.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crossfade_seconds: Option<f64>,
    /// Forma del crossfade con la anterior (plan `crossfade-shape`): curva y
    /// punto de cruce. `None` = forma por defecto (potencia igual, a la
    /// mitad) y es lo que se guarda siempre que no haya otra. Sin
    /// `crossfade_seconds` no hay forma (`clear_crossfade`). Una versión vieja
    /// la ignora.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::crossfade_shape::tolerant_shape"
    )]
    pub crossfade_shape: Option<crate::crossfade_shape::CrossfadeShape>,
    /// Original de la canción y sus arreglos (reordenar, repetir y quitar
    /// secciones). `None` —y lo que deserializan las sesiones de antes— es una
    /// canción sin original capturado. Se omite al guardar, así que una canción
    /// sin arreglos se escribe igual que antes de que existiera el campo. Una
    /// versión vieja lo ignora y ve el timeline lineal que el arreglo escribió.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure: Option<SongStructure>,
    /// Letra y acordes de la canción (ChordPro) y cómo se sincronizan con sus
    /// marcas. `None` —y lo que deserializan las sesiones de antes— es una
    /// canción sin letra. Se omite al guardar, así que una versión vieja abre
    /// la sesión igual.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<SongChart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_image: Option<String>,
    /// Cómo cuenta la voz guía la entrada de las secciones de ESTA canción.
    /// `None` —y lo que deserializan las sesiones de antes— sigue el ajuste
    /// global (`AppSettings.voice_guide_count_style`). Se omite al guardar, así
    /// que una canción sin preferencia se escribe igual que antes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_guide_count_style: Option<VoiceGuideCountStyle>,
    /// Cambios de nota (modulaciones) dentro de la canción, ordenados. `key`
    /// es la nota con la que ARRANCA; cada cambio rige desde su posición hasta
    /// el siguiente. Posiciones relativas al inicio de la región y en tiempo de
    /// fuente, así que mover o reordenar la canción y el warp no las tocan.
    /// Se omite si está vacío: una versión vieja ve la nota inicial.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_changes: Vec<KeyChange>,
    /// Cambios de TONO audibles dentro de la canción: desde cada uno, el audio
    /// suena transpuesto `semitones` (en lugar de `transpose_semitones`), sin
    /// cambiar la velocidad (necesita warp). Ordenados; posiciones relativas al
    /// inicio de la región y en tiempo de fuente, como `key_changes`. A
    /// diferencia de estos (que solo rotulan la nota), estos se oyen. Se omite
    /// si está vacío: las sesiones de antes no cambian.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pitch_changes: Vec<PitchChange>,
    /// Loop de batería asignado a esta canción (copia incrustada del patrón,
    /// plan `drum-loops`). `None` —y lo que deserializan las sesiones de
    /// antes— es una canción sin loop propio. Se omite al guardar, así que una
    /// canción sin loop se escribe igual que antes y una versión vieja, que no
    /// rechaza campos desconocidos, lo ignora.
    #[serde(rename = "loop", default, skip_serializing_if = "Option::is_none")]
    pub drum_loop: Option<crate::drum_loops::RegionLoop>,
    /// Vínculo con la presentación de esta canción en el programa de letras
    /// (plan `lyrics-sync`). `None` —y lo que deserializan las sesiones de
    /// antes— es una canción sin vincular. Se omite al guardar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<RegionLyrics>,
    /// Nombre del medley al que pertenece la canción. Las canciones SEGUIDAS
    /// con el mismo nombre forman un medley: suenan de corrido, sin la pausa
    /// ni el vamp entre canciones. `None` —y lo que deserializan las sesiones
    /// de antes— es una canción suelta. Se omite al guardar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub medley: Option<String>,
}

/// Programa de proyección de letras. Acepta valores desconocidos para que una
/// versión vieja no rompa con programas añadidos después.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "camelCase")]
pub enum LyricsSoftware {
    #[default]
    ProPresenter,
    FreeShow,
    Holyrics,
    #[serde(rename = "openLp")]
    OpenLp,
    #[serde(other)]
    Unknown,
}

/// Cómo avanzan las diapositivas dentro de una sección.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum StepMode {
    /// Repartidas en compases enteros sobre la duración de la sección.
    #[default]
    Auto,
    /// Los pasos grabados por el usuario (`RegionLyrics.steps`).
    Manual,
    /// Solo la primera diapositiva.
    Off,
}

/// Letra en proyección de una canción.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RegionLyrics {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Uno por programa: cambiar de programa no borra el vínculo del otro.
    #[serde(default)]
    pub links: Vec<LyricsLink>,
    /// Cambios de diapositiva grabados, independientes del programa.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<LyricsStep>,
    /// Modo de la canción de antes: solo vale para las secciones sin uno
    /// propio en `sections`.
    #[serde(default)]
    pub step_mode: StepMode,
    /// Cómo avanza cada sección, por id de marca exacto (`~n` incluido: cada
    /// repetición se edita por separado).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<SectionTiming>,
    /// Adelanto propio de una marca (id exacto): manda sobre el de la
    /// canción para esa sección y sus cambios calculados.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leads: Vec<SectionLead>,
    /// Adelanto propio de la canción; `None` = el global.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<crate::lead_time::LeadTime>,
}

impl Default for RegionLyrics {
    fn default() -> Self {
        Self {
            enabled: true,
            links: Vec::new(),
            steps: Vec::new(),
            step_mode: StepMode::Auto,
            sections: Vec::new(),
            leads: Vec::new(),
            lead: None,
        }
    }
}

/// La presentación de una canción en un programa.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LyricsLink {
    pub software: LyricsSoftware,
    /// Id del programa: caché válida solo en ese equipo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_id: Option<String>,
    /// Nombre de la presentación: la fuente de verdad portátil.
    #[serde(default)]
    pub presentation_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<SectionOverride>,
    /// Diapositivas elegidas a mano para una marca (id exacto), en la
    /// numeración del programa: sustituyen a las de su grupo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slides: Vec<SlideSelection>,
    /// Qué se muestra al empezar la canción, antes de su primera marca.
    /// `None` = automático (la diapositiva de título si la hay; si no, limpiar).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<StartTarget>,
}

/// Las diapositivas de una marca, elegidas en el editor de la sección.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SlideSelection {
    pub marker_id: String,
    /// Índices del programa (los de `StructureEntry.first_index`), en orden.
    pub indexes: Vec<u32>,
}

/// Lo que se muestra al empezar una canción.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StartTarget {
    /// Pantalla en blanco.
    Clear,
    /// Sin texto, con el fondo.
    ClearText,
    /// Esta diapositiva de la presentación (índice del programa).
    Slide { index: u32 },
}

/// Cómo pasan las diapositivas de una sección.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SlideTiming {
    /// Repartidas en compases enteros sobre la duración de la sección.
    Auto,
    /// Una cada `bars` compases desde el inicio de la sección.
    EveryBars { bars: u32 },
    /// Los cambios grabados (`RegionLyrics.steps`).
    Recorded,
    /// Solo la primera.
    FirstOnly,
}

/// El adelanto propio de una marca.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SectionLead {
    pub marker_id: String,
    pub lead: crate::lead_time::LeadTime,
}

/// El modo de una sección.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SectionTiming {
    pub marker_id: String,
    pub timing: SlideTiming,
}

/// Corrección manual del emparejado de una marca. `marker_id` es el id base
/// (vale para todas las repeticiones) o uno con `~n` (solo esa vez).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SectionOverride {
    pub marker_id: String,
    pub target: OverrideTarget,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OverrideTarget {
    /// Mostrar este grupo de la presentación.
    Group { label: String },
    /// Dejar la pantalla en blanco (sin texto ni fondo).
    Clear,
    /// Quitar solo el texto: el fondo se queda (interludios, instrumentales).
    ClearText,
    /// No mandar nada (lo que haya puesto el operador se queda).
    Skip,
}

/// Cambio de diapositiva dentro de una sección, en pulsos desde su inicio.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LyricsStep {
    pub marker_id: String,
    pub offset_beats: f64,
}

impl RegionLyrics {
    pub fn link_for(&self, software: LyricsSoftware) -> Option<&LyricsLink> {
        self.links.iter().find(|link| link.software == software)
    }

    pub fn link_for_mut(&mut self, software: LyricsSoftware) -> Option<&mut LyricsLink> {
        self.links.iter_mut().find(|link| link.software == software)
    }

    /// Pasos grabados de una marca, en orden: los de su id exacto si los
    /// tiene (grabados en el editor de esa repetición); si no, los de su id
    /// base (el grabador de antes valía para todas las repeticiones).
    pub fn steps_for(&self, marker_id: &str) -> Vec<f64> {
        let base = chart_link_marker_id(marker_id);
        let own = self.steps.iter().any(|step| step.marker_id == marker_id);
        let wanted = if own { marker_id } else { base };
        let mut beats: Vec<f64> = self
            .steps
            .iter()
            .filter(|step| step.marker_id == wanted && step.offset_beats.is_finite())
            .map(|step| step.offset_beats.max(0.0))
            .collect();
        beats.sort_by(|a, b| a.total_cmp(b));
        beats
    }

    /// El adelanto propio de una marca (id exacto), si lo tiene.
    pub fn lead_for(&self, marker_id: &str) -> Option<crate::lead_time::LeadTime> {
        self.leads
            .iter()
            .find(|entry| entry.marker_id == marker_id)
            .map(|entry| entry.lead)
    }

    /// Cómo avanza una marca: lo elegido para ese id exacto; si no, lo que
    /// dice el modo de la canción.
    pub fn timing_for(&self, marker_id: &str) -> SlideTiming {
        self.sections
            .iter()
            .find(|entry| entry.marker_id == marker_id)
            .map(|entry| entry.timing)
            .unwrap_or(match self.step_mode {
                StepMode::Auto => SlideTiming::Auto,
                StepMode::Manual => SlideTiming::Recorded,
                StepMode::Off => SlideTiming::FirstOnly,
            })
    }
}

impl LyricsLink {
    /// Las diapositivas elegidas a mano para esta marca (id exacto).
    pub fn slides_for(&self, marker_id: &str) -> Option<&[u32]> {
        self.slides
            .iter()
            .find(|entry| entry.marker_id == marker_id && !entry.indexes.is_empty())
            .map(|entry| entry.indexes.as_slice())
    }

    /// La corrección de una marca: la de su `~n` exacto si existe; si no, la
    /// de su id base.
    pub fn override_for(&self, marker_id: &str) -> Option<&OverrideTarget> {
        let exact = self
            .overrides
            .iter()
            .find(|entry| entry.marker_id == marker_id);
        exact
            .or_else(|| {
                let base = chart_link_marker_id(marker_id);
                self.overrides.iter().find(|entry| entry.marker_id == base)
            })
            .map(|entry| &entry.target)
    }
}

/// Un cambio de nota dentro de una canción. Igual que `SongRegion.key`, es la
/// nota ORIGINAL (sin la transposición de la región) en la forma canónica en
/// sostenidos (`"E"`, `"F#m"`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KeyChange {
    pub id: String,
    /// Segundos desde el inicio de la región, en tiempo de fuente.
    pub offset_seconds: f64,
    pub key: String,
}

/// La nota de una canción a lo largo del tiempo: la inicial y sus cambios,
/// relativos al inicio de lo que describa (región, original de un arreglo).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct KeyMap {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<KeyChange>,
}

/// Cómo se reparte el conteo hablado de la voz guía en los compases previos a
/// una sección. A tempos rápidos las bandas no cuentan "1 2 3 4" en negras: o
/// marcan primero un compás a medio tiempo ("1 · 2 · | 1 2 3 4") o cuentan todo
/// a medio tiempo. El motor lo recibe como entero (`as_engine_value`): ese
/// orden es ABI, sólo se añade al final.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum VoiceGuideCountStyle {
    /// "1 2 3 4": una cifra por pulso (el comportamiento de siempre).
    #[default]
    Full,
    /// "1 · 2 · | 1 2 3 4": un compás en blancas y luego el conteo normal.
    HalfThenFull,
    /// "1 · 2 · | 3 · 4 ·": todo el conteo a medio tiempo (dura el doble).
    HalfTime,
}

impl VoiceGuideCountStyle {
    /// Valor de `lt::VoiceGuideCountStyle` en el motor C++.
    pub fn as_engine_value(self) -> i32 {
        match self {
            Self::Full => 0,
            Self::HalfThenFull => 1,
            Self::HalfTime => 2,
        }
    }
}

/// Letra y acordes de una canción, y su sincronía con la secuencia.
///
/// El texto es ChordPro (`{section: Coro}`, `[C]letra`): pocos KB que viajan
/// dentro de la sesión. Del PDF del que salió no se guarda nada.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongChart {
    pub text: String,
    /// Qué sección del texto se muestra en cada marca. Anclados a la MARCA, no
    /// a un tiempo: sobreviven a mover la marca y a los arreglos (una
    /// repetición `"{id}~{n}"` usa el enlace de `id`).
    #[serde(default)]
    pub links: Vec<ChartLink>,
    /// De dónde se importó (Planning Center), para "Actualizar desde la
    /// fuente". Ausente en las hojas escritas o importadas de un archivo y en
    /// las sesiones de antes de la importación inteligente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ChartSource>,
    /// Seguimiento de la letra propio de esta canción (foco de 1, 2 o 3
    /// líneas, la sección entera o apagado). Ausente = el general del
    /// dispositivo. Un valor que esta versión no conoce se lee como ausente.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_chart_follow"
    )]
    pub follow: Option<ChartFollow>,
}

/// Qué resalta y mantiene a la vista el seguimiento de la letra. Espeja TS
/// `SongChart.follow`: `{ "focus": 1 | 2 | 3 | "section" | "off" }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowFocus {
    Lines(u8),
    Section,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ChartFollow {
    pub focus: FollowFocus,
}

impl Serialize for FollowFocus {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            FollowFocus::Lines(count) => serializer.serialize_u8(*count),
            FollowFocus::Section => serializer.serialize_str("section"),
            FollowFocus::Off => serializer.serialize_str("off"),
        }
    }
}

impl ChartFollow {
    /// `None` para cualquier forma que no sea un foco conocido.
    pub fn from_value(value: &serde_json::Value) -> Option<Self> {
        let focus = match value.get("focus")? {
            serde_json::Value::Number(number) => match number.as_u64()? {
                count @ 1..=3 => FollowFocus::Lines(count as u8),
                _ => return None,
            },
            serde_json::Value::String(text) if text == "section" => FollowFocus::Section,
            serde_json::Value::String(text) if text == "off" => FollowFocus::Off,
            _ => return None,
        };
        Some(Self { focus })
    }
}

fn lenient_chart_follow<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<ChartFollow>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.as_ref().and_then(ChartFollow::from_value))
}

/// El origen de una hoja importada de un servicio. Nunca sincroniza solo:
/// el usuario pide actualizar y revisa los cambios.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ChartSource {
    /// `"planningCenter"`. Una cadena y no un enum: una fuente que esta
    /// versión no conoce se conserva al abrir y guardar.
    pub provider: String,
    pub song_id: String,
    pub arrangement_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_item_id: Option<String>,
    /// Tono en la fuente (`chord_chart_key` o el del culto).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// `updated_at` del arreglo cuando se importó.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// Huella del texto tal como se guardó al importar (TS `chartTextHash`):
    /// si el texto ya no da esta huella, se editó en LibreTracks.
    pub imported_hash: String,
}

/// Una marca y la sección del texto que suena desde ella.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChartLink {
    pub marker_id: String,
    /// Índice de la sección en el texto, empezando en 0.
    pub section: u32,
    /// Cuándo empieza cada línea de la sección, en pulsos desde la marca.
    /// Vacío = repartidas a partes iguales hasta la marca siguiente. En
    /// pulsos y no en segundos para que un cambio de tempo no las descuadre.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub line_beats: Vec<f64>,
    /// Veces que la sección suena seguida dentro de esta marca (un Coro largo
    /// que se canta dos veces). Ausente = una. Las líneas se reparten en esas
    /// pasadas cuando no hay tiempos grabados.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<u32>,
    /// Pulsos ANTES de la marca en que ya se muestra la letra de la sección
    /// (anacrusa: se empieza a cantar en el compás anterior). Ausente = en la
    /// marca. Una versión vieja lo ignora.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_beats: Option<f64>,
}

impl ChartLink {
    /// Mayor adelanto aceptado, en pulsos.
    pub const MAX_LEAD_BEATS: f64 = 16.0;
}

impl SongChart {
    /// Mayor texto aceptado. Una canción ronda los 2-4 KB; el tope sólo evita
    /// que un import descontrolado engorde la sesión.
    pub const MAX_TEXT_BYTES: usize = 256 * 1024;

    pub fn link_for(&self, marker_id: &str) -> Option<&ChartLink> {
        let base = chart_link_marker_id(marker_id);
        self.links.iter().find(|link| link.marker_id == base)
    }

    /// Deja el gráfico en un estado válido: enlaces a marcas que existen, uno
    /// por marca (el último gana), con ids de marca original y pulsos finitos,
    /// no negativos y en orden.
    pub fn normalize(&mut self, marker_exists: impl Fn(&str) -> bool) {
        let mut normalized: Vec<ChartLink> = Vec::new();
        for mut link in std::mem::take(&mut self.links) {
            link.marker_id = chart_link_marker_id(&link.marker_id).to_string();
            if !marker_exists(&link.marker_id) {
                continue;
            }
            let mut beats: Vec<f64> = link
                .line_beats
                .iter()
                .copied()
                .filter(|beat| beat.is_finite())
                .map(|beat| beat.max(0.0))
                .collect();
            beats.sort_by(|left, right| left.total_cmp(right));
            link.line_beats = beats;
            link.repeat = link.repeat.filter(|times| (2..=16).contains(times));
            link.lead_beats = link
                .lead_beats
                .filter(|beats| beats.is_finite() && *beats > 0.0)
                .map(|beats| beats.min(ChartLink::MAX_LEAD_BEATS));
            normalized.retain(|existing| existing.marker_id != link.marker_id);
            normalized.push(link);
        }
        self.links = normalized;
    }
}

/// El id de marca con el que se guarda un enlace: sin el sufijo `~n` que los
/// arreglos ponen a las repeticiones.
pub fn chart_link_marker_id(marker_id: &str) -> &str {
    marker_id.split('~').next().unwrap_or(marker_id)
}

/// Original de una canción y los arreglos construidos a partir de él.
///
/// Invariante: si `applied_arrangement_id` es `Some`, el contenido de la región
/// en el timeline es exactamente `build_arrangement(original, bloques)`
/// trasladado a su inicio. Nada guarda contenido arreglado que no se pueda
/// volver a derivar del original.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongStructure {
    /// Contenido de la canción tal como era antes de aplicar ningún arreglo,
    /// en tiempo de fuente. Ver [`OriginalSnapshot`] para el sistema de
    /// coordenadas.
    pub original: OriginalSnapshot,
    /// Secciones del original, en orden. Se derivan de las marcas de categoría
    /// Section al capturar y se guardan para no recalcularlas.
    pub sections: Vec<OriginalSection>,
    /// Arreglos guardados ("Domingo", "Versión corta"…).
    #[serde(default)]
    pub arrangements: Vec<Arrangement>,
    /// Arreglo aplicado ahora en el timeline. `None` = el timeline ES el
    /// original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_arrangement_id: Option<String>,
}

/// Las mismas listas que `Song`, filtradas a una región, en tiempo de fuente
/// (sin warp).
///
/// **Coordenadas.** Las posiciones se guardan tal como estaban en el timeline
/// al capturar, junto con `origin_seconds` (el inicio de la región en ese
/// momento). La posición relativa de algo es `posición - origin_seconds`, y
/// colocar el original en una región que ahora empieza en `s` es sumar
/// `s - origin_seconds` a todo. Guardarlo así, y no ya restado, es lo que hace
/// exacta la identidad: si la canción no se ha movido el desplazamiento es 0
/// y cada posición vuelve bit a bit, cosa que `(x - s) + s` no garantiza en
/// coma flotante. Mover la canción no toca la instantánea.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct OriginalSnapshot {
    /// Inicio de la región cuando se capturó.
    pub origin_seconds: f64,
    /// Duración original de la región.
    pub duration_seconds: f64,
    /// Tempo que regía en el inicio de la región, venga de una marca de dentro
    /// o de fuera (la canción anterior, o el tempo base del proyecto). Con él
    /// se decide si un tramo necesita una marca de tempo de arranque.
    pub base_bpm: f64,
    /// Compás que regía en el inicio de la región, igual que `base_bpm`.
    pub base_time_signature: String,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub midi_clips: Vec<MidiClip>,
    #[serde(default)]
    pub video_clips: Vec<VideoClip>,
    #[serde(default)]
    pub tempo_markers: Vec<TempoMarker>,
    #[serde(default)]
    pub time_signature_markers: Vec<TimeSignatureMarker>,
    /// Todas las marcas de la región: las de sección y las de cue.
    #[serde(default)]
    pub section_markers: Vec<Marker>,
    /// Cues de automatización de la canción. Viven en el `Song` (aunque en
    /// ejecución estén en `automation.ltautomation`) para que deshacer, que
    /// sólo apila `Song`, restaure también su original. Los destinos `Frame`
    /// de sus saltos están en las mismas coordenadas que el resto.
    #[serde(default)]
    pub automation_cues: Vec<crate::automation::AutomationCue>,
    /// La nota de la región al capturar (inicial y cambios, relativos a
    /// `origin_seconds`). `None` en los originales capturados antes de los
    /// cambios de nota: aplicar un arreglo entonces no toca la nota.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<KeyMap>,
    /// El tono audible de la canción en el original: su transposición y sus
    /// cambios de tono. Con él cada tramo del arreglo suena con el tono que
    /// tenía. `None` en los originales capturados antes de existir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<PitchMap>,
}

/// Una sección del original: desde una marca de categoría Section hasta la
/// siguiente o el final de la región. Posiciones RELATIVAS al inicio de la
/// región (en fuente): la primera empieza en 0 y la última acaba en la
/// duración del original.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OriginalSection {
    /// Id de la marca que la abre, o el id estable de la sección implícita
    /// "Inicio" (ver `implicit_start_section_id`) si la primera marca no está
    /// en el inicio de la región.
    pub marker_id: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

/// Un arreglo guardado: una lista de secciones del original en el orden en
/// que deben sonar.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Arrangement {
    pub id: String,
    pub name: String,
    pub blocks: Vec<ArrangementBlock>,
}

/// Un bloque del arreglo: una aparición de una sección del original.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArrangementBlock {
    pub id: String,
    pub section_marker_id: String,
    /// Contenido propio: el bloque se editó y ya no sigue al original.
    /// `None` = al construir se copia la sección del original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<BlockContent>,
}

/// Lo que hay en el tramo de un bloque editado, RELATIVO a su inicio (0 = donde
/// empieza el bloque en el arreglo), en tiempo de fuente (sin warp). Los
/// destinos `Frame` de los saltos de sus cues también son relativos.
///
/// Solo guarda lo que se puede editar bloque a bloque. Las marcas de sección,
/// el tempo, el compás y la nota definen la forma de la canción y salen
/// siempre del original.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct BlockContent {
    /// Duración de la sección cuando se guardó: si el original cambia, lo que
    /// pase del final nuevo se recorta al construir.
    pub duration_seconds: f64,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub midi_clips: Vec<MidiClip>,
    #[serde(default)]
    pub video_clips: Vec<VideoClip>,
    /// Solo marcas de categoría Cue (avisos).
    #[serde(default)]
    pub cue_markers: Vec<Marker>,
    #[serde(default)]
    pub automation_cues: Vec<crate::automation::AutomationCue>,
}

/// Id estable de la sección implícita "Inicio" de una región: el tramo entre
/// el inicio de la región y su primera marca de sección.
pub fn implicit_start_section_id(region_id: &str) -> String {
    format!("{region_id}~start")
}

impl SongStructure {
    pub fn applied_arrangement(&self) -> Option<&Arrangement> {
        let id = self.applied_arrangement_id.as_deref()?;
        self.arrangements.iter().find(|arrangement| arrangement.id == id)
    }

    pub fn section(&self, marker_id: &str) -> Option<&OriginalSection> {
        self.sections
            .iter()
            .find(|section| section.marker_id == marker_id)
    }

    /// Contenido propio de los bloques editados, de todos los arreglos.
    pub fn block_contents(&self) -> impl Iterator<Item = &BlockContent> {
        self.arrangements
            .iter()
            .flat_map(|arrangement| arrangement.blocks.iter())
            .filter_map(|block| block.content.as_ref())
    }

    pub fn block_contents_mut(&mut self) -> impl Iterator<Item = &mut BlockContent> {
        self.arrangements
            .iter_mut()
            .flat_map(|arrangement| arrangement.blocks.iter_mut())
            .filter_map(|block| block.content.as_mut())
    }

    /// Todos los clips de audio que guarda la estructura fuera del timeline:
    /// los del original y los de los bloques editados. Quien reescriba rutas o
    /// pistas en bloque tiene que pasar por aquí (y los equivalentes de MIDI,
    /// vídeo y cues), o el original o un bloque quedarían apuntando a ficheros
    /// o pistas que no existen.
    pub fn stored_clips(&self) -> impl Iterator<Item = &Clip> {
        self.original
            .clips
            .iter()
            .chain(self.block_contents().flat_map(|content| content.clips.iter()))
    }

    pub fn stored_clips_mut(&mut self) -> impl Iterator<Item = &mut Clip> {
        let Self {
            original,
            arrangements,
            ..
        } = self;
        original.clips.iter_mut().chain(
            arrangements
                .iter_mut()
                .flat_map(|arrangement| arrangement.blocks.iter_mut())
                .filter_map(|block| block.content.as_mut())
                .flat_map(|content| content.clips.iter_mut()),
        )
    }

    pub fn stored_midi_clips(&self) -> impl Iterator<Item = &MidiClip> {
        self.original
            .midi_clips
            .iter()
            .chain(self.block_contents().flat_map(|content| content.midi_clips.iter()))
    }

    pub fn stored_midi_clips_mut(&mut self) -> impl Iterator<Item = &mut MidiClip> {
        let Self {
            original,
            arrangements,
            ..
        } = self;
        original.midi_clips.iter_mut().chain(
            arrangements
                .iter_mut()
                .flat_map(|arrangement| arrangement.blocks.iter_mut())
                .filter_map(|block| block.content.as_mut())
                .flat_map(|content| content.midi_clips.iter_mut()),
        )
    }

    pub fn stored_video_clips(&self) -> impl Iterator<Item = &VideoClip> {
        self.original
            .video_clips
            .iter()
            .chain(self.block_contents().flat_map(|content| content.video_clips.iter()))
    }

    pub fn stored_video_clips_mut(&mut self) -> impl Iterator<Item = &mut VideoClip> {
        let Self {
            original,
            arrangements,
            ..
        } = self;
        original.video_clips.iter_mut().chain(
            arrangements
                .iter_mut()
                .flat_map(|arrangement| arrangement.blocks.iter_mut())
                .filter_map(|block| block.content.as_mut())
                .flat_map(|content| content.video_clips.iter_mut()),
        )
    }

    pub fn stored_automation_cues_mut(
        &mut self,
    ) -> impl Iterator<Item = &mut crate::automation::AutomationCue> {
        let Self {
            original,
            arrangements,
            ..
        } = self;
        original.automation_cues.iter_mut().chain(
            arrangements
                .iter_mut()
                .flat_map(|arrangement| arrangement.blocks.iter_mut())
                .filter_map(|block| block.content.as_mut())
                .flat_map(|content| content.automation_cues.iter_mut()),
        )
    }

    /// Quita del original y de los bloques editados los clips de las pistas
    /// que ya no existen.
    pub fn retain_tracks(&mut self, keep: impl Fn(&str) -> bool) {
        let original = &mut self.original;
        original.clips.retain(|clip| keep(&clip.track_id));
        original.midi_clips.retain(|clip| keep(&clip.track_id));
        original.video_clips.retain(|clip| keep(&clip.track_id));
        for content in self.block_contents_mut() {
            content.clips.retain(|clip| keep(&clip.track_id));
            content.midi_clips.retain(|clip| keep(&clip.track_id));
            content.video_clips.retain(|clip| keep(&clip.track_id));
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongMaster {
    pub gain: f64,
    /// Song fade in from the region's start, in seconds. 0 = none. Like the
    /// gain, it shapes the tracks only, never the click or the voice guide.
    /// Left out of the file when 0, so a session without fades is written
    /// exactly as before.
    #[serde(default, skip_serializing_if = "is_zero_seconds")]
    pub fade_in_seconds: f64,
    /// Song fade out up to the region's end, in seconds. 0 = none.
    #[serde(default, skip_serializing_if = "is_zero_seconds")]
    pub fade_out_seconds: f64,
    /// EQ de máster de la canción (plan track-eq-2, E10): sobre la mezcla de
    /// pistas que sale por el máster, nunca el click, la guía ni los pads.
    /// Fuera del fichero cuando no hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eq: Option<crate::track_eq::TrackEq>,
}

fn is_zero_seconds(value: &f64) -> bool {
    *value == 0.0
}

impl Default for SongMaster {
    fn default() -> Self {
        Self {
            gain: 1.0,
            fade_in_seconds: 0.0,
            fade_out_seconds: 0.0,
            eq: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Audio,
    Folder,
    /// Sends MIDI to an external device (lighting desks, lyric projection).
    /// Produces no audio, so it is filtered out before the song is handed to
    /// the native engine — unlike [`TrackKind::Folder`], which the engine does
    /// know about for gain/mute folding.
    Midi,
    /// Holds [`VideoClip`]s projected to an external display. Produces no
    /// audio, so like [`TrackKind::Midi`] it never reaches the native engine.
    /// Reuses `muted` (hidden) and `solo` (the only visible video track);
    /// volume, pan and routing do not apply.
    Video,
}

impl TrackKind {
    /// Whether tracks of this kind are handed to the native audio engine.
    /// MIDI and video tracks produce no audio and the engine has no concept of
    /// them; they are played from Rust-side runtimes instead.
    pub fn reaches_audio_engine(self) -> bool {
        matches!(self, TrackKind::Audio | TrackKind::Folder)
    }
}

/// Qué canales de su fuente saca una pista, antes del paneo. Ver
/// [`Track::channel_mode`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChannelMode {
    #[default]
    Stereo,
    /// (L + R) / 2 por los dos lados.
    Mono,
    /// El canal izquierdo por los dos lados, sin compensar ganancia.
    Left,
    /// El canal derecho por los dos lados, sin compensar ganancia.
    Right,
}

impl ChannelMode {
    pub fn is_stereo(&self) -> bool {
        matches!(self, ChannelMode::Stereo)
    }

    /// Nombre en el formato de la sesión y de los comandos (`"left"`…).
    pub fn as_str(self) -> &'static str {
        match self {
            ChannelMode::Stereo => "stereo",
            ChannelMode::Mono => "mono",
            ChannelMode::Left => "left",
            ChannelMode::Right => "right",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "stereo" => Some(ChannelMode::Stereo),
            "mono" => Some(ChannelMode::Mono),
            "left" => Some(ChannelMode::Left),
            "right" => Some(ChannelMode::Right),
            _ => None,
        }
    }
}

/// Las dos claves con que [`Track::channel_mode`] vive en disco.
///
/// - Lectura: manda `channelMode`; si falta, `monoDownmix: true` es `Mono`
///   (sesiones anteriores al modo de canal).
/// - Escritura: `monoDownmix` = modo `Mono`, para que una versión vieja que
///   abra la sesión conserve al menos el mono, y `channelMode` solo si no es
///   estéreo.
mod channel_mode_wire {
    use super::ChannelMode;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Out {
        mono_downmix: bool,
        #[serde(skip_serializing_if = "ChannelMode::is_stereo")]
        channel_mode: ChannelMode,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct In {
        #[serde(default)]
        mono_downmix: bool,
        #[serde(default)]
        channel_mode: Option<ChannelMode>,
    }

    pub fn serialize<S: Serializer>(mode: &ChannelMode, serializer: S) -> Result<S::Ok, S::Error> {
        Out {
            mono_downmix: *mode == ChannelMode::Mono,
            channel_mode: *mode,
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ChannelMode, D::Error> {
        let wire = In::deserialize(deserializer)?;
        Ok(wire.channel_mode.unwrap_or(if wire.mono_downmix {
            ChannelMode::Mono
        } else {
            ChannelMode::Stereo
        }))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub name: String,
    pub kind: TrackKind,
    pub parent_track_id: Option<String>,
    pub volume: f64,
    pub pan: f64,
    pub muted: bool,
    pub solo: bool,
    #[serde(default = "default_true")]
    pub transpose_enabled: bool,
    #[serde(default = "default_audio_to", alias = "outputBusId")]
    pub audio_to: String,
    /// Qué canales de la fuente suenan, como el Utility de Ableton: estéreo,
    /// mono (suma), solo izquierdo o solo derecho (centrados por los dos
    /// lados). Se aplica antes del paneo.
    ///
    /// **No toca el fichero**: es reversible y no hay nada destructivo.
    ///
    /// En disco son dos claves (ver [`channel_mode_wire`]): `monoDownmix`,
    /// que es lo único que entienden las versiones anteriores, y
    /// `channelMode`, omitida en estéreo para que las sesiones sin cambios se
    /// escriban byte a byte igual que antes.
    #[serde(flatten, with = "channel_mode_wire")]
    pub channel_mode: ChannelMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Tracks marked auto_created are removed automatically the moment they
    /// no longer hold any clip. Set when a track is conjured by a drop into
    /// the compact view's song column (one audio file → one auto track).
    /// Tracks the user created explicitly (DAW track header, library drop
    /// with a target_track_id) stay false and survive becoming empty.
    #[serde(default)]
    pub auto_created: bool,
    /// MIDI output port this track sends to, for [`TrackKind::Midi`] tracks.
    /// `None` = fall back to the app-wide output device, which is what a
    /// single-destination setup wants. Set it per track to drive two programs
    /// (say a lighting desk and lyric projection) on different ports at once.
    /// Ignored by every other track kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_port: Option<String>,
    /// Channel (1-16) every message from this track uses unless the individual
    /// event overrides it. The port is the cable; the channel is which of the
    /// 16 addresses inside that cable the message is tagged with.
    #[serde(default = "default_midi_channel")]
    pub midi_channel: u8,
    /// Whether this MIDI track sends at all. This is what a MIDI track has
    /// instead of mute/solo: there is no mix to fold it into, so the only
    /// meaningful state is on or off.
    #[serde(default = "default_true")]
    pub midi_enabled: bool,
    /// Whether a [`TrackKind::Folder`] is collapsed in the arrangement view,
    /// hiding its children. Purely a view state — the engine never reads it,
    /// folding gain/mute happens regardless — but it lives on the track so it
    /// survives closing the session and travels with the .ltpkg/template,
    /// which is what users expect from a folder they collapsed. Meaningless
    /// on non-folder tracks, where it stays false.
    #[serde(default)]
    pub collapsed: bool,
    /// Extra pixels this track's arrangement row gets on top of the global
    /// track height, letting one track stay tall while the rest are collapsed.
    /// Stored as an offset rather than an absolute height so the global height
    /// control still shifts every row by the same amount and the differences
    /// the user set survive it. Like [`Track::collapsed`] this is pure view
    /// state the engine never reads, kept on the track so it survives closing
    /// the session and travels with the .ltpkg/template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_offset: Option<i32>,
    /// Words that make a dropped stem land on this track (or, on a folder,
    /// inside it) when a template organises a drop: "EG", "Guitarra"… Matched
    /// against the file name, see `track_matching`. Empty — the default, and
    /// what sessions saved before this field deserialize to — means the track
    /// never receives stems by name. Left out on save when empty, so a session
    /// without aliases writes exactly as before and older versions, which
    /// ignore unknown fields, open the ones that have them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub match_aliases: Vec<String>,
    /// The song (region) this track was created for, when a template laid out
    /// per-song tracks ("folder per song" / "separate" modes). `None` — the
    /// default — is a track shared by every song. It is what lets a drop into a
    /// song find that song's own tracks while they are still empty, which
    /// deducing ownership from the clips could not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_region_id: Option<String>,
    /// Ecualizador paramétrico de la pista (plan `track-eq`). `None` — lo que
    /// cargan las sesiones anteriores — es una pista que nunca ha tenido EQ:
    /// se omite al guardar, así que esas sesiones se escriben byte a byte
    /// igual. Solo lo procesa el motor en pistas [`TrackKind::Audio`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eq: Option<crate::track_eq::TrackEq>,
    /// Si es la guía de la secuencia (ver [`crate::guide_track`]). `None` —
    /// lo que cargan las sesiones anteriores — la deduce del nombre; el
    /// usuario la fija con `Some(true)` o la descarta con `Some(false)`. Se
    /// omite al guardar si no se tocó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<bool>,
}

pub fn default_audio_to() -> String {
    "master".to_string()
}

pub fn default_midi_channel() -> u8 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: String,
    /// Canción (región) a la que pertenece el clip DENTRO de una ventana de
    /// crossfade, donde la posición es ambigua. Solo en memoria: no se escribe
    /// nunca (`#[serde(skip)]`); lo calcula `crossfade::expand_crossfades` y
    /// lo mantienen las ediciones. Fuera de una ventana vale `None`.
    #[serde(skip)]
    pub owner_region_id: Option<String>,
    pub track_id: String,
    pub file_path: String,
    pub timeline_start_seconds: f64,
    pub source_start_seconds: f64,
    pub duration_seconds: f64,
    pub gain: f64,
    pub fade_in_seconds: Option<f64>,
    pub fade_out_seconds: Option<f64>,
    /// Shape of each fade: the control point of its curve, dragged freely
    /// like Live's fade curve handle. `None` = a straight ramp; left out of
    /// the file then, so sessions without curves are written as before. The
    /// engine applies it in `render/fade_curve.h`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_in_curve: Option<FadeCurve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_out_curve: Option<FadeCurve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Control point of a fade's curve in the fade's own unit square: x runs from
/// the silent edge (0) to where the fade reaches full level (1), y is the gain.
/// The curve is a quadratic Bézier from (0, 0) to (1, 1) through this control
/// point; (0.5, 0.5) is the straight ramp. Kept inside the unit square, which
/// keeps the gain monotonic.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(from = "FadeCurveOnDisk")]
pub struct FadeCurve {
    pub x: f64,
    pub y: f64,
}

/// What a fade curve can look like in a session file. Sessions saved while the
/// curve was a single bend (-1..1, before the free control point) hold a plain
/// number; they must keep opening, so that number is read as the control
/// point on the matching diagonal: up-left for a positive bend (fast), down-
/// right for a negative one (slow), centre for 0.
#[derive(Deserialize)]
#[serde(untagged)]
enum FadeCurveOnDisk {
    Point { x: f64, y: f64 },
    LegacyBend(f64),
}

impl From<FadeCurveOnDisk> for FadeCurve {
    fn from(value: FadeCurveOnDisk) -> Self {
        match value {
            FadeCurveOnDisk::Point { x, y } => FadeCurve { x, y },
            FadeCurveOnDisk::LegacyBend(bend) => {
                let bend = if bend.is_finite() { bend.clamp(-1.0, 1.0) } else { 0.0 };
                FadeCurve {
                    x: 0.5 - bend / 2.0,
                    y: 0.5 + bend / 2.0,
                }
            }
        }
    }
}

impl FadeCurve {
    pub const LINEAR: FadeCurve = FadeCurve { x: 0.5, y: 0.5 };

    /// Inside the unit square, or `None` when it is (nearly) straight or not a
    /// number, so a straight fade is always stored as "no curve".
    pub fn normalized(self) -> Option<FadeCurve> {
        if !self.x.is_finite() || !self.y.is_finite() {
            return None;
        }
        let curve = FadeCurve {
            x: self.x.clamp(0.0, 1.0),
            y: self.y.clamp(0.0, 1.0),
        };
        let straight =
            (curve.x - Self::LINEAR.x).abs() < 1e-4 && (curve.y - Self::LINEAR.y).abs() < 1e-4;
        (!straight).then_some(curve)
    }

    pub fn x_or_linear(curve: Option<FadeCurve>) -> f64 {
        curve.map_or(Self::LINEAR.x, |curve| curve.x)
    }

    pub fn y_or_linear(curve: Option<FadeCurve>) -> f64 {
        curve.map_or(Self::LINEAR.y, |curve| curve.y)
    }
}

/// How a video frame is fitted into the output display when their aspect
/// ratios differ.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum VideoFit {
    /// Whole frame visible, black bars where the ratios differ.
    #[default]
    Contain,
    /// Fill the display, cropping what overflows.
    Cover,
    /// Fill the display, distorting the picture.
    Stretch,
}

impl VideoFit {
    pub fn as_token(self) -> &'static str {
        match self {
            VideoFit::Contain => "contain",
            VideoFit::Cover => "cover",
            VideoFit::Stretch => "stretch",
        }
    }
}

/// A window of a video file placed on a [`TrackKind::Video`] track.
///
/// Same geometry as an audio [`Clip`] — start, trim and length — so moving
/// it with its song, duplicating the song or exporting it needs no
/// conversion. The picture is played by the desktop video output, never by the
/// audio engine; the file's own soundtrack is extracted to a regular audio
/// clip if the user wants it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VideoClip {
    pub id: String,
    pub track_id: String,
    pub file_path: String,
    /// Position on the timeline, in the song's source seconds (the same space
    /// as [`Clip::timeline_start_seconds`], i.e. pre-warp).
    pub timeline_start_seconds: f64,
    /// Offset into the file where the visible window starts (the trim).
    pub source_start_seconds: f64,
    pub duration_seconds: f64,
    #[serde(default)]
    pub fade_in_seconds: Option<f64>,
    #[serde(default)]
    pub fade_out_seconds: Option<f64>,
    /// `None` = use the video output's global fit setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<VideoFit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl VideoClip {
    /// Timeline position of the clip's end.
    pub fn end_seconds(&self) -> f64 {
        self.timeline_start_seconds + self.duration_seconds
    }
}

/// What the analysis of a video file found. Stored in the session library
/// (`library.json`), not in the song document: it describes the file, not how
/// the song uses it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VideoAssetInfo {
    pub duration_seconds: f64,
    pub width: u32,
    pub height: u32,
    /// Frames per second of the container; 0 when unknown (still images).
    pub fps: f64,
    /// Clockwise rotation from the container metadata (0, 90, 180, 270).
    #[serde(default)]
    pub rotation_degrees: u32,
    pub codec: String,
    /// Whether hardware decoding engaged for this codec on this machine.
    #[serde(default)]
    pub hardware_decode: bool,
    pub has_audio: bool,
    /// Longest gap between keyframes found by sampling, in seconds. Long gaps
    /// make seeks and jumps slow; the library warns above two seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyframe_interval_seconds: Option<f64>,
}

/// Keyframe spacing above which jumps into the video can visibly lag.
pub const SLOW_SEEK_KEYFRAME_INTERVAL_SECONDS: f64 = 2.0;

impl VideoAssetInfo {
    pub fn has_slow_seeks(&self) -> bool {
        self.keyframe_interval_seconds
            .is_some_and(|interval| interval > SLOW_SEEK_KEYFRAME_INTERVAL_SECONDS)
    }
}

/// File extensions imported as video.
pub const VIDEO_FILE_EXTENSIONS: &[&str] =
    &["mp4", "m4v", "mov", "mkv", "webm", "avi", "mpg", "mpeg"];

/// Whether `path` names a video file by its extension (case-insensitive).
pub fn is_video_file_path(path: &str) -> bool {
    path.rsplit_once('.')
        .map(|(_, extension)| {
            VIDEO_FILE_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
        .unwrap_or(false)
}

/// Lowest/highest valid value for a MIDI channel as the user sees it (1-16).
/// Stored 1-based to match every hardware label; the wire format's 0-based
/// nibble is produced at send time.
pub const MIN_MIDI_CHANNEL: u8 = 1;
pub const MAX_MIDI_CHANNEL: u8 = 16;
/// MIDI data bytes are 7-bit: note numbers, velocities, controllers and
/// controller values all share this ceiling.
pub const MAX_MIDI_DATA_VALUE: u8 = 127;

/// A bundle of MIDI messages anchored to one point on the timeline.
///
/// This is deliberately *not* a piano roll. LibreTracks is a multitrack
/// player, so the useful unit is "when the playhead reaches this point, fire
/// these messages" — several notes at once with their own velocities, a
/// program change, a controller sweep. Events carry no absolute time of their
/// own; they are all relative to `timeline_start_seconds`, so moving the clip
/// moves its contents with it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MidiClip {
    pub id: String,
    pub track_id: String,
    /// Position on the timeline, in the song's source seconds (the same space
    /// as [`Clip::timeline_start_seconds`], i.e. pre-warp).
    pub timeline_start_seconds: f64,
    /// Free-text label shown on the clip in the timeline.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub events: Vec<MidiEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Fire this long BEFORE the section at `timeline_start_seconds` really
    /// starts (a lyric change that has to be on screen when the singing begins).
    /// See [`crate::lead_time`]. `None` = fire on the anchor, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<crate::lead_time::LeadTime>,
    /// De qué elemento de la biblioteca de cues salió (D7). Editarlo a mano
    /// lo borra: pasa a ser de la persona y reaplicar nunca lo pisa.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<crate::cue_library::CueOrigin>,
}

/// One message (or sweep) inside a [`MidiClip`].
///
/// `at_seconds` is an offset from the clip's start, so the common case — a
/// chord where everything fires together — is several events all at `0.0`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MidiEvent {
    pub id: String,
    /// Offset from the clip start in seconds. `0.0` = fires with the clip.
    #[serde(default)]
    pub at_seconds: f64,
    /// Per-event channel override (1-16). `None` — the normal case — means
    /// "use the track's channel", so a track that talks to one device is
    /// configured in one place. An override exists because "everything on
    /// channel 3, but this one program change goes to 10" is a real lighting
    /// case that would otherwise need a whole extra track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    pub kind: MidiEventKind,
}

/// What a [`MidiEvent`] actually sends.
///
/// Note that `Note` carries a duration rather than being split into a
/// note-on/note-off pair: the pairing is the runtime's job, which keeps the
/// editor to one row per musical intention instead of two.
// `rename_all` renames the VARIANTS; struct-variant FIELDS need
// `rename_all_fields` as well, or `durationSeconds` from the frontend fails to
// deserialize into `duration_seconds`. Same trap the AutomationActionSummary
// enum documents in models/view.rs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "type"
)]
pub enum MidiEventKind {
    /// A note held for `duration_seconds`, then released.
    Note {
        note: u8,
        velocity: u8,
        duration_seconds: f64,
    },
    /// A single controller value.
    ControlChange { controller: u8, value: u8 },
    /// A patch/scene recall — the usual way to drive a lighting desk.
    ProgramChange { program: u8 },
    /// A controller swept from `from_value` to `to_value` over
    /// `duration_seconds`. Interpolated at the transport's tick rate, which is
    /// ample for fades but not sample-accurate.
    ControlCurve {
        controller: u8,
        from_value: u8,
        to_value: u8,
        duration_seconds: f64,
    },
}

impl MidiEvent {
    /// The channel this event actually goes out on: its own override if set,
    /// otherwise the owning track's. Single place the fallback is decided, so
    /// playback, the editor and the timeline can never disagree about it.
    pub fn effective_channel(&self, track_channel: u8) -> u8 {
        self.channel.unwrap_or(track_channel)
    }

    /// How long this event occupies the timeline, measured from `at_seconds`.
    /// Instantaneous messages report `0.0`.
    pub fn duration_seconds(&self) -> f64 {
        match self.kind {
            MidiEventKind::Note {
                duration_seconds, ..
            }
            | MidiEventKind::ControlCurve {
                duration_seconds, ..
            } => duration_seconds.max(0.0),
            MidiEventKind::ControlChange { .. } | MidiEventKind::ProgramChange { .. } => 0.0,
        }
    }
}

impl MidiClip {
    /// The clip's extent: from its start to the end of its longest event. A
    /// clip of instantaneous messages has zero duration, which is intentional —
    /// it renders as a marker rather than a block.
    pub fn duration_seconds(&self) -> f64 {
        self.events
            .iter()
            .map(|event| event.at_seconds.max(0.0) + event.duration_seconds())
            .fold(0.0, f64::max)
    }

    /// Timeline position of the clip's end.
    pub fn end_seconds(&self) -> f64 {
        self.timeline_start_seconds + self.duration_seconds()
    }
}

/// Semantic type of a section marker. Drives the pre-recorded voice-guide clip
/// and the marker's colour/icon in the timeline. `name` remains the free-text
/// label shown to the user; `kind` is the closed vocabulary the voice bank and
/// UI key off. Sessions saved before the voice-guide feature lack this field and
/// deserialize to [`MarkerKind::Custom`] via `#[serde(default)]`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum MarkerKind {
    Intro,
    Verse,
    PreChorus,
    Chorus,
    PostChorus,
    Bridge,
    Breakdown,
    Drop,
    Solo,
    Outro,
    // Extended vocabulary covered by the bundled voice pack (worship/band
    // arrangements). Append new variants at the end — the C++ engine indexes
    // its clip bank by this enum's integer value, so order is part of the ABI.
    Acapella,
    Instrumental,
    Interlude,
    Refrain,
    Tag,
    Vamp,
    Ending,
    Exhortation,
    Rap,
    Turnaround,
    // Dynamic guide cues (worship/band arrangements): short spoken instructions
    // that happen *within* a section rather than marking one — "Build", "All In",
    // "Drums In", "Key Change Up". Unlike sections they are not counted in; they
    // fire as one-shots (chained into a nearby section's lead-in when close, see
    // the voice-guide renderer). Appended after the section kinds — same ABI rule
    // (the C++ clip bank indexes by this integer): append before Custom only.
    AdLib,
    AllIn,
    Bass,
    BigEnding,
    Break,
    Build,
    DrumsIn,
    Drums,
    Guitar,
    Hits,
    Hold,
    KeyChangeDown,
    KeyChangeUp,
    Keys,
    LastTime,
    SlowlyBuild,
    Softly,
    Swell,
    WorshipFreely,
    // Appended after the first cue block — the ABI rule above still applies, so
    // these sit here rather than in alphabetical or category order. `NextSong`
    // is a *section* despite its position among cues; see `category`.
    EaseDown,
    GetReady,
    NextSong,
    // Instrument solos: sections (count-in like any other), appended per the
    // ABI rule. Their clips are the pack's own "Solo" + instrument cue joined
    // (scripts/voice-guide/make-instrument-solo-clips.mjs).
    DrumSolo,
    BassSolo,
    GuitarSolo,
    // Tempo cues: one-shot spoken warnings that the tempo goes up or down. The
    // tempo itself does not change. Appended per the ABI rule.
    TempoUp,
    TempoDown,
    // Spoken count: a cue whose `variant` is the number ("one", "two"...). A
    // guide's bare count-in is one of these per number, each on its beat.
    Count,
    // Spoken cues: Count it (ES "Marcar"), Silence, Loud and Here we go (ES
    // "Empezamos"). One-shots like any other cue; appended per the ABI rule.
    CountIt,
    Silence,
    Loud,
    HereWeGo,
    // Horns (ES "Metales"): an instrument cue like Drums or Keys, appended per
    // the ABI rule.
    Horns,
    /// Anuncio personalizado: un WAV que el usuario metió en la carpeta de
    /// cues, identificado por `Marker::cue_name` (el nombre del archivo). Un
    /// cue como los demás (una vez, sin conteo). Añadido según la regla ABI.
    CustomCue,
    /// User-defined section with no pre-recorded voice clip; the announcement
    /// falls back to silence (or TTS, if added later).
    #[default]
    Custom,
}

/// Whether a [`MarkerKind`] marks a song *section* (Verse, Chorus — announced
/// with a name + rhythmic count-in) or is a dynamic *cue* (Build, All In — a
/// one-shot spoken instruction within a section, no count-in). Derived from the
/// kind, never stored: a kind belongs to exactly one category, so there is no
/// such thing as an invalid combination.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MarkerCategory {
    Section,
    Cue,
}

impl MarkerKind {
    /// The serialized snake_case token (matching the serde representation), used
    /// when sending markers to the audio engine over the command channel.
    pub fn as_token(self) -> &'static str {
        match self {
            MarkerKind::Intro => "intro",
            MarkerKind::Verse => "verse",
            MarkerKind::PreChorus => "pre_chorus",
            MarkerKind::Chorus => "chorus",
            MarkerKind::PostChorus => "post_chorus",
            MarkerKind::Bridge => "bridge",
            MarkerKind::Breakdown => "breakdown",
            MarkerKind::Drop => "drop",
            MarkerKind::Solo => "solo",
            MarkerKind::Outro => "outro",
            MarkerKind::Acapella => "acapella",
            MarkerKind::Instrumental => "instrumental",
            MarkerKind::Interlude => "interlude",
            MarkerKind::Refrain => "refrain",
            MarkerKind::Tag => "tag",
            MarkerKind::Vamp => "vamp",
            MarkerKind::Ending => "ending",
            MarkerKind::Exhortation => "exhortation",
            MarkerKind::Rap => "rap",
            MarkerKind::Turnaround => "turnaround",
            MarkerKind::AdLib => "ad_lib",
            MarkerKind::AllIn => "all_in",
            MarkerKind::Bass => "bass",
            MarkerKind::BigEnding => "big_ending",
            MarkerKind::Break => "break",
            MarkerKind::Build => "build",
            MarkerKind::DrumsIn => "drums_in",
            MarkerKind::Drums => "drums",
            MarkerKind::Guitar => "guitar",
            MarkerKind::Hits => "hits",
            MarkerKind::Hold => "hold",
            MarkerKind::KeyChangeDown => "key_change_down",
            MarkerKind::KeyChangeUp => "key_change_up",
            MarkerKind::Keys => "keys",
            MarkerKind::LastTime => "last_time",
            MarkerKind::SlowlyBuild => "slowly_build",
            MarkerKind::Softly => "softly",
            MarkerKind::Swell => "swell",
            MarkerKind::WorshipFreely => "worship_freely",
            MarkerKind::EaseDown => "ease_down",
            MarkerKind::GetReady => "get_ready",
            MarkerKind::NextSong => "next_song",
            MarkerKind::DrumSolo => "drum_solo",
            MarkerKind::BassSolo => "bass_solo",
            MarkerKind::GuitarSolo => "guitar_solo",
            MarkerKind::TempoUp => "tempo_up",
            MarkerKind::TempoDown => "tempo_down",
            MarkerKind::Count => "count",
            MarkerKind::CountIt => "count_it",
            MarkerKind::Silence => "silence",
            MarkerKind::Loud => "loud",
            MarkerKind::HereWeGo => "here_we_go",
            MarkerKind::Horns => "horns",
            MarkerKind::CustomCue => "custom_cue",
            MarkerKind::Custom => "custom",
        }
    }

    /// Whether this kind is a song section or a dynamic cue. Drives voice-guide
    /// behaviour (sections get a name + count-in; cues are one-shots) and the
    /// UI grouping. Custom counts as a section (it is an untyped section marker).
    pub fn category(self) -> MarkerCategory {
        match self {
            MarkerKind::AdLib
            | MarkerKind::AllIn
            | MarkerKind::Bass
            | MarkerKind::BigEnding
            | MarkerKind::Break
            | MarkerKind::Build
            | MarkerKind::DrumsIn
            | MarkerKind::Drums
            | MarkerKind::Guitar
            | MarkerKind::Hits
            | MarkerKind::Hold
            | MarkerKind::KeyChangeDown
            | MarkerKind::KeyChangeUp
            | MarkerKind::Keys
            | MarkerKind::LastTime
            | MarkerKind::SlowlyBuild
            | MarkerKind::Softly
            | MarkerKind::Swell
            | MarkerKind::WorshipFreely
            | MarkerKind::EaseDown
            | MarkerKind::GetReady
            | MarkerKind::TempoUp
            | MarkerKind::TempoDown
            | MarkerKind::Count
            | MarkerKind::CountIt
            | MarkerKind::Silence
            | MarkerKind::Loud
            | MarkerKind::HereWeGo
            | MarkerKind::Horns
            | MarkerKind::CustomCue => MarkerCategory::Cue,
            // NextSong falls through: it is announced with a count-in like a
            // section, not fired as a one-shot.
            _ => MarkerCategory::Section,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub id: String,
    pub name: String,
    pub start_seconds: f64,
    pub digit: Option<u8>,
    #[serde(default)]
    pub kind: MarkerKind,
    /// Numbered variant of the section (e.g. Verse 2, Chorus 3). `None` is the
    /// unnumbered base section. The voice bank plays `<kind>_<variant>.wav` when
    /// present, falling back to the base `<kind>.wav`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<u8>,
    /// Optional user-chosen colour (CSS string) overriding the kind's default
    /// colour. Mainly for Custom markers, which have no semantic kind colour, but
    /// allowed on any marker. `None` falls back to the kind palette.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Lane the user dragged this marker into, overriding the category its
    /// [`MarkerKind`] implies. `None` — the default, and what every session
    /// saved before this feature deserializes to — means "wherever my kind
    /// belongs", so markers still land in their natural lane out of the box.
    ///
    /// This is the one place category is *stored* rather than derived: it lets a
    /// Chorus be announced as a one-shot cue, or a Build get a count-in, without
    /// changing its kind (and therefore its name, colour and voice clip). Read
    /// it through [`Marker::category`], never directly, so the fallback to the
    /// kind stays in one place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_override: Option<MarkerCategory>,
    /// Anuncio personalizado (`MarkerKind::CustomCue`): el nombre del WAV
    /// (sin extensión) de la carpeta de cues que dice. `None` en cualquier
    /// otra marca, y lo que deserializan las sesiones de antes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue_name: Option<String>,
    /// Plan crossfade: región dueña de la marca cuando está dentro de la
    /// ventana de un crossfade, donde la posición es ambigua (las marcas de la
    /// saliente y de la entrante comparten el mismo tramo). La calcula
    /// `expand_crossfades` desde la forma de fichero y solo la lee la voz guía
    /// y `collapse_crossfades`. Nunca se escribe. `None` = posicional (la
    /// entrante).
    #[serde(skip)]
    pub owner_region_id: Option<String>,
}

impl Marker {
    /// The category that actually governs this marker: the lane the user dragged
    /// it into, or the one its kind implies. Everything that branches on
    /// section-vs-cue (voice-guide count-in, jump targets, ruler lane, ordering)
    /// must go through here rather than calling `kind.category()`, or a dragged
    /// marker behaves like its old category.
    pub fn category(&self) -> MarkerCategory {
        self.category_override
            .unwrap_or_else(|| self.kind.category())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TempoSource {
    #[default]
    Manual,
    AutoImport,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct TempoMetadata {
    #[serde(default)]
    pub source: TempoSource,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub reference_file_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TimeSignatureMarker {
    pub id: String,
    pub start_seconds: f64,
    pub signature: String,
}

pub fn parse_audio_output_route(audio_to: &str, available_channels: usize) -> Vec<usize> {
    let channel_count = available_channels.max(1);
    let normalized = audio_to.trim().to_ascii_lowercase();

    match normalized.as_str() {
        "" | "master" | "main" => return stereo_pair(0, channel_count),
        "monitor" => {
            return if channel_count >= 4 {
                stereo_pair(2, channel_count)
            } else {
                stereo_pair(0, channel_count)
            };
        }
        _ => {}
    }

    if let Some(explicit) = parse_external_output_channels(&normalized, channel_count) {
        return explicit;
    }

    stereo_pair(0, channel_count)
}

fn parse_external_output_channels(
    normalized_audio_to: &str,
    available_channels: usize,
) -> Option<Vec<usize>> {
    let mut value = normalized_audio_to
        .trim_start_matches("ext:")
        .trim_start_matches("hardware:")
        .trim()
        .to_string();
    if let Some(stripped) = value.strip_prefix("out ") {
        value = stripped.trim().to_string();
    }
    if let Some(stripped) = value.strip_prefix("out_") {
        value = stripped.trim().to_string();
    }
    if let Some(stripped) = value.strip_prefix("out") {
        value = stripped.trim().to_string();
    }

    if let Some((start, end)) = value.split_once('-') {
        let start = start.trim().parse::<usize>().ok()?;
        let end = end.trim().parse::<usize>().ok()?;
        if end < start || (!normalized_audio_to.starts_with("ext:") && (start == 0 || end == 0)) {
            return None;
        }

        let mut channels = Vec::new();
        for channel in start..=end {
            let zero_based = if normalized_audio_to.starts_with("ext:") {
                channel
            } else {
                channel - 1
            };
            if zero_based < available_channels {
                channels.push(zero_based);
            }
        }
        return (!channels.is_empty()).then_some(channels);
    }

    let channel = value.parse::<usize>().ok()?;
    if channel == 0 && !normalized_audio_to.starts_with("ext:") {
        return None;
    }
    let zero_based = if normalized_audio_to.starts_with("ext:") {
        channel
    } else {
        channel - 1
    };
    (zero_based < available_channels).then_some(vec![zero_based])
}

fn stereo_pair(start_channel: usize, available_channels: usize) -> Vec<usize> {
    let first = start_channel.min(available_channels.saturating_sub(1));
    let second = (first + 1).min(available_channels.saturating_sub(1));
    if first == second {
        vec![first]
    } else {
        vec![first, second]
    }
}

impl Song {
    /// La estructura (original + arreglos) de cada canción que tenga una.
    /// Quien reescriba clips en todo el `Song` (rutas de audio al importar o
    /// reenlazar, pistas al importar un paquete) tiene que pasar también por
    /// sus `stored_*_mut`: el original y los bloques editados guardan sus
    /// propios clips, y si se quedan atrás, al volver al original o reaplicar
    /// un arreglo el clip apuntaría a un fichero o a una pista que ya no
    /// existen.
    pub fn structures_mut(&mut self) -> impl Iterator<Item = &mut SongStructure> {
        self.regions
            .iter_mut()
            .filter_map(|region| region.structure.as_mut())
    }

    pub fn sorted_markers(&self) -> Vec<&Marker> {
        let mut markers = self.section_markers.iter().collect::<Vec<_>>();
        markers.sort_by(|left, right| {
            left.start_seconds
                .partial_cmp(&right.start_seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        markers
    }

    pub fn marker_by_id(&self, marker_id: &str) -> Option<&Marker> {
        self.section_markers
            .iter()
            .find(|marker| marker.id == marker_id)
    }

    pub fn marker_by_digit(&self, digit: u8) -> Option<&Marker> {
        self.section_markers
            .iter()
            .find(|marker| marker.digit == Some(digit))
    }

    pub fn marker_at(&self, position_seconds: f64) -> Option<Marker> {
        if position_seconds < 0.0 {
            return None;
        }

        self.sorted_markers()
            .into_iter()
            .rev()
            .find(|marker| marker.start_seconds <= position_seconds)
            .cloned()
    }

    pub fn next_marker_after(&self, position_seconds: f64) -> Option<Marker> {
        self.sorted_markers()
            .into_iter()
            .find(|marker| marker.start_seconds > position_seconds)
            .cloned()
    }

    pub fn next_marker_name(&self) -> String {
        format!("Marker {}", self.section_markers.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A session without song fades must be written exactly as before, so the
    // file does not change and an older app reads it untouched; one saved
    // before the fades existed must load with none.
    // Una canción sin estilo de conteo propio se escribe igual que antes (sin
    // el campo) y una sesión vieja carga con `None` = sigue el ajuste global.
    // Los valores viajan en camelCase, como el resto de la sesión.
    #[test]
    fn region_voice_guide_count_style_is_optional_and_camel_case() {
        let style = serde_json::to_value(VoiceGuideCountStyle::HalfThenFull).unwrap();
        assert_eq!(style, serde_json::json!("halfThenFull"));
        assert_eq!(
            serde_json::to_value(VoiceGuideCountStyle::HalfTime).unwrap(),
            serde_json::json!("halfTime")
        );

        let legacy: SongRegion = serde_json::from_value(serde_json::json!({
            "id": "r1", "name": "A", "startSeconds": 0.0, "endSeconds": 10.0
        }))
        .unwrap();
        assert_eq!(legacy.voice_guide_count_style, None);
        let written = serde_json::to_value(&legacy).unwrap();
        assert!(written.get("voiceGuideCountStyle").is_none());

        let with_style = SongRegion {
            voice_guide_count_style: Some(VoiceGuideCountStyle::HalfTime),
            ..legacy
        };
        let json = serde_json::to_value(&with_style).unwrap();
        assert_eq!(json["voiceGuideCountStyle"], "halfTime");
        let back: SongRegion = serde_json::from_value(json).unwrap();
        assert_eq!(back.voice_guide_count_style, Some(VoiceGuideCountStyle::HalfTime));

        assert_eq!(VoiceGuideCountStyle::Full.as_engine_value(), 0);
        assert_eq!(VoiceGuideCountStyle::HalfThenFull.as_engine_value(), 1);
        assert_eq!(VoiceGuideCountStyle::HalfTime.as_engine_value(), 2);
    }

    // A session saved while the fade curve was one number (-1..1) must still
    // open: the number becomes the control point on the matching diagonal.
    #[test]
    fn clip_fade_curves_read_both_the_point_and_the_old_single_bend() {
        let clip = |curve: serde_json::Value| -> Clip {
            serde_json::from_value(serde_json::json!({
                "id": "c", "trackId": "t", "filePath": "a.wav",
                "timelineStartSeconds": 0.0, "sourceStartSeconds": 0.0,
                "durationSeconds": 4.0, "gain": 1.0,
                "fadeInSeconds": 1.0, "fadeOutSeconds": null,
                "fadeInCurve": curve
            }))
            .expect("the clip should load")
        };
        assert_eq!(
            clip(serde_json::json!({"x": 0.2, "y": 0.9})).fade_in_curve,
            Some(FadeCurve { x: 0.2, y: 0.9 })
        );
        assert_eq!(
            clip(serde_json::json!(-0.1)).fade_in_curve,
            Some(FadeCurve { x: 0.55, y: 0.45 })
        );
        assert_eq!(
            clip(serde_json::json!(1.0)).fade_in_curve,
            Some(FadeCurve { x: 0.0, y: 1.0 })
        );
        // Written back, it is always the point.
        let json = serde_json::to_value(clip(serde_json::json!(-0.1))).unwrap();
        assert_eq!(json["fadeInCurve"], serde_json::json!({"x": 0.55, "y": 0.45}));
    }

    #[test]
    fn song_master_fades_are_omitted_when_zero_and_default_when_absent() {
        let plain = serde_json::to_value(SongMaster::default()).unwrap();
        assert_eq!(plain, serde_json::json!({ "gain": 1.0 }));

        let faded = SongMaster {
            fade_in_seconds: 2.0,
            ..SongMaster::default()
        };
        let json = serde_json::to_value(&faded).unwrap();
        assert_eq!(json["fadeInSeconds"], 2.0);
        assert!(json.get("fadeOutSeconds").is_none());

        let legacy: SongMaster = serde_json::from_str(r#"{ "gain": 0.5 }"#).unwrap();
        assert_eq!(legacy.fade_in_seconds, 0.0);
        assert_eq!(legacy.fade_out_seconds, 0.0);
    }

    fn marker(id: &str, start_seconds: f64, digit: Option<u8>) -> Marker {
        Marker { owner_region_id: None,
            id: id.into(),
            name: id.into(),
            start_seconds,
            digit,
            kind: MarkerKind::Custom,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        }
    }

    fn song_with_markers(markers: Vec<Marker>) -> Song {
        Song {
            id: "s".into(),
            title: "S".into(),
            artist: None,
            key: None,
            bpm: 120.0,
            time_signature: "4/4".into(),
            duration_seconds: 100.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions: vec![],
            tracks: vec![],
            clips: vec![],
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: markers,
        }
    }

    // ── parse_audio_output_route ──────────────────────────────────────────

    #[test]
    fn route_master_and_aliases_map_to_the_first_stereo_pair() {
        for route in ["", "master", "main", "MASTER", "  Main  "] {
            assert_eq!(parse_audio_output_route(route, 8), vec![0, 1], "{route:?}");
        }
    }

    #[test]
    fn route_monitor_uses_channels_3_4_when_available() {
        assert_eq!(parse_audio_output_route("monitor", 8), vec![2, 3]);
    }

    #[test]
    fn route_monitor_falls_back_to_main_on_stereo_devices() {
        assert_eq!(parse_audio_output_route("monitor", 2), vec![0, 1]);
    }

    #[test]
    fn route_ext_is_zero_based() {
        assert_eq!(parse_audio_output_route("ext:0", 8), vec![0]);
        assert_eq!(parse_audio_output_route("ext:2-3", 8), vec![2, 3]);
    }

    #[test]
    fn route_hardware_out_is_one_based() {
        // "out 1" addresses the first physical output -> zero-based channel 0.
        assert_eq!(parse_audio_output_route("out 1", 8), vec![0]);
        assert_eq!(parse_audio_output_route("out 3-4", 8), vec![2, 3]);
    }

    #[test]
    fn route_drops_channels_beyond_the_device_channel_count() {
        // ext:6-7 on a 2-channel device yields nothing valid -> master fallback.
        assert_eq!(parse_audio_output_route("ext:6-7", 2), vec![0, 1]);
    }

    #[test]
    fn route_one_based_zero_is_invalid_and_falls_back() {
        // "out 0" is not a valid 1-based channel -> master fallback.
        assert_eq!(parse_audio_output_route("out 0", 8), vec![0, 1]);
    }

    #[test]
    fn route_unparseable_falls_back_to_master() {
        assert_eq!(parse_audio_output_route("garbage", 8), vec![0, 1]);
    }

    #[test]
    fn route_clamps_to_a_single_channel_on_mono_devices() {
        assert_eq!(parse_audio_output_route("master", 1), vec![0]);
    }

    // ── Song marker lookups ───────────────────────────────────────────────

    #[test]
    fn marker_by_id_and_digit_find_the_right_marker() {
        let song = song_with_markers(vec![marker("a", 0.0, Some(1)), marker("b", 10.0, Some(2))]);
        assert_eq!(song.marker_by_id("b").unwrap().start_seconds, 10.0);
        assert!(song.marker_by_id("missing").is_none());
        assert_eq!(song.marker_by_digit(2).unwrap().id, "b");
        assert!(song.marker_by_digit(9).is_none());
    }

    #[test]
    fn next_marker_after_returns_the_first_marker_strictly_ahead() {
        let song = song_with_markers(vec![marker("b", 20.0, None), marker("a", 10.0, None)]);
        // Sorted internally; from 5s the next is "a" at 10s.
        assert_eq!(song.next_marker_after(5.0).unwrap().id, "a");
        // Exactly on a marker is not "after" it.
        assert_eq!(song.next_marker_after(10.0).unwrap().id, "b");
        assert!(song.next_marker_after(20.0).is_none());
    }

    #[test]
    fn marker_at_returns_none_for_negative_positions() {
        let song = song_with_markers(vec![marker("a", 0.0, None)]);
        assert!(song.marker_at(-1.0).is_none());
    }

    #[test]
    fn next_marker_name_counts_existing_markers() {
        let song = song_with_markers(vec![marker("a", 0.0, None)]);
        assert_eq!(song.next_marker_name(), "Marker 1");
    }

    // ── MarkerKind migration ──────────────────────────────────────────────

    #[test]
    fn marker_without_kind_field_deserializes_to_custom() {
        // Sessions saved before the voice-guide feature carry no `kind`. They
        // must keep loading, defaulting to Custom and preserving their name.
        let legacy = r#"{
            "id": "section_intro",
            "name": "Mi sección rara",
            "startSeconds": 4.0,
            "digit": 2
        }"#;
        let marker: Marker = serde_json::from_str(legacy).expect("legacy marker must load");
        assert_eq!(marker.kind, MarkerKind::Custom);
        assert_eq!(marker.name, "Mi sección rara");
        assert_eq!(marker.digit, Some(2));
    }

    #[test]
    fn marker_kind_round_trips_through_json() {
        let marker = Marker { owner_region_id: None,
            id: "section_chorus".into(),
            name: "Coro final".into(),
            start_seconds: 32.0,
            digit: Some(3),
            kind: MarkerKind::Chorus,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        };
        let json = serde_json::to_string(&marker).expect("serialize");
        // Enum serializes snake_case to match the camelCase session schema style.
        assert!(json.contains("\"kind\":\"chorus\""), "got: {json}");
        let back: Marker = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, marker);
    }

    #[test]
    fn pre_chorus_kind_uses_snake_case_token() {
        let marker = Marker { owner_region_id: None,
            id: "m".into(),
            name: "PC".into(),
            start_seconds: 0.0,
            digit: None,
            kind: MarkerKind::PreChorus,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        };
        let json = serde_json::to_string(&marker).expect("serialize");
        assert!(json.contains("\"kind\":\"pre_chorus\""), "got: {json}");
    }

    #[test]
    fn marker_category_falls_back_to_the_kind() {
        let mut marker = marker("m", 0.0, None);
        marker.kind = MarkerKind::Chorus;
        assert_eq!(marker.category(), MarkerCategory::Section);

        marker.kind = MarkerKind::Build;
        assert_eq!(marker.category(), MarkerCategory::Cue);

        // A spoken count is a one-shot on its beat, and its token is what the
        // engine's marker_kind_from_string expects.
        marker.kind = MarkerKind::Count;
        assert_eq!(marker.category(), MarkerCategory::Cue);
        assert_eq!(MarkerKind::Count.as_token(), "count");
    }

    #[test]
    fn stored_category_override_wins_over_the_kind() {
        // Dragging a marker to the other ruler row is what writes this: the
        // kind (and so the spoken word) stays, the announcement style flips.
        let mut marker = marker("m", 0.0, None);
        marker.kind = MarkerKind::Chorus;
        marker.category_override = Some(MarkerCategory::Cue);
        assert_eq!(marker.category(), MarkerCategory::Cue);

        marker.kind = MarkerKind::Build;
        marker.category_override = Some(MarkerCategory::Section);
        assert_eq!(marker.category(), MarkerCategory::Section);
    }

    #[test]
    fn sessions_without_a_category_override_still_load() {
        // Every session saved before draggable lanes lacks the field; it must
        // deserialize to "no override" rather than failing the whole load.
        let legacy = r#"{
            "id": "m1",
            "name": "Coro",
            "startSeconds": 4.0,
            "digit": null,
            "kind": "chorus"
        }"#;
        let marker: Marker = serde_json::from_str(legacy).expect("legacy load");
        assert_eq!(marker.category_override, None);
        assert_eq!(marker.category(), MarkerCategory::Section);
    }

    #[test]
    fn category_override_round_trips_through_json() {
        let mut marker = marker("m", 0.0, None);
        marker.kind = MarkerKind::Chorus;
        marker.category_override = Some(MarkerCategory::Cue);

        let json = serde_json::to_string(&marker).expect("serialize");
        assert!(json.contains("\"categoryOverride\":\"cue\""), "got: {json}");
        let back: Marker = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, marker);
    }
}

#[cfg(test)]
mod video_media_tests {
    use super::*;

    #[test]
    fn video_extensions_are_recognised_case_insensitively() {
        for path in ["a.mp4", "C:/x/B.MOV", "clip.WebM", "old.mpeg", "x.m4v"] {
            assert!(is_video_file_path(path), "{path}");
        }
        for path in ["a.wav", "a.mp3", "mp4", "folder.mp4/file", "a.flac"] {
            assert!(!is_video_file_path(path), "{path}");
        }
    }

    #[test]
    fn long_keyframe_gaps_are_flagged() {
        let mut info = VideoAssetInfo {
            duration_seconds: 60.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            rotation_degrees: 0,
            codec: "h264".into(),
            hardware_decode: true,
            has_audio: false,
            keyframe_interval_seconds: Some(10.0),
        };
        assert!(info.has_slow_seeks());
        info.keyframe_interval_seconds = Some(1.0);
        assert!(!info.has_slow_seeks());
        info.keyframe_interval_seconds = None;
        assert!(!info.has_slow_seeks());
    }
}

#[cfg(test)]
mod channel_mode_tests {
    use super::*;
    use serde_json::{json, Value};

    fn track_json(extra: Value) -> Value {
        let mut base = json!({
            "id": "t1",
            "name": "Pista",
            "kind": "audio",
            "parentTrackId": null,
            "volume": 1.0,
            "pan": 0.0,
            "muted": false,
            "solo": false,
        });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    fn read(extra: Value) -> Track {
        serde_json::from_value(track_json(extra)).unwrap()
    }

    #[test]
    fn stereo_writes_only_the_old_key() {
        let track = read(json!({}));
        assert_eq!(track.channel_mode, ChannelMode::Stereo);
        let written = serde_json::to_value(&track).unwrap();
        assert_eq!(written["monoDownmix"], json!(false));
        assert!(written.get("channelMode").is_none(), "{written}");
    }

    #[test]
    fn old_mono_downmix_reads_as_mono_and_writes_both_keys() {
        let track = read(json!({ "monoDownmix": true }));
        assert_eq!(track.channel_mode, ChannelMode::Mono);
        let written = serde_json::to_value(&track).unwrap();
        assert_eq!(written["monoDownmix"], json!(true));
        assert_eq!(written["channelMode"], json!("mono"));
    }

    #[test]
    fn left_and_right_round_trip() {
        for (mode, name) in [(ChannelMode::Left, "left"), (ChannelMode::Right, "right")] {
            let track = read(json!({ "channelMode": name }));
            assert_eq!(track.channel_mode, mode);
            let written = serde_json::to_value(&track).unwrap();
            assert_eq!(written["channelMode"], json!(name));
            assert_eq!(written["monoDownmix"], json!(false));
            let back: Track = serde_json::from_value(written).unwrap();
            assert_eq!(back.channel_mode, mode);
        }
    }

    #[test]
    fn channel_mode_wins_over_mono_downmix() {
        let track = read(json!({ "monoDownmix": true, "channelMode": "right" }));
        assert_eq!(track.channel_mode, ChannelMode::Right);
        let track = read(json!({ "monoDownmix": true, "channelMode": "stereo" }));
        assert_eq!(track.channel_mode, ChannelMode::Stereo);
    }

    #[test]
    fn parse_and_as_str_agree() {
        for mode in [ChannelMode::Stereo, ChannelMode::Mono, ChannelMode::Left, ChannelMode::Right] {
            assert_eq!(ChannelMode::parse(mode.as_str()), Some(mode));
            assert_eq!(serde_json::to_value(mode).unwrap(), json!(mode.as_str()));
        }
        assert_eq!(ChannelMode::parse("both"), None);
    }
}
