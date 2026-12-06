#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

fn main() {
    // A copy of this exe started to load one ASIO driver (see
    // infra::audio_driver_probe): answer and exit before anything of the app
    // starts (no window, no single-instance check, no crash marker).
    libretracks_desktop_lib::run_probe_child_if_requested();
    if libretracks_desktop_lib::run_speech_worker_if_requested() {
        return;
    }
    libretracks_desktop_lib::run()
}
