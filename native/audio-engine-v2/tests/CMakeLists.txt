include(FetchContent)
enable_testing()

FetchContent_Declare(doctest
    GIT_REPOSITORY https://github.com/doctest/doctest.git
    GIT_TAG        v2.4.11
    GIT_SHALLOW    TRUE
)
FetchContent_MakeAvailable(doctest)
list(APPEND CMAKE_MODULE_PATH "${doctest_SOURCE_DIR}/scripts/cmake")

add_executable(lt_engine_tests
    main.cpp
    test_session_validation.cpp
    test_device_channel_layout.cpp
    test_driver_call_guard.cpp
    test_external_channel_probe.cpp
    test_device_profile.cpp
    test_memory_pressure.cpp
    test_transport_clock.cpp
    test_jump_scheduler.cpp
    test_command_json.cpp
    test_audio_dump.cpp
    test_audio_decoder.cpp
    test_streaming_source_cache.cpp
    test_block_cache_int16.cpp
    test_resampler_seek_continuity.cpp
    test_sinc_interpolator.cpp
    test_realtime_resample.cpp
    test_audio_fixtures.cpp
    test_fade_processor.cpp
    test_metronome_renderer.cpp
    test_voice_guide_renderer.cpp
    test_voice_guide_jumps_only.cpp
    test_voice_guide_beat_offset.cpp
    test_pad_renderer.cpp
    test_mixer_realtime_controls.cpp
    pitch_resolution_tests.cpp
    transport_audio_sync_tests.cpp
    test_folder_controls.cpp
    bungee_pitch_voice_tests.cpp
    bungee_voice_manager_tests.cpp
    warp_timing_tests.cpp
    prearmed_jump_tests.cpp
    test_rt_guard.cpp
    test_callback_budget.cpp
    test_rt_no_allocations.cpp
    test_mixer_routing_step03.cpp
    test_mixer_strings_step04.cpp
    test_voice_map_publish_step05.cpp
    test_neutral_warp_step06.cpp
    test_crossfade_owner.cpp
    test_mixer_crossfade.cpp
    test_crossfade_shape.cpp
    test_prerendered_pitch.cpp
    test_mixer_buses_step07.cpp
    test_mixer_grow_during_render.cpp
    test_render_pool_step08.cpp
    test_render_threads_step09.cpp
    test_offline_renderer.cpp
    test_loudness_meter.cpp
    test_region_envelope.cpp
    test_fade_curve.cpp
    test_audio_clock_stamp.cpp
    test_pilot_tone.cpp
    test_engine_hardening.cpp
    test_sample_bank.cpp
    test_loop_renderer.cpp
    test_one_shot_renderer.cpp
    test_loop_mixer.cpp
    test_track_eq.cpp
    test_mixer_track_eq.cpp
    test_mixer_folder_eq.cpp
    test_mixer_master_eq.cpp
    test_mixer_eq_baseline.cpp
    test_spectrum_analyzer.cpp
    test_warp_map.cpp
    test_custom_cues.cpp
    test_fs_path.cpp
    test_problems.cpp
    test_pitch_changes.cpp
)

target_link_libraries(lt_engine_tests
    PRIVATE
        lt_audio_engine_v2
        lt_deps_decoder
        lt_deps_json
        doctest::doctest
)

target_include_directories(lt_engine_tests PRIVATE
    ${CMAKE_SOURCE_DIR}/include
)

# Lets the voice-guide test load the real shipped pack instead of a synthetic
# bank, so a kind wired up without a recording fails the build rather than going
# silent at runtime.
target_compile_definitions(lt_engine_tests PRIVATE
    LT_ENGINE_STATIC=1
    LT_ENGINE_RT_GUARD=1
    LT_ENGINE_TEST_HOOKS=1
    LT_ENGINE_SOURCE_DIR="${CMAKE_SOURCE_DIR}"
    LT_VOICES_DIR="${CMAKE_SOURCE_DIR}/../../apps/desktop/src-tauri/resources/voices"
    # Tabla dorada de la respuesta del EQ por pista: la escribe/comprueba
    # test_track_eq.cpp y la lee el test de la curva en la UI (plan track-eq, D11).
    LT_EQ_GOLDEN_PATH="${CMAKE_SOURCE_DIR}/../../packages/shared/src/eq/__fixtures__/eqResponseGolden.json"
)

# Compile the disabled form in isolation: linking it into the instrumented test
# executable would give the inline header two different definitions.
add_library(rt_guard_release_contract OBJECT test_rt_guard_disabled.cpp)
target_include_directories(rt_guard_release_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
)
target_compile_features(rt_guard_release_contract PRIVATE cxx_std_20)

if(LT_ENGINE_ENABLE_ASAN)
    if(MSVC)
        target_compile_options(lt_engine_tests PRIVATE /fsanitize=address)
        target_link_options(lt_engine_tests PRIVATE /fsanitize=address)
    elseif(CMAKE_CXX_COMPILER_ID MATCHES "Clang|GNU")
        target_compile_options(lt_engine_tests PRIVATE -fsanitize=address -fno-omit-frame-pointer)
        target_link_options(lt_engine_tests PRIVATE -fsanitize=address)
    endif()
endif()

if(BUILD_SHARED_LIBS)
    add_custom_command(TARGET lt_engine_tests POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_if_different
            $<TARGET_FILE:lt_audio_engine_v2>
            $<TARGET_FILE_DIR:lt_engine_tests>
    )

    add_custom_command(TARGET lt_engine_tests POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_if_different
            $<TARGET_RUNTIME_DLLS:lt_engine_tests>
            $<TARGET_FILE_DIR:lt_engine_tests>
        COMMAND_EXPAND_LISTS
    )
endif()

# When the engine was built with Bungee support, make sure bungee.dll sits next
# to the test executable so the tests can load it.
if(LT_ENGINE_USE_BUNGEE AND DEFINED LT_BUNGEE_DIR)
    if(WIN32)
        set(_lt_bungee_test_dll "${LT_BUNGEE_DIR}/windows-x86_64/bungee.dll")
    elseif(APPLE)
        set(_lt_bungee_test_dll "${LT_BUNGEE_DIR}/apple-mac/bungee.framework")
    elseif(CMAKE_SYSTEM_PROCESSOR MATCHES "^(aarch64|arm64)$")
        set(_lt_bungee_test_dll "${LT_BUNGEE_DIR}/linux-aarch64/libbungee.so")
    else()
        set(_lt_bungee_test_dll "${LT_BUNGEE_DIR}/linux-x86_64/libbungee.so")
    endif()
    if(APPLE AND EXISTS "${_lt_bungee_test_dll}")
        add_custom_command(TARGET lt_engine_tests POST_BUILD
            COMMAND ${CMAKE_COMMAND} -E copy_directory
                "${_lt_bungee_test_dll}"
                "$<TARGET_FILE_DIR:lt_engine_tests>/bungee.framework"
            COMMENT "Copying Bungee framework next to lt_engine_tests")
    elseif(EXISTS "${_lt_bungee_test_dll}")
        add_custom_command(TARGET lt_engine_tests POST_BUILD
            COMMAND ${CMAKE_COMMAND} -E copy_if_different
                "${_lt_bungee_test_dll}"
                "$<TARGET_FILE_DIR:lt_engine_tests>"
            COMMENT "Copying Bungee runtime next to lt_engine_tests")
    endif()
endif()

include(doctest)
doctest_discover_tests(lt_engine_tests)
