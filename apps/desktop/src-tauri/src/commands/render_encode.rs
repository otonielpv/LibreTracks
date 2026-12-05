//! File types of "Renderizar audio" besides WAV (issue LIB-9).
//!
//! The engine only writes WAV. FLAC and MP3 are encoded here from that WAV,
//! after the render: the same code on every platform, because Android and iOS
//! ship the engine without FFmpeg. Both encoders stream the WAV in chunks, so
//! a whole-session render does not have to fit in memory.
//!
//! - FLAC: `flacenc` (pure Rust), 16 or 24 bit. A float WAV is not lossless
//!   in FLAC, so a FLAC render asks the engine for 24-bit instead.
//! - MP3: LAME (`mp3lame-encoder`), CBR, from a float WAV so the only
//!   quantisation is LAME's own. MPEG audio stops at 48 kHz: higher rates are
//!   rendered at 44.1 or 48 kHz instead (see [`mp3_sample_rate`]).

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use flacenc::component::{BitRepr, StreamInfo};
use flacenc::error::Verify;
use flacenc::source::{Context, Fill, FrameBuf};
use lt_audio_engine_v2::RenderSampleFormat;
use serde::Deserialize;

/// The file the user gets (or, for stems, every file inside the zip).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RenderFileType {
    #[default]
    Wav,
    Flac,
    Mp3,
}

impl RenderFileType {
    pub fn extension(self) -> &'static str {
        match self {
            RenderFileType::Wav => "wav",
            RenderFileType::Flac => "flac",
            RenderFileType::Mp3 => "mp3",
        }
    }

    /// Label of the save dialog's filter.
    pub fn filter_label(self) -> &'static str {
        match self {
            RenderFileType::Wav => "Wave Audio",
            RenderFileType::Flac => "FLAC Audio",
            RenderFileType::Mp3 => "MP3 Audio",
        }
    }

    /// The WAV the engine is asked for, given the format the user chose.
    pub fn engine_format(self, chosen: RenderSampleFormat) -> RenderSampleFormat {
        match (self, chosen) {
            (RenderFileType::Wav, format) => format,
            (RenderFileType::Flac, RenderSampleFormat::Float32) => RenderSampleFormat::Pcm24,
            (RenderFileType::Flac, format) => format,
            (RenderFileType::Mp3, _) => RenderSampleFormat::Float32,
        }
    }
}

/// MP3 bitrates offered, in kbps. CBR: every player and every DAW agrees on
/// the length of a CBR file.
pub const MP3_BITRATES: [u32; 4] = [128, 192, 256, 320];
pub const DEFAULT_MP3_BITRATE: u32 = 320;

/// The rate an MP3 render runs at: MPEG-1/2/2.5 rates only, so 88.2 kHz and
/// up fall back to the base rate of their family.
pub fn mp3_sample_rate(rate: u32) -> u32 {
    const MPEG_RATES: [u32; 9] = [8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000];
    if MPEG_RATES.contains(&rate) {
        rate
    } else if rate % 11025 == 0 {
        44100
    } else {
        48000
    }
}

#[derive(Debug)]
pub enum EncodeError {
    Cancelled,
    Failed(String),
}

impl From<std::io::Error> for EncodeError {
    fn from(error: std::io::Error) -> Self {
        EncodeError::Failed(error.to_string())
    }
}

impl From<hound::Error> for EncodeError {
    fn from(error: hound::Error) -> Self {
        EncodeError::Failed(error.to_string())
    }
}

/// Frames read from the WAV per step: also how often progress and cancel are
/// looked at.
const CHUNK_FRAMES: usize = 8192;
/// FLAC's usual block size (the reference encoder's default).
const FLAC_BLOCK: usize = 4096;

