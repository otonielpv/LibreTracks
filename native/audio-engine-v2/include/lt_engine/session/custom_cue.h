#pragma once

// Un anuncio personalizado de la voz guía: el nombre de su WAV (sin
// extensión, el que guarda Marker::custom_cue) y la ruta del archivo. Rust
// recorre las carpetas (libretracks_core::custom_cues) y manda la lista; el
// motor solo los decodifica en el banco de voces.

#include <string>

namespace lt {

struct CustomCueSource {
    std::string name;
    std::string path;
};

} // namespace lt
