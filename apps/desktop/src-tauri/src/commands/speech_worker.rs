//! whisper.cpp in a child process, so nothing it does can close the app.
//!
//! Twice a Whisper build closed LibreTracks the moment "Analizar canción"
//! reached the guide: 1.17.0 shipped AVX-512, and on CPUs without AVX2 the
//! fixed x86 baseline does the same (0xc000001d, an illegal instruction).
//! Neither can be caught in-process, and neither can a `GGML_ASSERT` (it
//! calls `abort`). So on desktop the app starts ITSELF with
//! [`WORKER_ARG`], hands that process the model and the speech, and reads the
//! text back. If the process dies, the analysis carries on with the voice
//! clips and the reason goes to errors.log.
//!
//! The wire format is in `libretracks_speech::protocol`.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use libretracks_analysis::Transcriber;
pub use libretracks_speech::protocol::{run_worker, WORKER_ARG};
use libretracks_speech::protocol::{
    read_frame, samples_to_bytes, write_frame, OP_DETECT, OP_LOAD, OP_QUIT, OP_TRANSCRIBE, OP_VOCABULARY,
    REPLY_OK,
};

use super::speech::SpeechUnavailable;

/// Loading the 57 MB model takes well under a second; a slow disk, seconds.
const LOAD_TIMEOUT: Duration = Duration::from_secs(90);
/// One announcement takes ~0.5-3 s on a recent CPU and the full 30 s window
/// up to ~30 s on an old one. Past this the worker is hung: kill it.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(240);
/// How often a wait checks the cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(100);
/// Lines of the worker's stderr (whisper.cpp's own log) kept for errors.log.
const STDERR_TAIL_LINES: usize = 25;

/// File names of the compatible workers, installed next to the app
/// executable by the bundle (`bundle.externalBin`): whisper.cpp with AVX
/// only, and with no x86 extension at all.
const AVX_WORKER_NAME: &str = if cfg!(windows) {
    "lt-speech-worker-avx.exe"
} else {
    "lt-speech-worker-avx"
};
const BASIC_WORKER_NAME: &str = if cfg!(windows) {
    "lt-speech-worker.exe"
} else {
    "lt-speech-worker"
};

/// The compatible worker for a CPU that cannot run the fast build: the AVX
/// one when the CPU has AVX (twice as fast), else the basic one. `None` if
/// neither is installed.
pub(crate) fn compat_worker_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    pick_compat_worker(libretracks_speech::cpu_has_avx(), |name| {
        let path = dir.join(name);
        path.is_file().then_some(path)
    })
}

fn pick_compat_worker(
    has_avx: bool,
    installed: impl Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    has_avx
        .then(|| installed(AVX_WORKER_NAME))
        .flatten()
        .or_else(|| installed(BASIC_WORKER_NAME))
}

enum Wait {
    Reply(u8, Vec<u8>),
    Cancelled,
    Failed(String),
}

/// The app's side: a [`Transcriber`] that forwards to the worker process.
pub(crate) struct WorkerTranscriber {
    child: Child,
    stdin: Option<ChildStdin>,
    replies: Receiver<io::Result<Option<(u8, Vec<u8>)>>>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    cancelled: Box<dyn Fn() -> bool + Send>,
    failed: bool,
}

impl WorkerTranscriber {
    /// Start the app executable as the worker and load `model` in it.
    pub(crate) fn start(
        model: &Path,
        cancelled: Box<dyn Fn() -> bool + Send>,
    ) -> Result<Self, SpeechUnavailable> {
        let command = match libretracks_speech::missing_cpu_features_for_fast_build() {
            // The app carries the fast build: run a copy of itself.
            None => {
                let exe = std::env::current_exe().map_err(|error| {
                    crate::infra::error_log::write_error(&format!(
                        "speech: no executable path: {error}"
                    ));
                    SpeechUnavailable::Crashed
                })?;
                let mut command = Command::new(exe);
                command.arg(WORKER_ARG);
                command
            }
            // An older CPU: the compatible worker shipped beside the app.
            Some(missing) => match compat_worker_path() {
                Some(worker) => {
                    crate::infra::crash_report::breadcrumb(&format!(
                        "speech: CPU lacks {missing}; using the compatible worker"
                    ));
                    Command::new(worker)
                }
                None => {
                    crate::infra::error_log::write_error(&format!(
                        "speech: this CPU lacks {missing} and the compatible worker is                          missing; the guide is read with the voice clips"
                    ));
                    return Err(SpeechUnavailable::Cpu);
                }
            },
        };
        Self::start_with(command, model, cancelled)
    }