/// Encode the engine's WAV at `wav` into `out`. `progress` gets the fraction
/// of this file done and returns false to cancel; `out` is removed then and on
/// any error.
pub fn encode_wav(
    wav: &Path,
    out: &Path,
    file_type: RenderFileType,
    mp3_bitrate: u32,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<(), EncodeError> {
    let result = match file_type {
        RenderFileType::Wav => std::fs::copy(wav, out).map(|_| ()).map_err(EncodeError::from),
        RenderFileType::Flac => encode_flac(wav, out, progress),
        RenderFileType::Mp3 => encode_mp3(wav, out, mp3_bitrate, progress),
    };
    if result.is_err() {
        let _ = std::fs::remove_file(out);
    }
    result
}

fn encode_flac(wav: &Path, out: &Path, progress: &mut dyn FnMut(f64) -> bool) -> Result<(), EncodeError> {
    let mut reader = hound::WavReader::open(wav)?;
    let spec = reader.spec();
    if spec.sample_format != hound::SampleFormat::Int || !(spec.bits_per_sample == 16 || spec.bits_per_sample == 24) {
        return Err(EncodeError::Failed("FLAC needs a 16 or 24-bit WAV".into()));
    }
    let channels = usize::from(spec.channels);
    let bits = usize::from(spec.bits_per_sample);
    let total_frames = reader.duration() as usize;
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, error)| EncodeError::Failed(error.to_string()))?;
    let mut info = StreamInfo::new(spec.sample_rate as usize, channels, bits)
        .map_err(|error| EncodeError::Failed(error.to_string()))?;

    let mut file = BufWriter::new(File::create(out)?);
    // "fLaC", then STREAMINFO as the last (only) metadata block. Its sizes,
    // length and MD5 are known only at the end: written now as a placeholder
    // of the right size and rewritten in place afterwards.
    file.write_all(b"fLaC")?;
    let info_at = 4u64;
    write_stream_info(&mut file, &info)?;

    let mut buffer = FrameBuf::with_size(channels, FLAC_BLOCK)
        .map_err(|error| EncodeError::Failed(error.to_string()))?;
    let mut context = Context::new(bits, channels);
    let mut block = Vec::with_capacity(FLAC_BLOCK * channels);
    let mut samples = reader.samples::<i32>();
    let mut frame_number = 0usize;
    let mut done_frames = 0usize;
    loop {
        block.clear();
        for sample in samples.by_ref().take(FLAC_BLOCK * channels) {
            block.push(sample?);
        }
        if block.is_empty() {
            break;
        }
        let whole = block.len() - block.len() % channels;
        block.truncate(whole);
        if block.is_empty() {
            break;
        }
        buffer
            .fill_interleaved(&block)
            .and_then(|()| context.fill_interleaved(&block))
            .map_err(|error| EncodeError::Failed(error.to_string()))?;
        let frame = flacenc::encode_fixed_size_frame(&config, &buffer, frame_number, &info)
            .map_err(|error| EncodeError::Failed(error.to_string()))?;
        info.update_frame_info(&frame);
        let mut sink = flacenc::bitsink::ByteSink::new();
        frame
            .write(&mut sink)
            .map_err(|error| EncodeError::Failed(error.to_string()))?;
        file.write_all(sink.as_slice())?;
        frame_number += 1;
        done_frames += block.len() / channels;
        if frame_number % (CHUNK_FRAMES / FLAC_BLOCK).max(1) == 0
            && !progress(fraction(done_frames, total_frames))
        {
            drop(file);
            return Err(EncodeError::Cancelled);
        }
    }
    // A fixed-blocksize stream states min = max = the block size even though
    // the last block is shorter (the reference encoder does; symphonia, and
    // so the app's own decoder, refuses the stream otherwise).
    info.set_block_sizes(FLAC_BLOCK, FLAC_BLOCK)
        .map_err(|error| EncodeError::Failed(error.to_string()))?;
    info.set_md5_digest(&context.md5_digest());
    info.set_total_samples(context.total_samples());
    let mut file = file.into_inner().map_err(|error| EncodeError::Failed(error.to_string()))?;
    file.seek(SeekFrom::Start(info_at))?;
    write_stream_info(&mut file, &info)?;
    file.sync_all()?;
    progress(1.0);
    Ok(())
}

