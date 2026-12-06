#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

fn main() {
    if libretracks_desktop_lib::run_speech_worker_if_requested() {
        return;
    }
    libretracks_desktop_lib::run()
}
