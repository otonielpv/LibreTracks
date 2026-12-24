//! The recogniser on real audio, to check a language or the model:
//!
//! ```text
//! LT_SPEECH_MODEL=<ggml-base-q5_1.bin> LT_GUIDES=<dir> \
//!   cargo test --release -p libretracks-speech --test real_guides -- --ignored --nocapture
//! ```
//!
//! `<dir>` holds guide tracks as 16 kHz mono 16-bit WAVs (44-byte header),
//! and optionally `<name>.txt` with the expected labels, one line per
//! announcement (`chorus`, `verse_2`, `verse_1 drums_in`); without it,
//! everything heard is printed.

use libretracks_analysis::{analyze_guide, Transcriber};
use libretracks_speech::WhisperTranscriber;

/// Shows the language the recogniser settled on.
struct Noted<'a>(&'a mut WhisperTranscriber, String);

impl Transcriber for Noted<'_> {
    fn detect_language(&mut self, speech: &[f32]) -> Option<String> {
        let code = self.0.detect_language(speech);
        self.1 = code.clone().unwrap_or_else(|| "es/en".into());
        code
    }
    fn transcribe(&mut self, speech: &[f32]) -> Option<String> {
        self.0.transcribe(speech)
    }
}

#[test]
#[ignore]
fn real_guides_are_understood() {
    let model = std::env::var("LT_SPEECH_MODEL").expect("LT_SPEECH_MODEL");
    let dir = std::env::var("LT_GUIDES").expect("LT_GUIDES");
    let only = std::env::var("LT_ONLY").unwrap_or_default();
    let mut whisper =
        WhisperTranscriber::load(model.as_ref(), Box::new(|| false)).expect("model");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "wav"))
        .filter(|path| {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            only.is_empty() || only.split(',').any(|wanted| wanted == name)
        })
        .collect();
    files.sort();
    for path in files {
        let samples: Vec<f32> = std::fs::read(&path).unwrap()[44..]
            .chunks_exact(2)
            .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
            .collect();
        let expected: Vec<String> = std::fs::read_to_string(path.with_extension("txt"))
            .map(|text| text.lines().map(str::to_string).collect())
            .unwrap_or_default();
        let started = std::time::Instant::now();
        let mut noted = Noted(&mut whisper, String::new());
        let analysis = analyze_guide(&samples, 16_000, &[], Some(&mut noted));
        // A count said slowly is several announcements: it is not compared.
        let is_label = |label: &String| !label.contains("count");
        let expected: Vec<String> = expected.into_iter().filter(is_label).collect();
        let heard: Vec<(String, Option<String>)> = analysis
            .announcements
            .iter()
            .map(|announcement| &analysis.groups[announcement.group])
            .map(|group| (group.labels.join(" "), group.transcript.clone()))
            .filter(|(labels, _)| is_label(labels))
            .collect();
        if expected.is_empty() {
            // Nothing to compare with: show it all.
            println!("{} lang={}", path.file_stem().unwrap().to_string_lossy(), noted.1);
            for announcement in &analysis.announcements {
                let group = &analysis.groups[announcement.group];
                println!("      {:7.2} {:?} {:?}", announcement.start_seconds, group.labels, group.transcript);
            }
            continue;
        }
        let mut right = 0;
        let mut wrong = Vec::new();
        for index in 0..expected.len().max(heard.len()) {
            let want = expected.get(index).map_or("-", String::as_str);
            let (labels, text) = heard.get(index).cloned().unwrap_or_default();
            if labels == want {
                right += 1;
            } else {
                wrong.push(format!("{want} <- {labels:?} {text:?}"));
            }
        }
        println!(
            "{:<6} lang={:<6} {right}/{} ({} heard) {:.1}s",
            path.file_stem().unwrap().to_string_lossy(),
            noted.1,
            expected.len(),
            heard.len(),
            started.elapsed().as_secs_f64()
        );
        for line in wrong {
            println!("      {line}");
        }
    }
}
