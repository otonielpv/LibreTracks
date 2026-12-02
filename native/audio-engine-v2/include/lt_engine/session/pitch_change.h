#pragma once

// Un cambio de tono audible dentro de una región: desde `frame` (línea de
// tiempo del motor) la canción suena transpuesta `semitones` en lugar de su
// transposición de siempre. Lo calcula Rust desde SongRegion::pitch_changes.

#include <lt_engine/core/types.h>

namespace lt {

struct PitchChangePoint {
    Frame     frame = 0;
    Semitones semitones = 0;
};

} // namespace lt
