//! A compat build (`--features compat` or `compat-avx`) is what the app
//! starts on CPUs without AVX2. If any GGML_* flag still enables an x86 extension, that
//! worker would crash exactly where it is meant to help: refuse to build it.

const MUST_BE_OFF: &[&str] = &[
    "GGML_NATIVE",
    "GGML_AVX",
    "GGML_AVX2",
    "GGML_AVX_VNNI",
    "GGML_AVX512",
    "GGML_FMA",
    "GGML_F16C",
    "GGML_BMI2",
    "GGML_SSE42",
];

fn main() {
    for flag in MUST_BE_OFF {
        println!("cargo:rerun-if-env-changed={flag}");
    }
    let avx = std::env::var_os("CARGO_FEATURE_COMPAT_AVX").is_some();
    if std::env::var_os("CARGO_FEATURE_COMPAT").is_none() && !avx {
        return;
    }
    let target = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target != "x86_64" && target != "x86" {
        return;
    }
    let wrong: Vec<String> = MUST_BE_OFF
        .iter()
        // The AVX worker keeps GGML_AVX (and SSE4.2, which every AVX CPU has).
        .filter(|flag| !(avx && (**flag == "GGML_AVX" || **flag == "GGML_SSE42")))
        .filter(|flag| std::env::var(flag).map(|v| v != "OFF").unwrap_or(true))
        .map(|flag| flag.to_string())
        .collect();
    if !wrong.is_empty() {
        panic!(
            "compat speech worker: set {} to OFF (use scripts/build-speech-worker.mjs)",
            wrong.join(", ")
        );
    }
}
