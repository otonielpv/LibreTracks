//! Probing ASIO drivers in a child process, and the list of drivers that
//! crashed it.
//!
//! To know how many outputs an ASIO interface has, the engine has to load its
//! driver. Every installed driver gets loaded when Settings or Remote opens,
//! not only the one the user plays through. Some drivers end the whole process
//! while loading, in ways no try/catch or exception filter survives (field
//! case, 1.18: the app closed every time Settings or Remote opened, with no
//! crash report, until the user uninstalled the ASIO drivers that did not
//! belong to their interface).
//!
//! So on Windows the engine asks us instead (lt-audio-engine-v2's
//! `set_channel_probe`), and we run the load in a copy of this executable
//! started with `--probe-audio-driver <backend> <device>`. If the child dies,
//! the app keeps running and:
//!
//! - the driver goes into `audio-driver-blocklist.json` (next to `logs/`), so
//!   it is not loaded again on the next launch or Settings open;
//! - `logs/errors.log` gets one line naming it;
//! - the engine logs `probe_device FAILED (external)` in `lt_audio_debug.log`
//!   and hides the device from the list;
//! - Settings > Audio lists the blocked drivers, with a button to try again
//!   (`get_blocked_audio_drivers` / `unblock_audio_driver`).
//!
//! A driver that only throws, or does not answer in time, is reported for this
//! session but not blocked: that is not proof it takes the process down.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Argument that turns this executable into the probe child.
pub const PROBE_ARG: &str = "--probe-audio-driver";
/// Argument that turns this executable into the child that shows an ASIO
/// driver's settings window (see the engine's driver_control_panel.h).
pub const PANEL_ARG: &str = "--audio-driver-panel";
/// The sound is off while the window is open, so a child that never notices it
/// was closed must not keep it off for good.
#[cfg_attr(not(windows), allow(dead_code))]
const PANEL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const BLOCKLIST_FILE: &str = "audio-driver-blocklist.json";
/// Some ASIO drivers take several seconds to load (they touch the hardware).
#[cfg_attr(not(windows), allow(dead_code))]
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockedAudioDriver {
    pub backend: String,
    pub device_name: String,
    /// Why, in the words that went to errors.log (exit code included).
    pub reason: String,
    /// Unix milliseconds.
    pub blocked_at: u64,
    /// App version that blocked it: a later version may deserve a retry.
    pub app_version: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct BlocklistFile {
    #[serde(default)]
    drivers: Vec<BlockedAudioDriver>,
}

static BLOCKLIST_PATH: OnceLock<PathBuf> = OnceLock::new();
/// Serializes read-modify-write of the blocklist file.
static BLOCKLIST_LOCK: Mutex<()> = Mutex::new(());

// ---------------------------------------------------------------------------
// Child side
// ---------------------------------------------------------------------------

/// Call first thing in `main`. When this process is a probe child it probes,
/// prints the JSON answer on stdout and exits without starting the app.
pub fn run_probe_child_if_requested() {
    let args: Vec<String> = std::env::args().collect();
    let answer = match (args.get(1).map(String::as_str), args.get(2), args.get(3)) {
        (Some(PROBE_ARG), Some(backend), Some(device)) => {
            lt_audio_engine_v2::probe_device_channels(backend, device)
        }
        (Some(PROBE_ARG), ..) => {
            r#"{"ok":false,"error":"usage: --probe-audio-driver <backend> <device>"}"#.to_string()
        }
        (Some(PANEL_ARG), Some(device), _) => lt_audio_engine_v2::show_driver_control_panel(device),
        (Some(PANEL_ARG), ..) => {
            r#"{"ok":false,"error":"usage: --audio-driver-panel <device>"}"#.to_string()
        }
        _ => return,
    };
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(answer.as_bytes());
    let _ = stdout.flush();
    std::process::exit(0);
}

// ---------------------------------------------------------------------------
// Blocklist
// ---------------------------------------------------------------------------

fn same_driver(entry: &BlockedAudioDriver, backend: &str, device_name: &str) -> bool {
    entry.backend == backend && entry.device_name == device_name
}

fn read_blocklist(path: &Path) -> BlocklistFile {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_blocklist(path: &Path, list: &BlocklistFile) -> Result<(), String> {
    let text = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, text).map_err(|e| e.to_string())
}

fn blocked_in(path: &Path) -> Vec<BlockedAudioDriver> {
    let _guard = BLOCKLIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    read_blocklist(path).drivers
}

fn block_in(path: &Path, entry: BlockedAudioDriver) -> Result<(), String> {
    let _guard = BLOCKLIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = read_blocklist(path);
    list.drivers
        .retain(|e| !same_driver(e, &entry.backend, &entry.device_name));
    list.drivers.push(entry);
    write_blocklist(path, &list)
}

fn unblock_in(path: &Path, backend: &str, device_name: &str) -> Result<bool, String> {
    let _guard = BLOCKLIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = read_blocklist(path);
    let before = list.drivers.len();
    list.drivers.retain(|e| !same_driver(e, backend, device_name));
    if list.drivers.len() == before {
        return Ok(false);
    }
    write_blocklist(path, &list).map(|_| true)
}

/// Drivers currently blocked. Empty when the probe was never installed.
pub fn blocked_drivers() -> Vec<BlockedAudioDriver> {
    BLOCKLIST_PATH.get().map(|p| blocked_in(p)).unwrap_or_default()
}

/// Remove a driver from the blocklist so the next forced device scan probes
/// it again (in the child, so a crash just blocks it again).
pub fn unblock_driver(backend: &str, device_name: &str) -> Result<bool, String> {
    let Some(path) = BLOCKLIST_PATH.get() else {
        return Ok(false);
    };
    let removed = unblock_in(path, backend, device_name)?;
    if removed {
        crate::infra::error_log::write_error(&format!(
            "[audio-driver] {backend} \"{device_name}\" desbloqueado por el usuario; se volverá a probar"
        ));
    }
    Ok(removed)
}

// ---------------------------------------------------------------------------
// Parent side
// ---------------------------------------------------------------------------

/// What happened to one probe child.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
enum ChildOutcome {
    /// Exited 0 and printed an answer (ok:true or ok:false).
    Answered(String),
    /// Died: non-zero exit, or exit 0 with nothing parseable on stdout.
    Crashed(String),
    TimedOut,
}

#[cfg_attr(not(windows), allow(dead_code))]
fn classify_child(exit_code: Option<i32>, stdout: &str) -> ChildOutcome {
    let parses = serde_json::from_str::<serde_json::Value>(stdout)
        .ok()
        .is_some_and(|v| v.get("ok").and_then(|ok| ok.as_bool()).is_some());
    match exit_code {
        Some(0) if parses => ChildOutcome::Answered(stdout.to_string()),
        Some(0) => ChildOutcome::Crashed("salió sin responder".to_string()),
        // Windows exit codes of a crash are NTSTATUS values: show them as hex
        // (0xC0000005 access violation, 0xC0000409 fast fail / abort...).
        Some(code) => ChildOutcome::Crashed(format!(
            "cerró el proceso de sondeo (código 0x{:08X})",
            code as u32
        )),
        None => ChildOutcome::Crashed("cerró el proceso de sondeo (sin código de salida)".into()),
    }
}

fn failed_json(error: &str) -> String {
    serde_json::json!({ "ok": false, "error": error }).to_string()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(windows)]
fn run_child(backend: &str, device_name: &str) -> Result<ChildOutcome, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = std::process::Command::new(exe);
    command.arg(PROBE_ARG).arg(backend).arg(device_name);
    wait_probe_child(command, PROBE_TIMEOUT)
}

