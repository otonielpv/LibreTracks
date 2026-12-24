//! Wire protocol between the app and a speech worker process.
//!
//! Little-endian, one frame per message both ways: `u8 tag, u32 length,
//! length bytes`.
//! - requests: [`OP_LOAD`] (UTF-8 model path), [`OP_VOCABULARY`] (the
//!   downloaded languages' words, `guide_languages::set_downloaded`),
//!   [`OP_DETECT`] and [`OP_TRANSCRIBE`] (16 kHz mono `f32`), [`OP_QUIT`]
//!   (empty);
//! - replies: [`REPLY_OK`] (UTF-8 text; the language code for detect, empty
//!   for load, vocabulary and a guide in Spanish or English) or
//!   [`REPLY_NONE`] (load failed / nothing heard).

use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use libretracks_analysis::Transcriber;

/// Command-line flag that turns the app executable into the speech worker.
pub const WORKER_ARG: &str = "--lt-speech-worker";

pub const OP_LOAD: u8 = 1;
pub const OP_DETECT: u8 = 2;
pub const OP_TRANSCRIBE: u8 = 3;
pub const OP_QUIT: u8 = 4;
pub const OP_VOCABULARY: u8 = 5;
pub const REPLY_OK: u8 = 0;
pub const REPLY_NONE: u8 = 1;

/// Largest frame accepted: 10 minutes of 16 kHz `f32`. Anything bigger is a
/// broken stream, not speech.
pub const MAX_FRAME_BYTES: usize = 16_000 * 4 * 600;
pub fn write_frame(out: &mut impl Write, tag: u8, payload: &[u8]) -> io::Result<()> {
    out.write_all(&[tag])?;
    out.write_all(&(payload.len() as u32).to_le_bytes())?;
    out.write_all(payload)?;
    out.flush()
}

/// `None` on a clean end of stream before a frame starts.
pub fn read_frame(input: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut tag = [0u8; 1];
    match input.read_exact(&mut tag) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut length = [0u8; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {length} bytes"),
        ));
    }
    let mut payload = vec![0u8; length];
    input.read_exact(&mut payload)?;
    Ok(Some((tag[0], payload)))
}

pub fn samples_to_bytes(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

pub fn bytes_to_samples(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// The worker's side: answer requests until [`OP_QUIT`] or end of input.
/// `load` builds the recogniser from the model path.
pub fn serve(
    input: &mut impl Read,
    output: &mut impl Write,
    mut load: impl FnMut(&Path) -> Option<Box<dyn Transcriber>>,
) -> io::Result<()> {
    let mut recogniser: Option<Box<dyn Transcriber>> = None;
    while let Some((op, payload)) = read_frame(input)? {
        match op {
            OP_LOAD => {
                let path = PathBuf::from(String::from_utf8_lossy(&payload).into_owned());
                recogniser = load(&path);
                let tag = if recogniser.is_some() { REPLY_OK } else { REPLY_NONE };
                write_frame(output, tag, &[])?;
            }
            OP_DETECT => {
                let code = recogniser
                    .as_mut()
                    .and_then(|r| r.detect_language(&bytes_to_samples(&payload)));
                write_frame(output, REPLY_OK, code.unwrap_or_default().as_bytes())?;
            }
            OP_TRANSCRIBE => {
                let text = recogniser
                    .as_mut()
                    .and_then(|r| r.transcribe(&bytes_to_samples(&payload)));
                match text {
                    Some(text) => write_frame(output, REPLY_OK, text.as_bytes())?,
                    None => write_frame(output, REPLY_NONE, &[])?,
                }
            }
            OP_VOCABULARY => {
                libretracks_core::guide_languages::set_downloaded(&String::from_utf8_lossy(&payload));
                write_frame(output, REPLY_OK, &[])?;
            }
            OP_QUIT => break,
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unknown request {other}"),
                ))
            }
        }
    }
    Ok(())
}

