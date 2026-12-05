# Included after every project() of whisper.cpp (CMAKE_PROJECT_INCLUDE in
# config.toml; whisper-rs-sys forwards CMAKE_* variables to CMake).
#
# With MSVC and the Visual Studio generator, the `cmake` crate overwrites
# CMAKE_<LANG>_FLAGS_RELEASE to pass /MT and strips every /O flag from it, so
# whisper.cpp was built with no optimisation at all: recognising a guide took
# 162 s instead of 20 s. Put the optimisation back. Other compilers keep
# CMake's own Release flags, which the crate leaves alone.
if(MSVC)
  foreach(lang C CXX)
    if(NOT CMAKE_${lang}_FLAGS_RELEASE MATCHES "/O2")
      set(CMAKE_${lang}_FLAGS_RELEASE "${CMAKE_${lang}_FLAGS_RELEASE} /O2 /Ob2 /DNDEBUG")
    endif()
  endforeach()
endif()

# Apple with GGML_BLAS=OFF (see config.toml): whisper-rs-sys 0.15 emits
# `rustc-link-lib=static=ggml-blas` whenever the BUILD HOST is macOS
# (`cfg!(target_os = "macos")` in its build.rs is evaluated for the host), for
# macOS and iOS targets alike, and ignores GGML_BLAS. With BLAS off ggml never
# builds that library, so the link failed with "could not find native static
# library `ggml-blas`". An empty stand-in satisfies the directive; nothing
# references it (GGML_USE_BLAS is undefined), so it adds no code to the app.
# The crate searches its whole CMake build tree, so building it is enough.
if(APPLE AND DEFINED GGML_BLAS AND NOT GGML_BLAS AND NOT TARGET ggml-blas)
  set(_lt_blas_stub "${CMAKE_BINARY_DIR}/lt_ggml_blas_stub.c")
  file(WRITE "${_lt_blas_stub}" "void lt_ggml_blas_stub(void) {}\n")
  add_library(ggml-blas STATIC "${_lt_blas_stub}")
endif()
