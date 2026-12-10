//! Arranque y parada del socket: solo `127.0.0.1`, nunca `0.0.0.0` (D6).

use std::io;
use std::net::{Ipv4Addr, SocketAddr};

use axum::Router;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub struct RunningServer {
    port: u16,
    shutdown: Option<oneshot::Sender<()>>,
    done: Option<tokio::task::JoinHandle<()>>,
}

fn port_unavailable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
    )
}

/// Prueba los puertos en orden (0 = el que dé el sistema) y sirve `app`.
pub async fn spawn(app: Router, ports: impl IntoIterator<Item = u16>) -> io::Result<RunningServer> {
    let mut last = None;
    for port in ports {
        match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await {
            Ok(listener) => {
                let port = listener.local_addr()?.port();
                let (tx, rx) = oneshot::channel::<()>();
                let done = tokio::spawn(async move {
                    let _ = axum::serve(listener, app)
                        .with_graceful_shutdown(async {
                            let _ = rx.await;
                        })
                        .await;
                });
                return Ok(RunningServer {
                    port,
                    shutdown: Some(tx),
                    done: Some(done),
                });
            }
            Err(error) if port_unavailable(&error) => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no port available")))
}

impl RunningServer {
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Cierra el socket (con tope de espera, para no colgar al apagar).
    pub async fn stop(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(done) = self.done.take() {
            let abort = done.abort_handle();
            if tokio::time::timeout(std::time::Duration::from_secs(2), done)
                .await
                .is_err()
            {
                abort.abort();
            }
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(done) = self.done.take() {
            done.abort();
        }
    }
}
