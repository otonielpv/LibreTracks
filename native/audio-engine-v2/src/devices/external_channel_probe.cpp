#include <lt_engine/devices/external_channel_probe.h>

#include <nlohmann/json.hpp>

#include <mutex>

namespace lt {
namespace {

std::mutex&           probe_mutex() { static std::mutex m; return m; }
ExternalChannelProbe& probe_slot()  { static ExternalChannelProbe p; return p; }

} // namespace

void set_external_channel_probe(ExternalChannelProbe probe) {
    std::lock_guard<std::mutex> lk(probe_mutex());
    probe_slot() = std::move(probe);
}

ExternalProbeResult run_external_channel_probe(const std::string& backend,
                                               const std::string& device_name) {
    ExternalChannelProbe probe;
    {
        std::lock_guard<std::mutex> lk(probe_mutex());
        probe = probe_slot();
    }
    if (!probe) return {};
    // The host's probe is our own code, but it crosses an FFI boundary on the
    // way: never let anything unwind out of list_devices.
    try {
        return probe(backend, device_name);
    } catch (const std::exception& e) {
        ExternalProbeResult r;
        r.status = ExternalProbeResult::Status::NotHandled;
        r.error  = e.what();
        return r;
    } catch (...) {
        return {};
    }
}

ExternalProbeResult parse_probe_json(const std::string& json) {
    ExternalProbeResult r;
    r.status = ExternalProbeResult::Status::Failed;
    const auto parsed = nlohmann::json::parse(json, nullptr, /*allow_exceptions=*/false);
    if (parsed.is_discarded() || !parsed.is_object()) {
        r.error = "probe answer is not valid JSON";
        return r;
    }
    const auto ok = parsed.find("ok");
    if (ok == parsed.end() || !ok->is_boolean()) {
        r.error = "probe answer has no \"ok\"";
        return r;
    }
    if (!ok->get<bool>()) {
        const auto err = parsed.find("error");
        r.error = (err != parsed.end() && err->is_string()) ? err->get<std::string>()
                                                            : std::string("probe failed");
        return r;
    }
    const auto names = parsed.find("names");
    if (names != parsed.end() && names->is_array()) {
        for (const auto& n : *names)
            if (n.is_string()) r.channel_names.push_back(n.get<std::string>());
    }
    r.status = ExternalProbeResult::Status::Ok;
    return r;
}

#if !LT_ENGINE_USE_JUCE
// The JUCE build defines it in audio_device_manager.cpp; Oboe, RemoteIO and
// the stub have no third-party drivers to probe.
std::string probe_device_channels_json(const std::string&, const std::string&) {
    return R"({"ok":false,"error":"device probing needs the JUCE backend"})";
}
#endif

} // namespace lt
