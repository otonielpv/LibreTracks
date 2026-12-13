cmake_minimum_required(VERSION 3.25)
project(libretracks_audio_engine_v2 VERSION 0.1.0 LANGUAGES CXX)

# Objective-C++ is only needed for the small AVAudioSession bridge. Enabling it
# globally would make non-Apple toolchains look for a compiler they do not have.
if(CMAKE_SYSTEM_NAME STREQUAL "iOS")
    enable_language(OBJCXX)
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)

# Export compile commands for IDEs and tooling.
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)

# Statically link the MSVC C runtime (/MT instead of /MD) so the shipped DLL/EXE
# does not depend on VCRUNTIME140*.dll / MSVCP140.dll being present on the user's
# machine. Without this, users without the VC++ Redistributable hit
# "VCRUNTIME140_1.dll not found" on launch. Set before any add_library /
# FetchContent_MakeAvailable so it propagates to JUCE, libsndfile, r8brain, etc.
if(MSVC)
    set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>"
        CACHE STRING "MSVC runtime: static (/MT, /MTd in Debug)" FORCE)
endif()

include(cmake/options.cmake)
include(cmake/dependencies.cmake)

# ---------------------------------------------------------------------------
# Engine library
# ---------------------------------------------------------------------------
if(LT_ENGINE_BUILD_TESTS OR LT_ENGINE_BUILD_BENCHES OR CMAKE_SYSTEM_NAME STREQUAL "iOS")
    add_library(lt_audio_engine_v2 STATIC)
else()
    add_library(lt_audio_engine_v2 SHARED)
endif()

target_compile_features(lt_audio_engine_v2 PUBLIC cxx_std_20)
set_target_properties(lt_audio_engine_v2 PROPERTIES
  CXX_STANDARD 20
  CXX_STANDARD_REQUIRED ON
  CXX_EXTENSIONS OFF
)

# Android 15+ devices may use 16 KiB memory pages, and Google Play rejects
# new releases whose native ELF segments are only aligned to 4 KiB. NDK r28
# does this by default; the explicit options also protect local NDK r27 builds.
if(ANDROID)
    target_link_options(lt_audio_engine_v2 PRIVATE
        "LINKER:-z,max-page-size=16384"
        "LINKER:-z,common-page-size=16384"
    )
endif()

# On macOS, the consuming binary references the engine via
# `@rpath/liblt_audio_engine_v2.dylib`. The dylib itself must record that as
# its install_name so the linker stamps the @rpath form into the executable;
# otherwise Tauri ships a binary that hard-codes the build-time absolute path.
if(APPLE AND NOT CMAKE_SYSTEM_NAME STREQUAL "iOS")
    set_target_properties(lt_audio_engine_v2 PROPERTIES
        MACOSX_RPATH ON
        INSTALL_NAME_DIR "@rpath"
        BUILD_WITH_INSTALL_NAME_DIR ON
    )
elseif(UNIX)
    set_target_properties(lt_audio_engine_v2 PROPERTIES
        BUILD_RPATH "$ORIGIN"
        INSTALL_RPATH "$ORIGIN"
    )
endif()

target_include_directories(lt_audio_engine_v2
    PUBLIC
        $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
        # signalsmith-dsp (solo cabeceras, MIT): filtros del EQ por pista.
        # Público porque `render/track_eq.h` guarda sus biquads por valor.
        $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/vendor/signalsmith-dsp/include>
    PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/src
)

# Gather sources per module
add_subdirectory(src/core)
add_subdirectory(src/transport)
add_subdirectory(src/scheduler)
add_subdirectory(src/session)
add_subdirectory(src/render)
add_subdirectory(src/sources)
add_subdirectory(src/pitch)
add_subdirectory(src/devices)
add_subdirectory(src/diagnostics)
add_subdirectory(src/ffi)

target_compile_definitions(lt_audio_engine_v2 PUBLIC
    LT_ENGINE_V2_BUILD=1
    LT_ENGINE_ENABLE_E2E_CAPTURE=$<BOOL:${LT_ENGINE_ENABLE_E2E_CAPTURE}>
    _SILENCE_CXX20_OLD_SHARED_PTR_ATOMIC_SUPPORT_DEPRECATION_WARNING
)