    /// [`Self::start`] with any worker command (tests use a fake one).
    pub(crate) fn start_with(
        mut command: Command,
        model: &Path,
        cancelled: Box<dyn Fn() -> bool + Send>,
    ) -> Result<Self, SpeechUnavailable> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        crate::infra::crash_report::breadcrumb("speech: starting worker");
        let mut child = command.spawn().map_err(|error| {
            crate::infra::error_log::write_error(&format!(
                "speech: could not start the worker: {error}"
            ));
            SpeechUnavailable::Crashed
        })?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let (sender, replies) = mpsc::channel();
        if let Some(mut stdout) = stdout {
            std::thread::spawn(move || loop {
                let frame = read_frame(&mut stdout);
                let end = !matches!(frame, Ok(Some(_)));
                if sender.send(frame).is_err() || end {
                    break;
                }
            });
        }
        let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(stderr) = stderr {
            let tail = Arc::clone(&stderr_tail);
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let mut tail = tail.lock().unwrap_or_else(|p| p.into_inner());
                    if tail.len() == STDERR_TAIL_LINES {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
            });
        }

        let mut worker = Self {
            child,
            stdin,
            replies,
            stderr_tail,
            cancelled,
            failed: false,
        };
        let path = model.to_string_lossy().into_owned();
        match worker.request(OP_LOAD, path.as_bytes(), LOAD_TIMEOUT) {
            Some((REPLY_OK, _)) => {
                crate::infra::crash_report::breadcrumb("speech: worker ready");
                // It is another process: it only knows the built-in languages.
                let vocabulary = libretracks_core::guide_languages::downloaded();
                if !vocabulary.is_empty() {
                    let _ = worker.request(OP_VOCABULARY, vocabulary.as_bytes(), LOAD_TIMEOUT);
                }
                Ok(worker)
            }
            Some(_) => {
                crate::infra::error_log::write_error(&format!(
                    "speech: the worker could not load the model {path}"
                ));
                Err(SpeechUnavailable::Crashed)
            }
            None => Err(SpeechUnavailable::Crashed),
        }
    }

    /// The worker died, hung or misbehaved at some point: its later answers
    /// were `None`, so the guide must be read again without it.
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    /// Send one request and wait for its reply. `None` = no usable reply
    /// (cancelled, or the worker failed; then `failed` is set and the reason
    /// logged).
    fn request(&mut self, op: u8, payload: &[u8], timeout: Duration) -> Option<(u8, Vec<u8>)> {
        if self.failed || (self.cancelled)() {
            return None;
        }
        let sent = match self.stdin.as_mut() {
            Some(stdin) => write_frame(stdin, op, payload),
            None => Err(io::Error::new(io::ErrorKind::BrokenPipe, "no stdin")),
        };
        if let Err(error) = sent {
            self.fail(&format!("could not write to it ({error})"));
            return None;
        }
        match self.wait(timeout) {
            Wait::Reply(tag, body) => Some((tag, body)),
            Wait::Cancelled => {
                // A recognition in progress cannot be interrupted: stop the
                // process instead of waiting for it.
                let _ = self.child.kill();
                self.failed = true;
                None
            }
            Wait::Failed(reason) => {
                self.fail(&reason);
                None
            }
        }
    }

    fn wait(&mut self, timeout: Duration) -> Wait {
        let started = Instant::now();
        loop {
            match self.replies.recv_timeout(CANCEL_POLL) {
                Ok(Ok(Some((tag, body)))) => return Wait::Reply(tag, body),
                Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => {
                    return Wait::Failed("it closed".into())
                }
                Ok(Err(error)) => return Wait::Failed(format!("unreadable reply ({error})")),
                Err(RecvTimeoutError::Timeout) => {
                    if (self.cancelled)() {
                        return Wait::Cancelled;
                    }
                    if started.elapsed() >= timeout {
                        return Wait::Failed(format!(
                            "no reply in {} s",
                            timeout.as_secs()
                        ));
                    }
                }
            }
        }
    }

    fn fail(&mut self, reason: &str) {
        self.failed = true;
        let _ = self.child.kill();
        let status = wait_briefly(&mut self.child)
            .map(describe_exit)
            .unwrap_or_else(|| "still running, killed".into());
        // Give the stderr reader a moment to collect the last lines.
        std::thread::sleep(Duration::from_millis(50));
        let tail = {
            let tail = self.stderr_tail.lock().unwrap_or_else(|p| p.into_inner());
            tail.iter().cloned().collect::<Vec<_>>().join("\n  ")
        };
        let message = format!(
            "speech: the recognition worker failed: {reason}; exit {status}; \
             the guide is read with the voice clips{}",
            if tail.is_empty() {
                String::new()
            } else {
                format!("\n  {tail}")
            }
        );
        crate::infra::crash_report::breadcrumb(&message);
        crate::infra::error_log::write_error(&message);
    }
}

