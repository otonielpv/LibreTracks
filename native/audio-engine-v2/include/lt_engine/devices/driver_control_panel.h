#pragma once

// ---------------------------------------------------------------------------
// driver_control_panel — open an ASIO driver's own settings window.
//
// ASIO4ALL and similar drivers only expose the outputs switched on in that
// window, and keep the choice per host program, so without it a user who had
// "interface + laptop jack" working in another DAW cannot get it here.
//
// Runs in a throwaway child process (`--audio-driver-panel`), never in the app:
//   - the window belongs to the thread that loaded the driver and needs a
//     message loop there, which the app's worker threads do not have;
//   - some drivers block until the window is closed;
//   - a driver that crashes only takes the child down.
// The child is a copy of the app's exe, so the driver sees the same program
// name and the choice applies to the app.
// ---------------------------------------------------------------------------

#include <string>

namespace lt {

// Loads the driver, shows its window and returns once it has been closed (or
// right away when the driver hands over to a separate program). JSON:
//   {"ok":true}  or  {"ok":false,"error":"..."}
// Builds without ASIO answer ok:false.
std::string show_driver_control_panel_json(const std::string& device_name);

} // namespace lt
