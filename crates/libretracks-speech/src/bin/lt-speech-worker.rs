//! The compatible speech worker: whisper.cpp built without AVX (see
//! Cargo.toml), started by the app on CPUs that cannot run the fast build it
//! carries inside. Speaks `libretracks_speech::protocol` on stdin/stdout.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    libretracks_speech::protocol::run_worker();
}
