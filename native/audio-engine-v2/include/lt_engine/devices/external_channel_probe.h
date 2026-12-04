#pragma once

// ---------------------------------------------------------------------------
// external_channel_probe — let the host probe a driver's channel layout
// outside this process.
//
// list_devices() learns how many outputs an ASIO/JACK/CoreAudio device has by
// creating it, which loads the third-party driver DLL into our process. Some
// drivers do not just throw (call_driver_guarded handles that): they end the
// process outright (ExitProcess, abort, __fastfail, heap corruption). No guard
// inside the process survives that. Seen in the field in 1.18: the app closed
// every time Settings or Remote opened, until the user uninstalled the ASIO
// drivers that did not belong to their interface.
//
// The host (the desktop app) installs a probe here that runs the createDevice
// in a throwaway child process. If the driver kills the child, the app keeps
// running and the device is reported as failed. When no probe is installed,
// or it answers NotHandled, list_devices falls back to the in-process guarded
// probe it always had.
//
// JUCE-free so the tests can exercise it without a real driver.
// ---------------------------------------------------------------------------

#include <functional>
#include <string>
#include <vector>

namespace lt {

struct ExternalProbeResult {
    enum class Status {
        // The host did not probe it (no probe installed, or it could not run
        // the child). The caller probes in-process, guarded, as before.
        NotHandled,
        // `channel_names` holds the driver's outputs (may be empty).
        Ok,
        // The driver failed or killed the probe; `error` says how. The device
        // is hidden from the list.
        Failed,
    };
    Status                   status = Status::NotHandled;
    std::vector<std::string> channel_names;
    std::string              error;
};

using ExternalChannelProbe = std::function<ExternalProbeResult(
    const std::string& backend, const std::string& device_name)>;

// Install (or clear, with an empty function) the process-wide probe.
void set_external_channel_probe(ExternalChannelProbe probe);

// Ask the installed probe. NotHandled when none is installed.
ExternalProbeResult run_external_channel_probe(const std::string& backend,
                                               const std::string& device_name);

// Probe ONE device in this process (guarded) without any engine state: what
// the child process runs. JSON:
//   {"ok":true,"names":["Out 1",...]}  or  {"ok":false,"error":"..."}
// Builds without JUCE answer ok:false.
std::string probe_device_channels_json(const std::string& backend,
                                       const std::string& device_name);

// Parse the JSON above (what the host reads back from the child). Malformed
// input yields Failed with the reason, never throws.
ExternalProbeResult parse_probe_json(const std::string& json);

} // namespace lt