/// Metadata block header (last block, type 0 = STREAMINFO, 34 bytes) and the
/// STREAMINFO itself.
fn write_stream_info(out: &mut impl Write, info: &StreamInfo) -> Result<(), EncodeError> {
    let mut sink = flacenc::bitsink::ByteSink::new();
    info.write(&mut sink)
        .map_err(|error| EncodeError::Failed(error.to_string()))?;
    let bytes = sink.as_slice();
    if bytes.len() != 34 {
        return Err(EncodeError::Failed(format!("unexpected STREAMINFO size {}", bytes.len())));
    }
    out.write_all(&[0x80, 0, 0, 34])?;
    out.write_all(bytes)?;
    Ok(())
}

fn encode_mp3(
    wav: &Path,
    out: &Path,
    bitrate: u32,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<(), EncodeError> {
    use mp3lame_encoder::{Bitrate, Builder, FlushGap, InterleavedPcm, MonoPcm, Quality};

    let mut reader = hound::WavReader::open(wav)?;
    let spec = reader.spec();
    let channels = usize::from(spec.channels);
    if channels != 1 && channels != 2 {
        return Err(EncodeError::Failed("MP3 needs a mono or stereo WAV".into()));
    }
    let total_frames = reader.duration() as usize;
    let lame_error = |error: &dyn std::fmt::Display| EncodeError::Failed(format!("LAME: {error}"));
    let mut builder = Builder::new().ok_or_else(|| EncodeError::Failed("LAME: out of memory".into()))?;
    builder.set_num_channels(channels as u8).map_err(|e| lame_error(&e))?;
    builder.set_sample_rate(spec.sample_rate).map_err(|e| lame_error(&e))?;
    let brate = match bitrate {
        128 => Bitrate::Kbps128,
        192 => Bitrate::Kbps192,
        256 => Bitrate::Kbps256,
        _ => Bitrate::Kbps320,
    };
    builder.set_brate(brate).map_err(|e| lame_error(&e))?;
    // LAME's recommended setting: indistinguishable from q=0 at a fraction of
    // the time, which matters on a phone.
    builder.set_quality(Quality::NearBest).map_err(|e| lame_error(&e))?;
    // CBR needs no Xing/Info frame, and writing one would mean patching the
    // start of the file afterwards.
    builder.set_to_write_vbr_tag(false).map_err(|e| lame_error(&e))?;
    let mut encoder = builder.build().map_err(|e| lame_error(&e))?;

    let mut file = BufWriter::new(File::create(out)?);
    let mut input = Vec::with_capacity(CHUNK_FRAMES * channels);
    let mut encoded = Vec::new();
    let mut done_frames = 0usize;
    let is_float = spec.sample_format == hound::SampleFormat::Float;
    let int_scale = 1.0 / (1u64 << (spec.bits_per_sample.saturating_sub(1))) as f32;
    let chunk = CHUNK_FRAMES * channels;
    // The engine sends float; an integer WAV is read too, scaled to [-1, 1].
    let mut next_chunk: Box<dyn FnMut(&mut Vec<f32>) -> Result<(), hound::Error> + '_> = if is_float {
        let mut samples = reader.samples::<f32>();
        Box::new(move |buffer| {
            for sample in samples.by_ref().take(chunk) {
                buffer.push(sample?);
            }
            Ok(())
        })
    } else {
        let mut samples = reader.samples::<i32>();
        Box::new(move |buffer| {
            for sample in samples.by_ref().take(chunk) {
                buffer.push(sample? as f32 * int_scale);
            }
            Ok(())
        })
    };
    loop {
        input.clear();
        next_chunk(&mut input)?;
        input.truncate(input.len() - input.len() % channels);
        if input.is_empty() {
            break;
        }
        encoded.clear();
        encoded.reserve(mp3lame_encoder::max_required_buffer_size(input.len() / channels));
        if channels == 2 {
            encoder.encode_to_vec(InterleavedPcm(&input), &mut encoded)
        } else {
            encoder.encode_to_vec(MonoPcm(&input), &mut encoded)
        }
        .map_err(|e| lame_error(&e))?;
        file.write_all(&encoded)?;
        done_frames += input.len() / channels;
        if !progress(fraction(done_frames, total_frames)) {
            drop(file);
            return Err(EncodeError::Cancelled);
        }
    }
    encoded.clear();
    encoded.reserve(7200);
    encoder.flush_to_vec::<FlushGap>(&mut encoded).map_err(|e| lame_error(&e))?;
    file.write_all(&encoded)?;
    file.into_inner()
        .map_err(|error| EncodeError::Failed(error.to_string()))?
        .sync_all()?;
    progress(1.0);
    Ok(())
}

