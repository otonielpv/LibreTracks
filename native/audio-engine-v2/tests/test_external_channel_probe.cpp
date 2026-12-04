#include <doctest/doctest.h>

#include <lt_engine/devices/external_channel_probe.h>

#include <stdexcept>
#include <string>

using namespace lt;
using Status = ExternalProbeResult::Status;

// The host runs the driver load in a child process and answers with this
// JSON. Whatever it sends back, list_devices must get a clean verdict.

TEST_CASE("external probe: none installed means the engine probes in-process") {
    set_external_channel_probe({});
    CHECK(run_external_channel_probe("ASIO", "Any").status == Status::NotHandled);
}

TEST_CASE("external probe: the host receives the backend and device name") {
    std::string seen;
    set_external_channel_probe([&](const std::string& backend, const std::string& name) {
        seen = backend + "/" + name;
        return parse_probe_json(R"({"ok":true,"names":["Out 1","Out 2"]})");
    });
    const auto r = run_external_channel_probe("ASIO", "Focusrite USB ASIO");
    set_external_channel_probe({});
    CHECK(seen == "ASIO/Focusrite USB ASIO");
    REQUIRE(r.status == Status::Ok);
    CHECK(r.channel_names == std::vector<std::string>{"Out 1", "Out 2"});
}

TEST_CASE("external probe: a host probe that throws falls back to in-process") {
    set_external_channel_probe([](const std::string&, const std::string&) -> ExternalProbeResult {
        throw std::runtime_error("boom");
    });
    const auto r = run_external_channel_probe("ASIO", "X");
    set_external_channel_probe({});
    CHECK(r.status == Status::NotHandled);
}

TEST_CASE("probe json: a driver that crashed the child is a failure with its reason") {
    const auto r = parse_probe_json(
        R"j({"ok":false,"error":"probe process closed (code 0xC0000409)"})j");
    CHECK(r.status == Status::Failed);
    CHECK(r.error.find("0xC0000409") != std::string::npos);
}

TEST_CASE("probe json: garbage or a truncated answer is a failure, never a throw") {
    CHECK(parse_probe_json("").status == Status::Failed);
    CHECK(parse_probe_json("not json").status == Status::Failed);
    CHECK(parse_probe_json(R"({"ok":true,"names":["Out 1")").status == Status::Failed);
    CHECK(parse_probe_json(R"({"names":[]})").status == Status::Failed);
    CHECK(parse_probe_json("[]").status == Status::Failed);
}

TEST_CASE("probe json: ok with no outputs is still ok (empty layout)") {
    const auto r = parse_probe_json(R"({"ok":true,"names":[]})");
    CHECK(r.status == Status::Ok);
    CHECK(r.channel_names.empty());
}
