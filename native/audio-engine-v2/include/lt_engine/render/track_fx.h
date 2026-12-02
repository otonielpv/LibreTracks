#pragma once

// ---------------------------------------------------------------------------
// Compresor y reverb por pista: los dos insertos que van detrás del EQ en la
// tira de canal (`TrackEq`, render/track_eq.h). Mismo contrato que el EQ:
//
// - Hilo de audio: `set_target`, `process`, `reset`, `prepare` y
//   `snap_to_target` no alojan, no bloquean y no lanzan. La memoria de la
//   reverb se reserva UNA vez al construir (fuera del hilo de audio).
// - Encender o apagar es un fundido de ~10 ms; apagado y fundido terminado,
//   `process` no toca la señal (bit-idéntica a una pista sin efecto).
// ---------------------------------------------------------------------------

#include <array>
#include <cstddef>
#include <memory>

#include <lt_engine/render/track_eq_params.h>

namespace lt {

// Compresor de picos con enlace estéreo, rodilla suave de 6 dB y ganancia de
// compensación.
class TrackCompressor {
public:
    void prepare(double sample_rate) noexcept;
    void set_target(const TrackCompressorParams& params) noexcept;
    void snap_to_target() noexcept;
    void process(float* left, float* right, std::size_t frames) noexcept;
    void reset() noexcept;
    bool is_transparent() const noexcept { return mix_ == 0.0 && mix_target_ == 0.0; }
    // Reducción de ganancia actual en dB (>= 0), para medir y para los tests.
    double gain_reduction_db() const noexcept { return reduction_db_; }

private:
    void update_coefficients() noexcept;

    double sample_rate_ = 48000.0;
    double mix_step_ = 1.0 / 480.0;
    TrackCompressorParams params_{};
    double attack_coef_ = 0.0;
    double release_coef_ = 0.0;
    double makeup_ = 1.0;
    double reduction_db_ = 0.0;
    double mix_ = 0.0;
    double mix_target_ = 0.0;
};

// Reverb de sala tipo Freeverb (8 peines y 4 pasatodo por canal, con la
// separación estéreo clásica). Se SUMA a la señal: «cantidad» 0 es la pista
// seca, 1 una sala muy presente.
class TrackReverb {
public:
    TrackReverb();
    ~TrackReverb();
    TrackReverb(const TrackReverb&) = delete;
    TrackReverb& operator=(const TrackReverb&) = delete;

    void prepare(double sample_rate) noexcept;
    void set_target(const TrackReverbParams& params) noexcept;
    void snap_to_target() noexcept;
    void process(float* left, float* right, std::size_t frames) noexcept;
    // Borra la cola.
    void reset() noexcept;
    bool is_transparent() const noexcept { return mix_ == 0.0 && mix_target_ == 0.0; }

    static constexpr std::size_t kCombs = 8;
    static constexpr std::size_t kAllpasses = 4;

private:
    struct Delay {
        float* buffer = nullptr;
        std::size_t size = 1;
        std::size_t index = 0;
        float store = 0.0f;  // solo peines: el filtro de amortiguación
    };

    void layout() noexcept;

    std::unique_ptr<float[]> memory_;
    std::size_t memory_size_ = 0;
    std::array<std::array<Delay, kCombs>, 2> combs_{};
    std::array<std::array<Delay, kAllpasses>, 2> allpasses_{};

    double sample_rate_ = 48000.0;
    double mix_step_ = 1.0 / 480.0;
    TrackReverbParams params_{};
    float feedback_ = 0.84f;
    float damp1_ = 0.2f;
    float damp2_ = 0.8f;
    double mix_ = 0.0;
    double mix_target_ = 0.0;
    bool silent_ = true;
};

} // namespace lt