# signalsmith-dsp usa M_PI; MSVC solo lo define con _USE_MATH_DEFINES.
if(MSVC)
    target_compile_definitions(lt_audio_engine_v2 PRIVATE _USE_MATH_DEFINES)
endif()

# The realtime allocation guard is test instrumentation. The test build uses a
# separate static engine, so this define can never reach the shipped library.
if(LT_ENGINE_BUILD_TESTS)
    target_compile_definitions(lt_audio_engine_v2 PRIVATE LT_ENGINE_RT_GUARD=1 LT_ENGINE_TEST_HOOKS=1)
endif()

if(ANDROID OR CMAKE_SYSTEM_NAME STREQUAL "iOS")
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_HANDHELD=1)
else()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_HANDHELD=0)
endif()

if(CMAKE_SYSTEM_NAME STREQUAL "iOS")
    target_compile_definitions(lt_audio_engine_v2 PUBLIC
        LT_ENGINE_IOS_AUDIO_SESSION=1
    )
    if(LT_ENGINE_USE_JUCE)
        # LibreTracks is a playback app/DAW. Do not let JUCE silently replace
        # our exclusive Playback session with MixWithOthers when opening its
        # RemoteIO device; another active app must not duck or mask our output.
        # Only meaningful while JUCE owns the device: our own RemoteIO backend
        # never touches the session category.
        target_compile_definitions(lt_audio_engine_v2 PUBLIC
            JUCE_DISABLE_AUDIO_MIXING_WITH_OTHER_APPS=1
        )
    endif()
endif()

if(LT_ENGINE_USE_JUCE)
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_JUCE=1)
else()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_JUCE=0)
endif()

if(LT_ENGINE_USE_OBOE)
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_OBOE=1)
else()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_OBOE=0)
endif()

if(LT_ENGINE_USE_FFMPEG)
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_FFMPEG=1)
else()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_FFMPEG=0)
endif()

if(LT_ENGINE_USE_LIBSNDFILE)
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_LIBSNDFILE=1)
else()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_LIBSNDFILE=0)
endif()

if(LT_ENGINE_USE_R8BRAIN)
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_R8BRAIN=1)
else()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_R8BRAIN=0)
endif()

if(LT_ENGINE_USE_LIBSAMPLERATE)
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_LIBSAMPLERATE=1)
else()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_USE_LIBSAMPLERATE=0)
endif()

# On Windows, export symbols from the shared library.
if(WIN32)
    target_compile_definitions(lt_audio_engine_v2 PRIVATE LT_ENGINE_EXPORT)
    if(NOT LT_ENGINE_USE_JUCE AND NOT LT_ENGINE_BUILD_TESTS)
        set_target_properties(lt_audio_engine_v2 PROPERTIES WINDOWS_EXPORT_ALL_SYMBOLS ON)
    endif()
    # avrt: MMCSS (AvSetMmThreadCharacteristics) to promote the audio callback
    # thread to "Pro Audio" realtime priority — see audio_device_manager.cpp.
    # psapi: GetProcessMemoryInfo for page-fault diagnostics (engine_impl.cpp).
    target_link_libraries(lt_audio_engine_v2 PRIVATE avrt psapi)
endif()

target_link_libraries(lt_audio_engine_v2
    PRIVATE
        lt_deps_juce
        lt_deps_decoder
        lt_deps_resampler
        lt_deps_json
)