/// Start `command`, read its stdout and classify how it ended. Separate from
/// `run_child` so the tests can feed it real processes that crash or hang.
#[cfg(windows)]
fn wait_probe_child(
    mut command: std::process::Command,
    timeout: Duration,
) -> Result<ChildOutcome, String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;

    // Drain stdout on its own thread: a 64-channel interface's names
    // (ASIO4ALL with Voicemeeter: ~3 KB) can outgrow the pipe buffer and the
    // child would block writing them.
    let mut stdout = child.stdout.take().ok_or("no stdout pipe")?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });

    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => break None,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader.join();
        return Ok(ChildOutcome::TimedOut);
    };
    let text = reader.join().unwrap_or_default();
    Ok(classify_child(status.code(), text.trim()))
}

/// Show the driver's settings window and wait until the user closes it.
#[cfg(windows)]
pub fn show_control_panel(device_name: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = std::process::Command::new(exe);
    command.arg(PANEL_ARG).arg(device_name);
    panel_result(wait_probe_child(command, PANEL_TIMEOUT)?)
}

#[cfg(not(windows))]
pub fn show_control_panel(_device_name: &str) -> Result<(), String> {
    Err("los drivers ASIO solo existen en Windows".into())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn panel_result(outcome: ChildOutcome) -> Result<(), String> {
    match outcome {
        ChildOutcome::Answered(json) => {
            let answer: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
            if answer["ok"] == true {
                Ok(())
            } else {
                Err(answer["error"].as_str().unwrap_or("sin detalle").to_string())
            }
        }
        // Not blocklisted: the driver loads fine to play, only its window fails.
        ChildOutcome::Crashed(reason) => Err(reason),
        ChildOutcome::TimedOut => Ok(()),
    }
}

#[cfg(windows)]
fn probe(blocklist: &Path, backend: &str, device_name: &str) -> lt_audio_engine_v2::ChannelProbeAnswer {
    use crate::infra::error_log::write_error;
    use lt_audio_engine_v2::ChannelProbeAnswer;

    if let Some(entry) = blocked_in(blocklist)
        .into_iter()
        .find(|e| same_driver(e, backend, device_name))
    {
        // No errors.log line here: it was written when it was blocked, and
        // this runs on every Settings open.
        return ChannelProbeAnswer::Json(failed_json(&format!(
            "bloqueado en {BLOCKLIST_FILE}: {}",
            entry.reason
        )));
    }

    match run_child(backend, device_name) {
        Ok(ChildOutcome::Answered(json)) => {
            if json.contains("\"ok\":false") {
                write_error(&format!(
                    "[audio-driver] {backend} \"{device_name}\" falló al sondearlo: {json} (no se bloquea)"
                ));
            }
            ChannelProbeAnswer::Json(json)
        }
        Ok(ChildOutcome::Crashed(reason)) => {
            let entry = BlockedAudioDriver {
                backend: backend.to_string(),
                device_name: device_name.to_string(),
                reason: reason.clone(),
                blocked_at: now_ms(),
                app_version: env!("CARGO_PKG_VERSION").to_string(),
            };
            let saved = block_in(blocklist, entry);
            write_error(&format!(
                "[audio-driver] {backend} \"{device_name}\" {reason}. Bloqueado y oculto de la lista \
                 para que no cierre LibreTracks{}. Se puede volver a probar en Configuración > Audio.",
                match &saved {
                    Ok(()) => format!(" (guardado en {})", blocklist.display()),
                    Err(e) => format!(" (no se pudo guardar el bloqueo: {e})"),
                }
            ));
            ChannelProbeAnswer::Json(failed_json(&reason))
        }
        Ok(ChildOutcome::TimedOut) => {
            let reason = format!("no respondió en {} s", PROBE_TIMEOUT.as_secs());
            write_error(&format!(
                "[audio-driver] {backend} \"{device_name}\" {reason}; oculto en esta sesión (no se bloquea)"
            ));
            ChannelProbeAnswer::Json(failed_json(&reason))
        }
        Err(spawn_error) => {
            // Could not start the child (antivirus, missing exe...). Probing
            // in-process is what every version before this one did.
            write_error(&format!(
                "[audio-driver] no se pudo lanzar el proceso de sondeo para {backend} \"{device_name}\": \
                 {spawn_error}; se sondea dentro de la app"
            ));
            ChannelProbeAnswer::NotHandled
        }
    }
}

/// Windows: install the child-process probe. Elsewhere only the blocklist
/// path is set (empty list), so the commands answer consistently.
pub fn install(app_data_dir: &Path) {
    let path = app_data_dir.join(BLOCKLIST_FILE);
    let _ = BLOCKLIST_PATH.set(path.clone());
    #[cfg(windows)]
    {
        let blocked = blocked_in(&path);
        if !blocked.is_empty() {
            let names: Vec<String> = blocked
                .iter()
                .map(|e| format!("{} \"{}\"", e.backend, e.device_name))
                .collect();
            eprintln!("[audio-driver] blocked drivers: {}", names.join(", "));
        }
        lt_audio_engine_v2::set_channel_probe(Some(Box::new(move |backend, device_name| {
            probe(&path, backend, device_name)
        })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> BlockedAudioDriver {
        BlockedAudioDriver {
            backend: "ASIO".into(),
            device_name: name.into(),
            reason: "cerró el proceso de sondeo (código 0xC0000409)".into(),
            blocked_at: 1,
            app_version: "1.18.1".into(),
        }
    }

    #[test]
    fn a_child_that_answers_is_not_a_crash_even_when_the_driver_failed() {
        let ok = r#"{"ok":true,"names":["Out 1","Out 2"]}"#;
        assert_eq!(classify_child(Some(0), ok), ChildOutcome::Answered(ok.into()));
        let failed = r#"{"ok":false,"error":"C++ exception (std::exception)"}"#;
        assert_eq!(classify_child(Some(0), failed), ChildOutcome::Answered(failed.into()));
    }

    #[test]
    fn a_child_that_dies_is_a_crash_with_its_ntstatus_in_hex() {
        // 0xC0000409 as Windows reports it through ExitStatus::code().
        let code = 0xC000_0409u32 as i32;
        assert_eq!(
            classify_child(Some(code), ""),
            ChildOutcome::Crashed("cerró el proceso de sondeo (código 0xC0000409)".into())
        );
        // ExitProcess(0) from inside the driver: exit 0 but no answer.
        assert_eq!(
            classify_child(Some(0), ""),
            ChildOutcome::Crashed("salió sin responder".into())
        );
        assert!(matches!(classify_child(Some(0), "{\"names\":[]}"), ChildOutcome::Crashed(_)));
        assert!(matches!(classify_child(None, ""), ChildOutcome::Crashed(_)));
    }

    #[test]
    fn panel_outcome_carries_the_drivers_error() {
        assert_eq!(panel_result(ChildOutcome::Answered(r#"{"ok":true}"#.into())), Ok(()));
        assert_eq!(
            panel_result(ChildOutcome::Answered(r#"{"ok":false,"error":"no panel"}"#.into())),
            Err("no panel".into())
        );
        assert_eq!(
            panel_result(ChildOutcome::Crashed("cayó".into())),
            Err("cayó".into())
        );
        // Left open too long: the child was closed, the changes still count.
        assert_eq!(panel_result(ChildOutcome::TimedOut), Ok(()));
    }

    #[test]
    fn blocklist_survives_a_restart_and_unblocks_one_driver() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(BLOCKLIST_FILE);
        assert!(blocked_in(&path).is_empty());

        block_in(&path, entry("Bad Driver")).unwrap();
        block_in(&path, entry("Other Driver")).unwrap();
        // Blocking again replaces, it does not duplicate.
        block_in(&path, entry("Bad Driver")).unwrap();

        // A fresh read from disk, as on the next launch.
        let names: Vec<String> = blocked_in(&path).into_iter().map(|e| e.device_name).collect();
        assert_eq!(names, vec!["Other Driver", "Bad Driver"]);

        assert!(unblock_in(&path, "ASIO", "Bad Driver").unwrap());
        assert!(!unblock_in(&path, "ASIO", "Bad Driver").unwrap());
        let names: Vec<String> = blocked_in(&path).into_iter().map(|e| e.device_name).collect();
        assert_eq!(names, vec!["Other Driver"]);
    }

    #[test]
    fn a_corrupt_blocklist_reads_as_empty_instead_of_failing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(BLOCKLIST_FILE);
        std::fs::write(&path, "not json").unwrap();
        assert!(blocked_in(&path).is_empty());
        block_in(&path, entry("Bad Driver")).unwrap();
        assert_eq!(blocked_in(&path).len(), 1);
    }

    /// Real processes through the same wait/classify path the probe uses.
    #[cfg(windows)]
    fn cmd(script: &str) -> std::process::Command {
        use std::os::windows::process::CommandExt;
        // raw_arg: cmd parses its own command line; Rust's quoting breaks it.
        let mut command = std::process::Command::new("cmd");
        command.arg("/C").raw_arg(script);
        command
    }

    #[cfg(windows)]
    #[test]
    fn a_real_child_that_answers_is_read_back() {
        let outcome =
            wait_probe_child(cmd(r#"echo {"ok":true,"names":["Out 1"]}"#), Duration::from_secs(10))
                .unwrap();
        assert_eq!(outcome, ChildOutcome::Answered(r#"{"ok":true,"names":["Out 1"]}"#.into()));
    }

    #[cfg(windows)]
    #[test]
    fn a_real_child_that_dies_with_fast_fail_is_a_crash() {
        // Exit code 0xC0000409, what a driver's abort/__fastfail leaves.
        let outcome = wait_probe_child(cmd("exit -1073740791"), Duration::from_secs(10)).unwrap();
        assert_eq!(
            outcome,
            ChildOutcome::Crashed("cerró el proceso de sondeo (código 0xC0000409)".into())
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_real_child_that_hangs_is_killed_at_the_timeout() {
        // An endless cmd loop: no console or network needed, unlike ping/timeout.
        let started = std::time::Instant::now();
        let outcome =
            wait_probe_child(cmd("for /L %i in (1,0,2) do @rem"), Duration::from_millis(500)).unwrap();
        assert_eq!(outcome, ChildOutcome::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(windows)]
    #[test]
    fn a_child_that_cannot_start_is_an_error_not_a_crash() {
        let command = std::process::Command::new("C:/does/not/exist/probe.exe");
        assert!(wait_probe_child(command, Duration::from_secs(1)).is_err());
    }
}