impl Transcriber for WorkerTranscriber {
    fn detect_language(&mut self, speech: &[f32]) -> Option<String> {
        if speech.is_empty() {
            return None;
        }
        let (_, code) = self.request(OP_DETECT, &samples_to_bytes(speech), REQUEST_TIMEOUT)?;
        String::from_utf8(code).ok().filter(|code| !code.is_empty())
    }

    fn transcribe(&mut self, speech: &[f32]) -> Option<String> {
        if speech.is_empty() {
            return None;
        }
        match self.request(OP_TRANSCRIBE, &samples_to_bytes(speech), REQUEST_TIMEOUT)? {
            (REPLY_OK, text) => {
                let text = String::from_utf8_lossy(&text).trim().to_string();
                (!text.is_empty()).then_some(text)
            }
            _ => None,
        }
    }
}

impl Drop for WorkerTranscriber {
    fn drop(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = write_frame(&mut stdin, OP_QUIT, &[]);
        }
        if wait_briefly(&mut self.child).is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn wait_briefly(child: &mut Child) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => return None,
        }
    }
}

/// An exit status as a person debugging it wants it: Windows NTSTATUS codes
/// in hex (0xc000001d = illegal instruction), signals by number elsewhere.
fn describe_exit(status: std::process::ExitStatus) -> String {
    if let Some(code) = status.code() {
        let hex = code as u32;
        let meaning = match hex {
            0xC000_001D => " (illegal instruction: CPU too old for this build)",
            0xC000_0005 => " (access violation)",
            0xC000_0409 => " (abort / stack buffer overrun)",
            0xC000_00FD => " (stack overflow)",
            3 => " (abort)",
            _ => "",
        };
        return if hex >= 0xC000_0000 {
            format!("0x{hex:08x}{meaning}")
        } else {
            format!("{code}{meaning}")
        };
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            let meaning = match signal {
                4 => " (SIGILL: CPU too old for this build)",
                6 => " (SIGABRT)",
                11 => " (SIGSEGV)",
                _ => "",
            };
            return format!("signal {signal}{meaning}");
        }
    }
    "unknown".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_speech::protocol::bytes_to_samples;

    #[test]
    fn an_avx_cpu_gets_the_avx_worker_and_an_older_one_the_basic_one() {
        let both = |name: &str| Some(PathBuf::from(name));
        assert_eq!(
            pick_compat_worker(true, both),
            Some(PathBuf::from(AVX_WORKER_NAME))
        );
        assert_eq!(
            pick_compat_worker(false, both),
            Some(PathBuf::from(BASIC_WORKER_NAME))
        );
        // An install without the AVX worker still runs the basic one.
        let basic_only = |name: &str| (name == BASIC_WORKER_NAME).then(|| PathBuf::from(name));
        assert_eq!(
            pick_compat_worker(true, basic_only),
            Some(PathBuf::from(BASIC_WORKER_NAME))
        );
        assert_eq!(pick_compat_worker(true, |_| None), None);
    }

    /// A worker that dies like whisper.cpp on a CPU without AVX2: the app
    /// gets an error back, not a crash.
    fn dying_worker() -> Command {
        #[cfg(windows)]
        {
            let mut command = Command::new("cmd");
            // 0xC000001D, STATUS_ILLEGAL_INSTRUCTION.
            command.args(["/C", "exit 3221225501"]);
            command
        }
        #[cfg(not(windows))]
        {
            let mut command = Command::new("sh");
            command.args(["-c", "kill -ILL $$"]);
            command
        }
    }

    #[test]
    fn a_worker_that_dies_on_load_is_an_error_not_a_crash() {
        let result =
            WorkerTranscriber::start_with(dying_worker(), Path::new("m.bin"), Box::new(|| false));
        assert_eq!(result.err(), Some(SpeechUnavailable::Crashed));
    }

    #[test]
    fn the_exit_of_an_illegal_instruction_is_named() {
        let mut child = dying_worker().spawn().unwrap();
        let status = child.wait().unwrap();
        assert!(
            describe_exit(status).contains("illegal instruction")
                || describe_exit(status).contains("SIGILL"),
            "{}",
            describe_exit(status)
        );
    }

    /// A worker that loads, answers once, then dies mid-analysis.
    #[cfg(windows)]
    fn worker_dying_after_first_transcription() -> Command {
        // PowerShell reads the LOAD frame, answers OK, reads one TRANSCRIBE,
        // answers "Coro", then exits like a crash.
        let script = r#"
$in = [Console]::OpenStandardInput(); $out = [Console]::OpenStandardOutput()
function Read-Frame { $h = New-Object byte[] 5; $n = 0; while ($n -lt 5) { $n += $in.Read($h, $n, 5 - $n) }
  $len = [BitConverter]::ToUInt32($h, 1); $b = New-Object byte[] $len; $n = 0
  while ($n -lt $len) { $n += $in.Read($b, $n, $len - $n) } }
function Write-Frame([byte]$tag, [byte[]]$p) { $out.WriteByte($tag); $l = [BitConverter]::GetBytes([uint32]$p.Length)
  $out.Write($l, 0, 4); $out.Write($p, 0, $p.Length); $out.Flush() }
Read-Frame; Write-Frame 0 @()
Read-Frame; Write-Frame 0 ([Text.Encoding]::UTF8.GetBytes('Coro'))
Read-Frame; [Environment]::Exit(-1073741795)
"#;
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        command
    }

    #[cfg(windows)]
    #[test]
    fn a_worker_that_dies_mid_analysis_marks_itself_failed() {
        let mut worker = WorkerTranscriber::start_with(
            worker_dying_after_first_transcription(),
            Path::new("m.bin"),
            Box::new(|| false),
        )
        .expect("the fake worker loads");
        assert_eq!(worker.transcribe(&[0.1; 160]).as_deref(), Some("Coro"));
        assert!(!worker.failed());
        assert_eq!(worker.transcribe(&[0.1; 160]), None);
        assert!(worker.failed());
        // Once failed, it is not asked again.
        assert_eq!(worker.transcribe(&[0.1; 160]), None);
    }

    /// The real thing: the built app as the worker, the real model, a real
    /// guide. Run with
    /// `LT_SPEECH_WORKER_EXE=<libretracks-desktop.exe> LT_SPEECH_MODEL=<ggml-base-q5_1.bin>
    /// LT_SPEECH_AUDIO=<16 kHz mono f32le file> cargo test --lib --features no-link
    /// real_worker -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_worker_transcribes_a_real_guide() {
        let exe = std::env::var("LT_SPEECH_WORKER_EXE").expect("LT_SPEECH_WORKER_EXE");
        let model = std::env::var("LT_SPEECH_MODEL").expect("LT_SPEECH_MODEL");
        let audio = std::fs::read(std::env::var("LT_SPEECH_AUDIO").expect("LT_SPEECH_AUDIO"))
            .expect("audio");
        let samples = bytes_to_samples(&audio);
        let mut command = Command::new(exe);
        command.arg(WORKER_ARG);
        let mut worker =
            WorkerTranscriber::start_with(command, Path::new(&model), Box::new(|| false))
                .expect("the worker loads the model");
        worker.detect_language(&samples[..samples.len().min(16_000 * 12)]);
        let mut heard = Vec::new();
        for chunk in samples.chunks(16_000 * 10) {
            let text = worker.transcribe(chunk);
            println!("{text:?}");
            heard.extend(text);
        }
        assert!(!worker.failed());
        assert!(!heard.is_empty(), "nothing transcribed");
    }

    /// What the app does on THIS CPU: the fast build in a copy of itself, or
    /// the compatible worker beside the executable. Meant to run under Intel
    /// SDE (`sde -ivb -- <test exe> real_start --ignored`) with the workers
    /// copied next to the test executable; LT_SPEECH_MODEL and LT_SPEECH_AUDIO
    /// as in `real_worker_transcribes_a_real_guide`.
    #[test]
    #[ignore]
    fn real_start_picks_the_worker_for_this_cpu() {
        let model = std::env::var("LT_SPEECH_MODEL").expect("LT_SPEECH_MODEL");
        let audio = std::fs::read(std::env::var("LT_SPEECH_AUDIO").expect("LT_SPEECH_AUDIO"))
            .expect("audio");
        let missing = libretracks_speech::missing_cpu_features_for_fast_build();
        println!("fast build lacks: {missing:?}; compat worker: {:?}", compat_worker_path());
        if missing.is_none() {
            // The fast path starts the test executable itself, which is not
            // a worker: nothing to check here.
            return;
        }
        let mut worker = WorkerTranscriber::start(Path::new(&model), Box::new(|| false))
            .expect("a compatible worker starts on this CPU");
        let samples = bytes_to_samples(&audio);
        let text = worker.transcribe(&samples[..samples.len().min(16_000 * 10)]);
        println!("{text:?}");
        assert!(text.is_some());
        assert!(!worker.failed());
    }

    #[test]
    fn cancelling_stops_a_worker_that_never_answers() {
        #[cfg(windows)]
        let command = {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 60"]);
            c
        };
        #[cfg(not(windows))]
        let command = {
            let mut c = Command::new("sh");
            c.args(["-c", "sleep 60"]);
            c
        };
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let started = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            flag.store(true, std::sync::atomic::Ordering::Release);
        });
        let result = WorkerTranscriber::start_with(
            command,
            Path::new("m.bin"),
            Box::new(move || cancel.load(std::sync::atomic::Ordering::Acquire)),
        );
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