# ---------------------------------------------------------------------------
# Bungee pitch/warp backend (optional, opt-in).
#
# Bungee (https://github.com/bungee-audio-stretch/bungee, MPL-2.0) is a phase-
# vocoder library. It drives both pitch shift and warp (time-stretch). We
# consume the upstream-published prebuilt archives because Bungee's source uses
# GCC-only attributes that MSVC cannot compile.
#
# Enable with:
#   cmake -DLT_ENGINE_USE_BUNGEE=ON -DLT_BUNGEE_DIR=<unpacked-release-folder>
#
# When OFF (default), LT_ENGINE_HAVE_BUNGEE is 0 and Bungee voices compile
# to no-op stubs (pitch/warp become identity passthroughs).
# ---------------------------------------------------------------------------
option(LT_ENGINE_USE_BUNGEE "Link the Bungee pitch backend into the engine" OFF)
if(LT_ENGINE_USE_BUNGEE)
    if(NOT DEFINED LT_BUNGEE_DIR OR NOT EXISTS "${LT_BUNGEE_DIR}/include/bungee/Bungee.h")
        message(FATAL_ERROR
            "LT_ENGINE_USE_BUNGEE=ON requires -DLT_BUNGEE_DIR=<path> pointing at "
            "an unpacked Bungee release (must contain include/bungee/Bungee.h and "
            "a platform binary folder, e.g. windows-x86_64/bungee.lib).")
    endif()
    if(WIN32)
        set(_lt_bungee_libdir "${LT_BUNGEE_DIR}/windows-x86_64")
        set(_lt_bungee_lib    "${_lt_bungee_libdir}/bungee.lib")
        set(_lt_bungee_dll    "${_lt_bungee_libdir}/bungee.dll")
    elseif(ANDROID)
        # Android has no upstream binary release: the libs are built from
        # source with the NDK (static + PIC, plus its pffft dep) and laid out
        # as android-<ABI>/libbungee.a — see docs/ANDROID_PORT.md for the
        # build recipe. Static so the APK gains no extra .so.
        set(_lt_bungee_libdir "${LT_BUNGEE_DIR}/android-${ANDROID_ABI}")
        set(_lt_bungee_lib    "${_lt_bungee_libdir}/libbungee.a")
        set(_lt_bungee_dll    "")
    elseif(CMAKE_SYSTEM_NAME STREQUAL "iOS")
        # Upstream does not publish an iOS binary. CI builds Bungee and pffft
        # from source as static arm64 archives, mirroring the Android layout.
        # Keeping them static avoids embedded-framework signing and lets the
        # unsigned AltStore IPA carry the complete pitch/warp backend.
        set(_lt_bungee_libdir "${LT_BUNGEE_DIR}/ios-arm64")
        set(_lt_bungee_lib    "${_lt_bungee_libdir}/libbungee.a")
        set(_lt_bungee_dll    "")
    elseif(APPLE)
        set(_lt_bungee_libdir "${LT_BUNGEE_DIR}/apple-mac")
        set(_lt_bungee_lib    "${_lt_bungee_libdir}/bungee.framework")
        set(_lt_bungee_dll    "${_lt_bungee_lib}")
    elseif(CMAKE_SYSTEM_PROCESSOR MATCHES "^(aarch64|arm64)$")
        set(_lt_bungee_libdir "${LT_BUNGEE_DIR}/linux-aarch64")
        set(_lt_bungee_lib    "${_lt_bungee_libdir}/libbungee.so")
        set(_lt_bungee_dll    "${_lt_bungee_lib}")
    else()
        set(_lt_bungee_libdir "${LT_BUNGEE_DIR}/linux-x86_64")
        set(_lt_bungee_lib    "${_lt_bungee_libdir}/libbungee.so")
        set(_lt_bungee_dll    "${_lt_bungee_lib}")
    endif()
    if(NOT EXISTS "${_lt_bungee_lib}")
        message(FATAL_ERROR "Expected ${_lt_bungee_lib} not found.")
    endif()
    target_include_directories(lt_audio_engine_v2 PRIVATE "${LT_BUNGEE_DIR}/include")
    target_link_libraries(lt_audio_engine_v2 PRIVATE "${_lt_bungee_lib}")
    if(ANDROID OR CMAKE_SYSTEM_NAME STREQUAL "iOS")
        # bungee_library links pffft PRIVATE, so a static libbungee.a does not
        # carry it — link the companion archive built alongside it.
        target_link_libraries(lt_audio_engine_v2 PRIVATE "${_lt_bungee_libdir}/libpffft.a")
    endif()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_HAVE_BUNGEE=1)
    if(APPLE AND NOT CMAKE_SYSTEM_NAME STREQUAL "iOS")
        set_target_properties(lt_audio_engine_v2 PROPERTIES
            BUILD_RPATH "@loader_path"
            INSTALL_RPATH "@loader_path"
        )
    elseif(UNIX)
        set_target_properties(lt_audio_engine_v2 PROPERTIES
            BUILD_RPATH "$ORIGIN"
            INSTALL_RPATH "$ORIGIN"
        )
    endif()
    if(APPLE AND NOT CMAKE_SYSTEM_NAME STREQUAL "iOS" AND EXISTS "${_lt_bungee_dll}")
        add_custom_command(TARGET lt_audio_engine_v2 POST_BUILD
            COMMAND ${CMAKE_COMMAND} -E copy_directory
                "${_lt_bungee_dll}"
                "$<TARGET_FILE_DIR:lt_audio_engine_v2>/bungee.framework"
            COMMENT "Copying Bungee framework next to lt_audio_engine_v2")
    elseif(EXISTS "${_lt_bungee_dll}")
        add_custom_command(TARGET lt_audio_engine_v2 POST_BUILD
            COMMAND ${CMAKE_COMMAND} -E copy_if_different
                "${_lt_bungee_dll}"
                "$<TARGET_FILE_DIR:lt_audio_engine_v2>"
            COMMENT "Copying Bungee runtime next to lt_audio_engine_v2")
    endif()
    message(STATUS "Pitch backend (optional): Bungee enabled from ${LT_BUNGEE_DIR}")