/// Entry point of a worker process: answers requests on stdin/stdout until
/// told to quit. Both the app (started with [`WORKER_ARG`]) and the
/// compatible `lt-speech-worker` binary run this.
pub fn run_worker() {
    #[cfg(windows)]
    suppress_crash_dialogs();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = BufReader::new(stdin.lock());
    let mut output = io::BufWriter::new(stdout.lock());
    let _ = serve(&mut input, &mut output, |model| {
        crate::WhisperTranscriber::load(model, Box::new(|| false))
            .map(|t| Box::new(t) as Box<dyn Transcriber>)
    });
}

/// A crash in the worker must not put a "stopped working" dialog in front of
/// the user: the app reports it itself.
#[cfg(windows)]
fn suppress_crash_dialogs() {
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Echo;
    impl Transcriber for Echo {
        fn detect_language(&mut self, _speech: &[f32]) -> Option<String> {
            Some("uk".into())
        }
        fn transcribe(&mut self, speech: &[f32]) -> Option<String> {
            (!speech.is_empty()).then(|| format!("{} samples", speech.len()))
        }
    }

    fn requests(frames: &[(u8, Vec<u8>)]) -> Cursor<Vec<u8>> {
        let mut bytes = Vec::new();
        for (tag, payload) in frames {
            write_frame(&mut bytes, *tag, payload).unwrap();
        }
        Cursor::new(bytes)
    }

    fn replies(bytes: Vec<u8>) -> Vec<(u8, Vec<u8>)> {
        let mut cursor = Cursor::new(bytes);
        let mut out = Vec::new();
        while let Some(frame) = read_frame(&mut cursor).unwrap() {
            out.push(frame);
        }
        out
    }

    #[test]
    fn the_worker_answers_load_detect_and_transcribe_in_order() {
        let mut input = requests(&[
            (OP_LOAD, b"model.bin".to_vec()),
            (OP_VOCABULARY, b"{}".to_vec()),
            (OP_DETECT, samples_to_bytes(&[0.0; 4])),
            (OP_TRANSCRIBE, samples_to_bytes(&[0.1, 0.2, 0.3])),
            (OP_TRANSCRIBE, Vec::new()),
            (OP_QUIT, Vec::new()),
            // Never read: the worker stopped at QUIT.
            (OP_TRANSCRIBE, samples_to_bytes(&[0.1])),
        ]);
        let mut output = Vec::new();
        let mut loaded = None;
        serve(&mut input, &mut output, |path| {
            loaded = Some(path.to_path_buf());
            Some(Box::new(Echo))
        })
        .unwrap();
        assert_eq!(loaded.as_deref(), Some(Path::new("model.bin")));
        assert_eq!(
            replies(output),
            vec![
                (REPLY_OK, Vec::new()),
                (REPLY_OK, Vec::new()),
                (REPLY_OK, b"uk".to_vec()),
                (REPLY_OK, b"3 samples".to_vec()),
                (REPLY_NONE, Vec::new()),
            ]
        );
    }

    #[test]
    fn a_model_that_does_not_load_is_reported_and_transcribes_nothing() {
        let mut input = requests(&[
            (OP_LOAD, b"broken.bin".to_vec()),
            (OP_TRANSCRIBE, samples_to_bytes(&[0.1])),
        ]);
        let mut output = Vec::new();
        serve(&mut input, &mut output, |_| None).unwrap();
        assert_eq!(
            replies(output),
            vec![(REPLY_NONE, Vec::new()), (REPLY_NONE, Vec::new())]
        );
    }

    #[test]
    fn samples_survive_the_wire_exactly() {
        let samples = [0.0, -1.0, 1.0, 0.123_456_79, f32::MIN_POSITIVE];
        assert_eq!(bytes_to_samples(&samples_to_bytes(&samples)), samples);
    }

    #[test]
    fn an_oversized_frame_is_rejected_instead_of_allocated() {
        let mut bytes = vec![OP_TRANSCRIBE];
        bytes.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_frame(&mut Cursor::new(bytes)).is_err());
    }
}
