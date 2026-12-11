use libretracks_audio::AudioEngineError;
use libretracks_project::ProjectError;

#[derive(Debug, thiserror::Error)]
pub enum DesktopError {
    #[error("transport state is unavailable")]
    StatePoisoned,
    #[error("no song is loaded")]
    NoSongLoaded,
    /// This device is a redundancy backup following its main: local transport
    /// orders are refused (docs/plans/completed/redundancy, decision R5).
    #[error("transport is following the main (redundancy backup)")]
    TransportLockedByRedundancy,
    #[error("audio command failed: {0}")]
    AudioCommand(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("project error: {0}")]
    Project(#[from] ProjectError),
    #[error("audio engine error: {0}")]
    Audio(#[from] AudioEngineError),
    #[error("clip not found: {0}")]
    ClipNotFound(String),
    #[error("cue not found: {0}")]
    CueNotFound(String),
    #[error("track not found: {0}")]
    TrackNotFound(String),
    #[error("region not found: {0}")]
    RegionNotFound(String),
    #[error(
        "region duration change would overlap: {region_id} with {blocking_region_id}"
    )]
    RegionDurationOverlap {
        region_id: String,
        blocking_region_id: String,
    },
    #[error("section not found: {0}")]
    SectionNotFound(String),
    #[error("clip range is invalid")]
    InvalidClipRange,
    #[error("track parent is invalid")]
    InvalidTrackParent,
    #[error("clip split point is invalid")]
    InvalidSplitPoint,
    #[error("song arrangement: {0}")]
    SongStructure(String),
    /// Editar clips o marcas de una canción con arreglo aplicado. La UI lo
    /// reconoce por el texto (`formatTransportError` / `structureGuard`):
    /// no cambiar el formato sin cambiar allí la expresión regular.
    #[error("song structure locked: {region_id} arrangement={arrangement_name}")]
    SongStructureLocked {
        region_id: String,
        arrangement_name: String,
    },
    /// Edición que una sesión de referencia no admite (plan `reference-mode`).
    /// La UI lo reconoce por el texto: no cambiar el formato sin cambiar allí
    /// la expresión regular.
    #[error("reference read only: {what}")]
    ReferenceReadOnly { what: String },
}