else()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_HAVE_BUNGEE=0)
endif()

# ---------------------------------------------------------------------------
# Rubber Band R3 (offline pitch/warp quality engine).
#
# Rubber Band (https://breakfastquay.com/rubberband/, GPL-2.0-or-later, so
# compatible with this project's AGPL-3.0) is vendored under
# vendor/rubberband and built from its single-file unit: no external
# dependencies, same source on every platform (vDSP FFT on Apple). The engine
# uses it ONLY in the offline renderer, to bake prepared-pitch audio at
# higher quality than Bungee; the realtime mixer stays on Bungee.
# Off on iOS: the App Store terms do not sit well with the GPL.
# ---------------------------------------------------------------------------
if(CMAKE_SYSTEM_NAME STREQUAL "iOS")
    option(LT_ENGINE_USE_RUBBERBAND "Link Rubber Band R3 for offline pitch rendering" OFF)
else()
    option(LT_ENGINE_USE_RUBBERBAND "Link Rubber Band R3 for offline pitch rendering" ON)
endif()
if(LT_ENGINE_USE_RUBBERBAND)
    set(_lt_rb_dir "${CMAKE_CURRENT_SOURCE_DIR}/vendor/rubberband")
    if(NOT EXISTS "${_lt_rb_dir}/single/RubberBandSingle.cpp")
        message(FATAL_ERROR "vendor/rubberband is missing (expected ${_lt_rb_dir}/single/RubberBandSingle.cpp)")
    endif()
    target_sources(lt_audio_engine_v2 PRIVATE "${_lt_rb_dir}/single/RubberBandSingle.cpp")
    target_include_directories(lt_audio_engine_v2 PRIVATE "${_lt_rb_dir}")
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_HAVE_RUBBERBAND=1)
    if(MSVC)
        # NOMINMAX: Rubber Band calls std::numeric_limits<T>::max(), which the
        # Windows min/max macros break. Scoped to this one file.
        set_source_files_properties("${_lt_rb_dir}/single/RubberBandSingle.cpp"
            PROPERTIES COMPILE_OPTIONS "/wd4244;/wd4267;/wd4305;/wd4996"
                       COMPILE_DEFINITIONS "NOMINMAX")
    endif()
    if(APPLE)
        target_link_libraries(lt_audio_engine_v2 PRIVATE "-framework Accelerate")
    endif()
    message(STATUS "Offline pitch quality engine: Rubber Band R3 (vendored)")
else()
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_HAVE_RUBBERBAND=0)
endif()

if(LT_ENGINE_ENABLE_ASAN)
    if(MSVC)
        target_compile_options(lt_audio_engine_v2 PRIVATE /fsanitize=address)
        target_link_options(lt_audio_engine_v2 PRIVATE /fsanitize=address)
    elseif(CMAKE_CXX_COMPILER_ID MATCHES "Clang|GNU")
        target_compile_options(lt_audio_engine_v2 PRIVATE -fsanitize=address -fno-omit-frame-pointer)
        target_link_options(lt_audio_engine_v2 PRIVATE -fsanitize=address)
    endif()
endif()

# ---------------------------------------------------------------------------
# Benchmarks (developer-only, opt-in)
#
# Build with -DLT_ENGINE_BUILD_BENCHES=ON to produce bench_pitch_audio_thread.
# Extra flag -DLT_ENGINE_BENCH_BUNGEE=ON adds a Bungee backend to the bench
# (fetches Bungee v2.4.10 via FetchContent at configure time).
# ---------------------------------------------------------------------------
option(LT_ENGINE_BUILD_BENCHES "Build developer benchmarks" OFF)
option(LT_ENGINE_BENCH_BUNGEE  "Add Bungee backend to the pitch DSP benchmark" OFF)

