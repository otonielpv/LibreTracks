#include <lt_engine/render/track_fx.h>

#include <algorithm>
#include <cmath>
#include <cstring>

namespace lt {

namespace {

constexpr double kKneeDb = 6.0;
constexpr double kFadeSeconds = 0.010;

double db_to_gain(double db) noexcept {
    return std::pow(10.0, db / 20.0);
}

// Coeficiente de un suavizado de un polo que recorre ~63 % en `ms`.
double smoothing_coefficient(double ms, double sample_rate) noexcept {
    const double samples = std::max(1.0, ms * 0.001 * sample_rate);
    return std::exp(-1.0 / samples);
}

// Reducción estática (dB, >= 0) para un nivel de entrada, con rodilla suave.
double static_reduction_db(double level_db, double threshold_db, double ratio) noexcept {
    const double over = level_db - threshold_db;
    const double slope = 1.0 - 1.0 / ratio;
    if (over <= -kKneeDb / 2.0)
        return 0.0;
    if (over >= kKneeDb / 2.0)
        return over * slope;
    const double x = over + kKneeDb / 2.0;
    return slope * x * x / (2.0 * kKneeDb);
}

void step_mix(double& mix, double target, double step) noexcept {
    if (mix < target)
        mix = std::min(target, mix + step);
    else if (mix > target)
        mix = std::max(target, mix - step);
}

// Afinaciones de Freeverb a 44,1 kHz (muestras).
constexpr std::array<std::size_t, TrackReverb::kCombs> kCombTuning = {
    1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617};
constexpr std::array<std::size_t, TrackReverb::kAllpasses> kAllpassTuning = {556, 441, 341, 225};
constexpr std::size_t kStereoSpread = 23;
// La memoria se reserva para 96 kHz; por encima se usan las mismas longitudes.
constexpr double kMaxScaledRate = 96000.0;
constexpr float kInputGain = 0.015f;
constexpr float kWetScale = 3.0f;

std::size_t scaled(std::size_t tuning, double sample_rate) noexcept {
    const double rate = std::min(sample_rate, kMaxScaledRate);
    return std::max<std::size_t>(1, static_cast<std::size_t>(std::lround(tuning * rate / 44100.0)));
}

std::size_t memory_needed(double sample_rate) noexcept {
    std::size_t total = 0;
    for (std::size_t channel = 0; channel < 2; ++channel) {
        const std::size_t spread = channel == 0 ? 0 : kStereoSpread;
        for (auto tuning : kCombTuning)
            total += scaled(tuning + spread, sample_rate);
        for (auto tuning : kAllpassTuning)
            total += scaled(tuning + spread, sample_rate);
    }
    return total;
}

} // namespace

// ---------------------------------------------------------------- compresor

void TrackCompressor::prepare(double sample_rate) noexcept {
    sample_rate_ = sample_rate > 0.0 ? sample_rate : 48000.0;
    mix_step_ = 1.0 / std::max(1.0, sample_rate_ * kFadeSeconds);
    params_ = TrackCompressorParams{};
    mix_ = 0.0;
    mix_target_ = 0.0;
    reduction_db_ = 0.0;
    update_coefficients();
}

void TrackCompressor::update_coefficients() noexcept {
    attack_coef_ = smoothing_coefficient(params_.attack_ms, sample_rate_);
    release_coef_ = smoothing_coefficient(params_.release_ms, sample_rate_);
    makeup_ = db_to_gain(params_.makeup_db);
}

void TrackCompressor::set_target(const TrackCompressorParams& params) noexcept {
    if (params == params_)
        return;
    params_ = params;
    mix_target_ = params.enabled ? 1.0 : 0.0;
    update_coefficients();
}

void TrackCompressor::snap_to_target() noexcept {
    mix_ = mix_target_;
}

void TrackCompressor::reset() noexcept {
    reduction_db_ = 0.0;
}

void TrackCompressor::process(float* left, float* right, std::size_t frames) noexcept {
    if (is_transparent() || left == nullptr || right == nullptr)
        return;
    const double threshold = params_.threshold_db;
    const double ratio = std::max(1.0, static_cast<double>(params_.ratio));
    for (std::size_t i = 0; i < frames; ++i) {
        const double peak = std::max(std::fabs(left[i]), std::fabs(right[i]));
        const double level_db = 20.0 * std::log10(peak + 1.0e-12);
        const double target = static_reduction_db(level_db, threshold, ratio);
        const double coef = target > reduction_db_ ? attack_coef_ : release_coef_;
        reduction_db_ = target + coef * (reduction_db_ - target);
        const double wet_gain = db_to_gain(-reduction_db_) * makeup_;
        step_mix(mix_, mix_target_, mix_step_);
        const double gain = 1.0 + mix_ * (wet_gain - 1.0);
        left[i] = static_cast<float>(left[i] * gain);
        right[i] = static_cast<float>(right[i] * gain);
    }
    if (is_transparent())
        reduction_db_ = 0.0;
}

// ---------------------------------------------------------------- reverb

TrackReverb::TrackReverb() {
    memory_size_ = memory_needed(kMaxScaledRate);
    memory_ = std::make_unique<float[]>(memory_size_);
    std::fill(memory_.get(), memory_.get() + memory_size_, 0.0f);
    layout();
}

TrackReverb::~TrackReverb() = default;

void TrackReverb::layout() noexcept {
    float* cursor = memory_.get();
    for (std::size_t channel = 0; channel < 2; ++channel) {
        const std::size_t spread = channel == 0 ? 0 : kStereoSpread;
        for (std::size_t i = 0; i < kCombs; ++i) {
            auto& comb = combs_[channel][i];
            comb.buffer = cursor;
            comb.size = scaled(kCombTuning[i] + spread, sample_rate_);
            comb.index = 0;
            comb.store = 0.0f;
            cursor += comb.size;
        }
        for (std::size_t i = 0; i < kAllpasses; ++i) {
            auto& allpass = allpasses_[channel][i];
            allpass.buffer = cursor;
            allpass.size = scaled(kAllpassTuning[i] + spread, sample_rate_);
            allpass.index = 0;
            cursor += allpass.size;
        }
    }
}

void TrackReverb::prepare(double sample_rate) noexcept {
    sample_rate_ = sample_rate > 0.0 ? sample_rate : 48000.0;
    mix_step_ = 1.0 / std::max(1.0, sample_rate_ * kFadeSeconds);
    params_ = TrackReverbParams{};
    mix_ = 0.0;
    mix_target_ = 0.0;
    layout();
    reset();
}

void TrackReverb::set_target(const TrackReverbParams& params) noexcept {
    if (params == params_)
        return;
    params_ = params;
    // Tamaño 0..1 → realimentación de los peines 0,70..0,98 (Freeverb).
    feedback_ = 0.70f + 0.28f * std::clamp(params.size, 0.0f, 1.0f);
    damp1_ = 0.4f * std::clamp(params.damping, 0.0f, 1.0f);
    damp2_ = 1.0f - damp1_;
    mix_target_ = params.enabled ? std::clamp(static_cast<double>(params.mix), 0.0, 1.0) : 0.0;
    // Volver a encender: la cola vieja no debe sonar.
    if (mix_ == 0.0 && mix_target_ > 0.0 && !silent_)
        reset();
}

void TrackReverb::snap_to_target() noexcept {
    mix_ = mix_target_;
}

void TrackReverb::reset() noexcept {
    if (memory_)
        std::memset(memory_.get(), 0, memory_size_ * sizeof(float));
    for (auto& channel : combs_)
        for (auto& comb : channel) {
            comb.store = 0.0f;
            comb.index = 0;
        }
    for (auto& channel : allpasses_)
        for (auto& allpass : channel)
            allpass.index = 0;
    silent_ = true;
}

void TrackReverb::process(float* left, float* right, std::size_t frames) noexcept {
    if (is_transparent() || left == nullptr || right == nullptr || !memory_)
        return;
    silent_ = false;
    for (std::size_t i = 0; i < frames; ++i) {
        const float input = (left[i] + right[i]) * kInputGain;
        float out[2] = {0.0f, 0.0f};
        for (std::size_t channel = 0; channel < 2; ++channel) {
            float sum = 0.0f;
            for (auto& comb : combs_[channel]) {
                const float delayed = comb.buffer[comb.index];
                comb.store = delayed * damp2_ + comb.store * damp1_;
                comb.buffer[comb.index] = input + comb.store * feedback_;
                if (++comb.index >= comb.size)
                    comb.index = 0;
                sum += delayed;
            }
            for (auto& allpass : allpasses_[channel]) {
                const float delayed = allpass.buffer[allpass.index];
                allpass.buffer[allpass.index] = sum + delayed * 0.5f;
                sum = delayed - sum;
                if (++allpass.index >= allpass.size)
                    allpass.index = 0;
            }
            out[channel] = sum;
        }
        step_mix(mix_, mix_target_, mix_step_);
        const float wet = static_cast<float>(mix_) * kWetScale;
        left[i] += out[0] * wet;
        right[i] += out[1] * wet;
    }
}

} // namespace lt
