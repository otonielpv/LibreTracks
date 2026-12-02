// Compresor y reverb de la tira de canal (`render/track_fx.h`), dentro de
// `lt::TrackEq`.

#include <doctest/doctest.h>

#include <lt_engine/render/track_eq.h>

#include <cmath>
#include <vector>

using namespace lt;

namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr int kRate = 48000;

std::vector<float> sine(std::size_t frames, double amplitude) {
    std::vector<float> out(frames);
    for (std::size_t i = 0; i < frames; ++i)
        out[i] = static_cast<float>(amplitude * std::sin(2.0 * kPi * 440.0 * i / kRate));
    return out;
}

double peak(const std::vector<float>& signal, std::size_t from, std::size_t to) {
    double best = 0.0;
    for (std::size_t i = from; i < to; ++i)
        best = std::max(best, static_cast<double>(std::fabs(signal[i])));
    return best;
}

TrackEqParams bands_off() {
    TrackEqParams params;
    params.enabled = false;
    return params;
}

void run(TrackEq& eq, std::vector<float>& left, std::vector<float>& right) {
    constexpr std::size_t kBlock = 256;
    for (std::size_t offset = 0; offset < left.size(); offset += kBlock) {
        const std::size_t n = std::min(kBlock, left.size() - offset);
        eq.process(left.data() + offset, right.data() + offset, n);
    }
}

} // namespace

TEST_CASE("track fx: con compresor y reverb apagados la pista no se toca") {
    TrackEq eq;
    eq.prepare(kRate);
    eq.set_target(bands_off());
    CHECK(eq.is_transparent());
    auto left = sine(4800, 0.5);
    auto right = left;
    const auto original = left;
    run(eq, left, right);
    CHECK(left == original);
}

TEST_CASE("track fx: el compresor baja una señal fuerte por encima del umbral") {
    TrackEq eq;
    eq.prepare(kRate);
    TrackEqParams params = bands_off();
    params.compressor.enabled = true;
    params.compressor.threshold_db = -20.0f;
    params.compressor.ratio = 4.0f;
    params.compressor.attack_ms = 1.0f;
    eq.set_target(params);
    eq.snap_to_target();
    CHECK_FALSE(eq.is_transparent());

    // 0 dBFS de pico: 20 dB sobre el umbral → ~15 dB de reducción.
    auto left = sine(kRate / 2, 1.0);
    auto right = left;
    run(eq, left, right);
    const double out_peak = peak(left, kRate / 4, kRate / 2);
    CHECK(out_peak < 0.25);
    CHECK(out_peak > 0.1);
    CHECK(eq.compressor_reduction_db() > 10.0);
}

TEST_CASE("track fx: una señal bajo el umbral pasa igual por el compresor") {
    TrackEq eq;
    eq.prepare(kRate);
    TrackEqParams params = bands_off();
    params.compressor.enabled = true;
    params.compressor.threshold_db = -6.0f;
    eq.set_target(params);
    eq.snap_to_target();
    auto left = sine(kRate / 4, 0.05);  // −26 dBFS
    auto right = left;
    run(eq, left, right);
    CHECK(peak(left, kRate / 8, kRate / 4) == doctest::Approx(0.05).epsilon(0.01));
}

TEST_CASE("track fx: la reverb deja cola después de un golpe") {
    TrackEq eq;
    eq.prepare(kRate);
    TrackEqParams params = bands_off();
    params.reverb.enabled = true;
    params.reverb.mix = 0.5f;
    eq.set_target(params);
    eq.snap_to_target();

    std::vector<float> left(kRate, 0.0f);
    left[0] = 1.0f;
    auto right = left;
    run(eq, left, right);
    // Medio segundo después del golpe aún suena, en los dos canales.
    CHECK(peak(left, kRate / 4, kRate / 2) > 1.0e-4);
    CHECK(peak(right, kRate / 4, kRate / 2) > 1.0e-4);
    // Y la señal seca sigue ahí.
    CHECK(left[0] >= 1.0f);
}

TEST_CASE("track fx: apagar la reverb la funde y vuelve a ser transparente") {
    TrackEq eq;
    eq.prepare(kRate);
    TrackEqParams params = bands_off();
    params.reverb.enabled = true;
    eq.set_target(params);
    eq.snap_to_target();
    auto left = sine(kRate / 10, 0.5);
    auto right = left;
    run(eq, left, right);
    params.reverb.enabled = false;
    eq.set_target(params);
    std::vector<float> quiet(kRate / 10, 0.0f);
    auto quiet_r = quiet;
    run(eq, quiet, quiet_r);
    CHECK(eq.is_transparent());
}