if(LT_ENGINE_BUILD_BENCHES)
    # Consistent class layout in the static engine and its benchmark clients.
    # This override cannot reach the production shared library.
    target_compile_definitions(lt_audio_engine_v2 PUBLIC LT_ENGINE_BENCHMARK_HOOKS=1)
    # Phase 10 prearm bench: measures end-to-end seek latency for prearmed
    # vs reactive paths. Links lt_audio_engine_v2 directly.
    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_prearm_vs_reactive.cpp")
        add_executable(bench_prearm_vs_reactive bench/bench_prearm_vs_reactive.cpp)
        target_compile_features(bench_prearm_vs_reactive PRIVATE cxx_std_20)
        target_link_libraries(bench_prearm_vs_reactive PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_prearm_vs_reactive PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
        if(LT_ENGINE_USE_BUNGEE AND WIN32 AND DEFINED LT_BUNGEE_DIR)
            set(_lt_prearm_bungee_dll "${LT_BUNGEE_DIR}/windows-x86_64/bungee.dll")
            if(EXISTS "${_lt_prearm_bungee_dll}")
                add_custom_command(TARGET bench_prearm_vs_reactive POST_BUILD
                    COMMAND ${CMAKE_COMMAND} -E copy_if_different
                        "${_lt_prearm_bungee_dll}"
                        "$<TARGET_FILE_DIR:bench_prearm_vs_reactive>"
                    COMMENT "Copying Bungee DLL for prearm bench")
            endif()
        endif()
    endif()

    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_source_streaming_architectures.cpp")
        add_executable(bench_source_streaming_architectures
            bench/bench_source_streaming_architectures.cpp)
        target_compile_features(bench_source_streaming_architectures PRIVATE cxx_std_20)
        target_link_libraries(bench_source_streaming_architectures PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_source_streaming_architectures PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
    endif()

    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_import_while_playing.cpp")
        add_executable(bench_import_while_playing
            bench/bench_import_while_playing.cpp)
        target_compile_features(bench_import_while_playing PRIVATE cxx_std_20)
        target_link_libraries(bench_import_while_playing PRIVATE lt_audio_engine_v2)
        if(WIN32)
            target_link_libraries(bench_import_while_playing PRIVATE psapi)
        endif()
        target_include_directories(bench_import_while_playing PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
    endif()

    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_purge_cache.cpp")
        add_executable(bench_purge_cache bench/bench_purge_cache.cpp)
        target_compile_features(bench_purge_cache PRIVATE cxx_std_20)
        target_link_libraries(bench_purge_cache PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_purge_cache PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
    endif()

    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_waveform_peaks.cpp")
        add_executable(bench_waveform_peaks bench/bench_waveform_peaks.cpp)
        target_compile_features(bench_waveform_peaks PRIVATE cxx_std_20)
        target_link_libraries(bench_waveform_peaks PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_waveform_peaks PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
    endif()

    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_multitrack_load.cpp")
        add_executable(bench_multitrack_load bench/bench_multitrack_load.cpp)
        target_compile_features(bench_multitrack_load PRIVATE cxx_std_20)
        target_link_libraries(bench_multitrack_load PRIVATE lt_audio_engine_v2)
        if(WIN32)
            target_link_libraries(bench_multitrack_load PRIVATE psapi)
        endif()
        target_include_directories(bench_multitrack_load PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
    endif()

    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_jump_paths.cpp")
        add_executable(bench_jump_paths bench/bench_jump_paths.cpp)
        target_compile_features(bench_jump_paths PRIVATE cxx_std_20)
        target_link_libraries(bench_jump_paths PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_jump_paths PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
        if(LT_ENGINE_USE_BUNGEE AND WIN32 AND DEFINED LT_BUNGEE_DIR)
            set(_lt_jump_bungee_dll "${LT_BUNGEE_DIR}/windows-x86_64/bungee.dll")
            if(EXISTS "${_lt_jump_bungee_dll}")
                add_custom_command(TARGET bench_jump_paths POST_BUILD
                    COMMAND ${CMAKE_COMMAND} -E copy_if_different
                        "${_lt_jump_bungee_dll}"
                        "$<TARGET_FILE_DIR:bench_jump_paths>"
                    COMMENT "Copying Bungee DLL for jump bench")
            endif()
        endif()
    endif()

    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_live_readiness.cpp")
        add_executable(bench_live_readiness bench/bench_live_readiness.cpp)
        target_compile_features(bench_live_readiness PRIVATE cxx_std_20)
        target_link_libraries(bench_live_readiness PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_live_readiness PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
        if(LT_ENGINE_USE_BUNGEE AND WIN32 AND DEFINED LT_BUNGEE_DIR)
            set(_lt_live_bungee_dll "${LT_BUNGEE_DIR}/windows-x86_64/bungee.dll")
            if(EXISTS "${_lt_live_bungee_dll}")
                add_custom_command(TARGET bench_live_readiness POST_BUILD
                    COMMAND ${CMAKE_COMMAND} -E copy_if_different
                        "${_lt_live_bungee_dll}"
                        "$<TARGET_FILE_DIR:bench_live_readiness>"
                    COMMENT "Copying Bungee DLL for live-readiness bench")
            endif()
        endif()
    endif()

    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_real_sample_jump_stability.cpp")
        add_executable(bench_real_sample_jump_stability
            bench/bench_real_sample_jump_stability.cpp)
        target_compile_features(bench_real_sample_jump_stability PRIVATE cxx_std_20)
        target_link_libraries(bench_real_sample_jump_stability PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_real_sample_jump_stability PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
        if(LT_ENGINE_USE_BUNGEE AND WIN32 AND DEFINED LT_BUNGEE_DIR)
            set(_lt_real_sample_bungee_dll "${LT_BUNGEE_DIR}/windows-x86_64/bungee.dll")
            if(EXISTS "${_lt_real_sample_bungee_dll}")
                add_custom_command(TARGET bench_real_sample_jump_stability POST_BUILD
                    COMMAND ${CMAKE_COMMAND} -E copy_if_different
                        "${_lt_real_sample_bungee_dll}"
                        "$<TARGET_FILE_DIR:bench_real_sample_jump_stability>"
                    COMMENT "Copying Bungee DLL for real-sample jump bench")
            endif()
        endif()
    endif()

    # ── Bancos del plan audio-thread-parallelism ────────────────────────────
    #
    # bench_render_callback mide `Mixer::render` entera (enlaza el engine).
    # Los dos bench_bungee_* enlazan DIRECTAMENTE contra bungee.lib y no contra
    # lt_audio_engine_v2: es a propósito, aíslan el coste de la librería del de
    # nuestro código. Por eso sólo se construyen si Bungee está disponible.
    # Ver docs/plans/completed/audio-thread-parallelism/01-banco-y-linea-base.md
    if(LT_ENGINE_USE_LIBSNDFILE)
        add_executable(bench_prepare_warp bench/bench_prepare_warp.cpp)
        target_compile_features(bench_prepare_warp PRIVATE cxx_std_20)
        target_link_libraries(bench_prepare_warp PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_prepare_warp PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
        if(WIN32)
            target_link_libraries(bench_prepare_warp PRIVATE psapi)
        endif()
        add_executable(bench_streaming_playback bench/bench_streaming_playback.cpp)
        target_compile_features(bench_streaming_playback PRIVATE cxx_std_20)
        target_link_libraries(bench_streaming_playback PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_streaming_playback PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
        if(WIN32)
            target_link_libraries(bench_streaming_playback PRIVATE psapi)
        endif()
        # Compara el DSP vivo con el audio preparado tras arrancar, saltar y
        # reanudar. Ver docs/plans/completed/audio-engine-performance/07-fidelidad-saltos.md
        add_executable(bench_fidelity_jump bench/bench_fidelity_jump.cpp)
        target_compile_features(bench_fidelity_jump PRIVATE cxx_std_20)
        target_link_libraries(bench_fidelity_jump PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_fidelity_jump PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
    endif()

    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_render_callback.cpp")
        add_executable(bench_render_callback bench/bench_render_callback.cpp)
        target_compile_features(bench_render_callback PRIVATE cxx_std_20)
        target_link_libraries(bench_render_callback PRIVATE lt_audio_engine_v2)
        target_include_directories(bench_render_callback PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
        if(LT_ENGINE_USE_BUNGEE AND WIN32 AND DEFINED LT_BUNGEE_DIR)
            set(_lt_cb_bungee_dll "${LT_BUNGEE_DIR}/windows-x86_64/bungee.dll")
            if(EXISTS "${_lt_cb_bungee_dll}")
                add_custom_command(TARGET bench_render_callback POST_BUILD
                    COMMAND ${CMAKE_COMMAND} -E copy_if_different
                        "${_lt_cb_bungee_dll}"
                        "$<TARGET_FILE_DIR:bench_render_callback>"
                    COMMENT "Copying Bungee DLL for render-callback bench")
            endif()
        endif()
    endif()

    # Plan realtime-resample, paso 2. Compila el interpolador directamente en
    # vez de enlazar el motor, para que el mismo fuente salga con el NDK sin el
    # resto de dependencias (receta en la cabecera del banco).
    if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/bench_realtime_resample.cpp")
        add_executable(bench_realtime_resample
            bench/bench_realtime_resample.cpp
            src/sources/sinc_interpolator.cpp)
        target_compile_features(bench_realtime_resample PRIVATE cxx_std_20)
        target_include_directories(bench_realtime_resample PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}/include)
        if(LT_ENGINE_USE_BUNGEE AND WIN32 AND DEFINED LT_BUNGEE_DIR)
            target_compile_definitions(bench_realtime_resample PRIVATE LT_BENCH_WITH_BUNGEE=1)
            target_include_directories(bench_realtime_resample PRIVATE "${LT_BUNGEE_DIR}/include")
            target_link_libraries(bench_realtime_resample PRIVATE
                "${LT_BUNGEE_DIR}/windows-x86_64/bungee.lib")
            add_custom_command(TARGET bench_realtime_resample POST_BUILD
                COMMAND ${CMAKE_COMMAND} -E copy_if_different
                    "${LT_BUNGEE_DIR}/windows-x86_64/bungee.dll"
                    "$<TARGET_FILE_DIR:bench_realtime_resample>"
                COMMENT "Copying Bungee DLL for realtime-resample bench")
        endif()
    endif()

    if(LT_ENGINE_USE_BUNGEE AND DEFINED LT_BUNGEE_DIR)
        foreach(_lt_bungee_bench bench_bungee_voice_cost bench_bungee_thread_scaling)
            if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/bench/${_lt_bungee_bench}.cpp")
                add_executable(${_lt_bungee_bench} bench/${_lt_bungee_bench}.cpp)
                target_compile_features(${_lt_bungee_bench} PRIVATE cxx_std_20)
                target_include_directories(${_lt_bungee_bench} PRIVATE
                    "${LT_BUNGEE_DIR}/include")
                if(WIN32)
                    target_link_libraries(${_lt_bungee_bench} PRIVATE
                        "${LT_BUNGEE_DIR}/windows-x86_64/bungee.lib"
                        avrt)   # MMCSS: los trabajadores del banco de escalado
                                # necesitan prioridad Pro Audio o la medida es
                                # la del planificador, no la del DSP.
                    set(_lt_bb_dll "${LT_BUNGEE_DIR}/windows-x86_64/bungee.dll")
                    if(EXISTS "${_lt_bb_dll}")
                        add_custom_command(TARGET ${_lt_bungee_bench} POST_BUILD
                            COMMAND ${CMAKE_COMMAND} -E copy_if_different
                                "${_lt_bb_dll}" "$<TARGET_FILE_DIR:${_lt_bungee_bench}>"
                            COMMENT "Copying Bungee DLL for ${_lt_bungee_bench}")
                    endif()
                endif()
            endif()
        endforeach()
    endif()

endif()

# ---------------------------------------------------------------------------
# Optional: standalone test executable used during development
# ---------------------------------------------------------------------------
if(LT_ENGINE_BUILD_TESTS)
    enable_testing()
    add_subdirectory(tests)
endif()

# ---------------------------------------------------------------------------
# Install rules used by the Tauri build script
# ---------------------------------------------------------------------------
install(TARGETS lt_audio_engine_v2
    LIBRARY DESTINATION lib
    RUNTIME DESTINATION bin
)
install(DIRECTORY include/ DESTINATION include)
