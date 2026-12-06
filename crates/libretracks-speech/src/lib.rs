//! Speech recognition for "Analizar canción", shared by the app and the
//! compatible worker binary. See Cargo.toml for the two builds.

pub mod protocol;
mod whisper;

pub use whisper::WhisperTranscriber;

/// What the fast build executes: ggml's x86 defaults with GGML_NATIVE=OFF
/// (SSE4.2, AVX, AVX2, FMA, F16C, BMI2), and with MSVC `/arch:AVX2`, which
/// also lets the compiler use BMI1 and LZCNT anywhere in ggml.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
const FAST_BUILD: &[&str] = &["sse4.2", "avx", "avx2", "fma", "f16c", "bmi1", "bmi2", "lzcnt"];

/// The x86 extensions this build of whisper.cpp executes unconditionally,
/// with the name `is_x86_feature_detected!` knows them by. Running it on a
/// CPU without one of them is an illegal instruction (0xc000001d) that kills
/// the process.
#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    not(feature = "compat"),
    not(feature = "compat-avx")
))]
const REQUIRED: &[&str] = FAST_BUILD;
/// The AVX worker: `/arch:AVX` (Sandy Bridge, Ivy Bridge, early AMD FX).
#[cfg(all(any(target_arch = "x86", target_arch = "x86_64"), feature = "compat-avx"))]
const REQUIRED: &[&str] = &["avx"];
/// The basic worker (`compat`) runs on any x86-64 (SSE2); so does anything
/// that is not x86.
#[cfg(any(
    not(any(target_arch = "x86", target_arch = "x86_64")),
    all(feature = "compat", not(feature = "compat-avx"))
))]
const REQUIRED: &[&str] = &[];

/// The extensions THIS build needs and the CPU lacks, upper-cased and joined
/// ("AVX2, FMA"), or `None` when it can run here.
pub fn missing_cpu_features() -> Option<String> {
    missing_from(REQUIRED, cpu_has)
}

/// Whether this CPU can run the AVX worker.
pub fn cpu_has_avx() -> bool {
    cpu_has("avx")
}

/// [`missing_cpu_features`] for the fast build (the one inside the app),
/// whatever this crate was compiled as.
pub fn missing_cpu_features_for_fast_build() -> Option<String> {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        missing_from(FAST_BUILD, cpu_has)
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        None
    }
}

fn missing_from(required: &[&str], has: impl Fn(&str) -> bool) -> Option<String> {
    let missing: Vec<String> = required
        .iter()
        .filter(|feature| !has(feature))
        .map(|feature| feature.to_uppercase())
        .collect();
    (!missing.is_empty()).then(|| missing.join(", "))
}

#[allow(unused_variables)]
fn cpu_has(feature: &str) -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        match feature {
            "avx" => std::arch::is_x86_feature_detected!("avx"),
            "avx2" => std::arch::is_x86_feature_detected!("avx2"),
            "fma" => std::arch::is_x86_feature_detected!("fma"),
            "f16c" => std::arch::is_x86_feature_detected!("f16c"),
            "sse4.2" => std::arch::is_x86_feature_detected!("sse4.2"),
            "bmi1" => std::arch::is_x86_feature_detected!("bmi1"),
            "bmi2" => std::arch::is_x86_feature_detected!("bmi2"),
            "lzcnt" => std::arch::is_x86_feature_detected!("lzcnt"),
            _ => false,
        }
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cpu_without_avx2_misses_what_the_fast_build_needs() {
        // An Ivy Bridge: AVX, no AVX2/FMA, F16C.
        let ivy = |f: &str| matches!(f, "avx" | "f16c");
        assert_eq!(
            missing_from(&["avx", "avx2", "fma", "f16c"], ivy).as_deref(),
            Some("AVX2, FMA")
        );
        // A Pentium G: none of them.
        assert_eq!(
            missing_from(&["avx", "avx2", "fma", "f16c"], |_| false).as_deref(),
            Some("AVX, AVX2, FMA, F16C")
        );
        assert_eq!(missing_from(&["avx", "avx2", "fma", "f16c"], |_| true), None);
    }

    #[test]
    fn the_compat_build_runs_anywhere() {
        if cfg!(feature = "compat") && !cfg!(feature = "compat-avx") {
            assert_eq!(missing_cpu_features(), None);
        }
    }
}
