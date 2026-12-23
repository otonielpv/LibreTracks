//! Envoltura común de los comandos de la interfaz (Google Play, dic 2026).
//!
//! En Android los comandos llegan por un hilo de JavaScript, no por el
//! principal. Eso trae dos fallos que aquí se cortan para todos a la vez:
//!
//! * **Pánico**: cruzaba la frontera JNI y mataba la app (SIGABRT). El puente de
//!   wry ya no aborta, pero el comando se quedaba sin respuesta y la interfaz
//!   esperando para siempre. Ahora se rechaza y `errors.log` dice cuál fue.
//! * **Arranque**: la interfaz puede pedir algo antes de que `setup` registre el
//!   estado que ese comando usa, y `app.state()` entra en pánico. En Android el
//!   comando espera a [`mark_startup_ready`]. En las demás plataformas los
//!   comandos comparten hilo con `setup`: no hay carrera, y esperar bloquearía.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use tauri::ipc::Invoke;

/// Tope de la espera: si `setup` no llega, mejor un error que un bloqueo.
#[cfg(target_os = "android")]
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Aviso de un solo uso: cerrado hasta `open`, abierto para siempre después.
struct Latch {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Latch {
    const fn new() -> Self {
        Self {
            open: Mutex::new(false),
            changed: Condvar::new(),
        }
    }

    fn open(&self) {
        *self.open.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.changed.notify_all();
    }

    /// `true` si está abierto (o se abre antes de `timeout`).
    #[cfg_attr(not(any(test, target_os = "android")), allow(dead_code))]
    fn wait(&self, timeout: Duration) -> bool {
        let open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let (open, _) = self
            .changed
            .wait_timeout_while(open, timeout, |open| !*open)
            .unwrap_or_else(|e| e.into_inner());
        *open
    }
}

static STARTUP: Latch = Latch::new();

/// `setup` ya registró el estado que usan los comandos.
pub fn mark_startup_ready() {
    STARTUP.open();
}

/// Ejecuta `work`; si entra en pánico devuelve el mensaje para quien llamó.
/// El detalle (sitio y traza) lo escribe el hook de pánico en `errors.log`.
fn catch_panic<T>(command: &str, work: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|payload| {
        let detail = payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_string());
        crate::infra::error_log::log_command_err(
            command,
            format!("internal error in {command}: {detail}"),
        )
    })
}

pub fn run<R: tauri::Runtime>(
    command: &str,
    invoke: Invoke<R>,
    inner: &impl Fn(Invoke<R>) -> bool,
) -> bool {
    #[cfg(target_os = "android")]
    if !STARTUP.wait(STARTUP_TIMEOUT) {
        crate::infra::error_log::log_command_err(command, "startup did not finish in time");
    }
    let resolver = invoke.resolver.clone();
    match catch_panic(command, || inner(invoke)) {
        Ok(handled) => handled,
        Err(message) => {
            resolver.reject(message);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panicking_command_becomes_an_error_that_names_it() {
        let error = catch_panic("save_project", || -> bool { panic!("state() before manage") })
            .unwrap_err();
        assert!(error.contains("save_project"), "{error}");
        assert!(error.contains("state() before manage"), "{error}");
        assert_eq!(catch_panic("ok", || 7), Ok(7));
    }

    #[test]
    fn a_command_waits_until_startup_is_ready() {
        let latch = Latch::new();
        assert!(!latch.wait(Duration::from_millis(5)), "sigue cerrado");
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| latch.wait(Duration::from_secs(10)));
            latch.open();
            assert!(waiting.join().unwrap());
        });
        assert!(latch.wait(Duration::ZERO), "abierto ya no espera");
    }
}
