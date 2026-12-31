//! Cross-cutting infrastructure: the desktop `DesktopError` type (`error`), the
//! dedicated application error log + panic hook (`error_log`), the queue that
//! hands its lines to the UI (`diagnostics`), what a native
//! crash leaves behind (`crash_report`), ASIO drivers probed in a child
//! process and the ones that crashed it (`audio_driver_probe`), the persisted
//! application settings model (`settings`), and opt-in timing instrumentation
//! for the waveform request path (`waveform_diag`).

pub mod audio_driver_probe;
pub mod crash_report;
pub mod diagnostics;
pub mod error;
pub mod error_log;
pub mod settings;
pub mod ui_diagnostics;
pub mod ui_text;
pub mod waveform_diag;