fn fraction(done: usize, total: usize) -> f64 {
    if total == 0 { 1.0 } else { (done as f64 / total as f64).min(1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_wav(path: &Path, channels: u16, rate: u32, format: RenderSampleFormat, frames: usize) -> Vec<i32> {
        let (bits, sample_format) = match format {
            RenderSampleFormat::Pcm16 => (16, hound::SampleFormat::Int),
            RenderSampleFormat::Pcm24 => (24, hound::SampleFormat::Int),
            RenderSampleFormat::Float32 => (32, hound::SampleFormat::Float),
        };
        let spec = hound::WavSpec { channels, sample_rate: rate, bits_per_sample: bits, sample_format };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        let mut ints = Vec::new();
        for i in 0..frames {
            for ch in 0..channels {
                let x = 0.5 * ((i as f32 * 0.01 + f32::from(ch)) * std::f32::consts::TAU).sin();
                match format {
                    RenderSampleFormat::Float32 => writer.write_sample(x).unwrap(),
                    _ => {
                        let q = (x * ((1 << (bits - 1)) - 1) as f32) as i32;
                        ints.push(q);
                        writer.write_sample(q).unwrap();
                    }
                }
            }
        }
        writer.finalize().unwrap();
        ints
    }

    /// Decode with symphonia, the decoder the app already uses for imports.
    fn decode(path: &Path) -> (u32, usize, Vec<i32>, Vec<f32>) {
        use symphonia::core::audio::SampleBuffer;
        use symphonia::core::codecs::DecoderOptions;
        use symphonia::core::formats::FormatOptions;
        use symphonia::core::io::MediaSourceStream;
        use symphonia::core::meta::MetadataOptions;
        use symphonia::core::probe::Hint;
        let file = File::open(path).unwrap();
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        hint.with_extension(path.extension().unwrap().to_str().unwrap());
        let probed = symphonia::default::get_probe()
            .format(&hint, stream, &FormatOptions::default(), &MetadataOptions::default())
            .unwrap();
        let mut format = probed.format;
        let track = format.default_track().unwrap().clone();
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions { verify: true })
            .unwrap();
        let rate = track.codec_params.sample_rate.unwrap();
        let channels = track.codec_params.channels.unwrap().count();
        let (mut ints, mut floats) = (Vec::new(), Vec::new());
        while let Ok(packet) = format.next_packet() {
            let decoded = decoder.decode(&packet).unwrap();
            let mut ib = SampleBuffer::<i32>::new(decoded.capacity() as u64, *decoded.spec());
            ib.copy_interleaved_ref(decoded.clone());
            ints.extend_from_slice(ib.samples());
            let mut fb = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
            fb.copy_interleaved_ref(decoded);
            floats.extend_from_slice(fb.samples());
        }
        (rate, channels, ints, floats)
    }

    #[test]
    fn flac_is_lossless_for_16_and_24_bit() {
        let dir = tempfile::tempdir().unwrap();
        for (format, bits) in [(RenderSampleFormat::Pcm16, 16), (RenderSampleFormat::Pcm24, 24)] {
            for channels in [1u16, 2] {
                let wav = dir.path().join("in.wav");
                let flac = dir.path().join("out.flac");
                // Not a multiple of the block size: the last frame is short.
                let source = write_test_wav(&wav, channels, 44100, format, 10_000);
                encode_wav(&wav, &flac, RenderFileType::Flac, 0, &mut |_| true).unwrap();
                let (rate, decoded_channels, ints, _) = decode(&flac);
                assert_eq!((rate, decoded_channels), (44100, usize::from(channels)));
                // symphonia scales to i32 full range: shift back.
                let back: Vec<i32> = ints.iter().map(|s| s >> (32 - bits)).collect();
                assert_eq!(back, source, "{bits}-bit, {channels} ch");
            }
        }
    }

    #[test]
    fn flac_refuses_a_float_wav() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("in.wav");
        let flac = dir.path().join("out.flac");
        write_test_wav(&wav, 2, 48000, RenderSampleFormat::Float32, 100);
        assert!(encode_wav(&wav, &flac, RenderFileType::Flac, 0, &mut |_| true).is_err());
        assert!(!flac.exists());
    }

    #[test]
    fn mp3_keeps_rate_channels_and_length() {
        let dir = tempfile::tempdir().unwrap();
        for channels in [1u16, 2] {
            let wav = dir.path().join("in.wav");
            let mp3 = dir.path().join("out.mp3");
            write_test_wav(&wav, channels, 48000, RenderSampleFormat::Float32, 48000);
            encode_wav(&wav, &mp3, RenderFileType::Mp3, 192, &mut |_| true).unwrap();
            let (rate, decoded_channels, _, floats) = decode(&mp3);
            assert_eq!((rate, decoded_channels), (48000, usize::from(channels)));
            let frames = floats.len() / usize::from(channels);
            // Encoder delay and padding add a few frames, never remove audio.
            assert!((48000..48000 + 4 * 1152).contains(&frames), "{frames} frames");
            let peak = floats.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!((0.4..0.6).contains(&peak), "peak {peak}");
            // 1 s at 192 kbps CBR.
            let size = std::fs::metadata(&mp3).unwrap().len();
            assert!((20_000..30_000).contains(&size), "{size} bytes");
        }
    }

    #[test]
    fn cancelling_removes_the_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("in.wav");
        write_test_wav(&wav, 2, 48000, RenderSampleFormat::Pcm24, 100_000);
        for (file_type, name) in [(RenderFileType::Flac, "out.flac"), (RenderFileType::Mp3, "out.mp3")] {
            let out = dir.path().join(name);
            let result = encode_wav(&wav, &out, file_type, 320, &mut |_| false);
            assert!(matches!(result, Err(EncodeError::Cancelled)), "{name}");
            assert!(!out.exists(), "{name}");
        }
    }

    #[test]
    fn mp3_rates_stay_within_mpeg() {
        assert_eq!(mp3_sample_rate(44100), 44100);
        assert_eq!(mp3_sample_rate(48000), 48000);
        assert_eq!(mp3_sample_rate(88200), 44100);
        assert_eq!(mp3_sample_rate(96000), 48000);
        assert_eq!(mp3_sample_rate(192000), 48000);
    }

    #[test]
    fn engine_format_per_file_type() {
        use RenderSampleFormat::*;
        assert_eq!(RenderFileType::Wav.engine_format(Float32), Float32);
        assert_eq!(RenderFileType::Flac.engine_format(Float32), Pcm24);
        assert_eq!(RenderFileType::Flac.engine_format(Pcm16), Pcm16);
        assert_eq!(RenderFileType::Mp3.engine_format(Pcm16), Float32);
    }
}
