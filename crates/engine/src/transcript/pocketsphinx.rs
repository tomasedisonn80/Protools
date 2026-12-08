//! Native, optional PocketSphinx recognizer. Only PCM is sent to a local Python process.
//! Python runs in isolated mode and receives no shell, script, model, or path from a project.

use super::{ANALYSIS_RATE, MAX_SECONDS, ModelWord};
use std::{
    ffi::{OsStr, OsString},
    io::{Read, Write},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const OUTPUT_LIMIT: u64 = 128 * 1024;
const SCRIPT: &str = r#"
import json
import re
import sys

try:
    from pocketsphinx import Decoder
except ImportError:
    print(json.dumps({"error": "PocketSphinx is not installed in this Python environment."}))
    sys.exit(0)

try:
    pcm = sys.stdin.buffer.read()
    decoder = Decoder(samprate=16000, frate=100, loglevel="ERROR")
    decoder.start_utt()
    decoder.process_raw(pcm, False, True)
    decoder.end_utt()
    words = []
    for part in decoder.seg() or ():
        if part.word.startswith(("<", "[", "+")):
            continue
        words.append({
            "text": re.sub(r"\(\d+\)$", "", part.word),
            "start_ms": 10 * part.start_frame,
            "end_ms": 10 * (part.end_frame + 1),
        })
    print(json.dumps({"words": words}))
except Exception:
    print(json.dumps({"error": "PocketSphinx could not recognize the supplied audio."}))
"#;

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Reply {
    Ready { words: Vec<ModelWord> },
    Failed { error: String },
}

pub fn recognize_local(pcm: &[i16], cancel: &AtomicBool) -> Result<Vec<ModelWord>, String> {
    let python =
        std::env::var_os("SOUNDCRAFT_TRANSCRIPTION_PYTHON").unwrap_or_else(|| OsString::from(if cfg!(windows) { "python" } else { "python3" }));
    run(&python, pcm, cancel)
}

fn run(python: &OsStr, pcm: &[i16], cancel: &AtomicBool) -> Result<Vec<ModelWord>, String> {
    if pcm.is_empty() || pcm.len() > MAX_SECONDS * ANALYSIS_RATE as usize {
        return Err("Choose a nonempty speech clip of at most three minutes.".into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Transcription canceled.".into());
    }
    let mut child = Command::new(python)
        .args(["-I", "-c", SCRIPT])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Could not start the local Python recognizer: {error}"))?;
    let Some(mut input) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Could not open the local recognizer input.".into());
    };
    let Some(output) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Could not open the local recognizer output.".into());
    };
    let (bytes, sent) = std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            let mut bytes = Vec::new();
            output.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes)?;
            Ok::<_, std::io::Error>(bytes)
        });
        // Write on another thread too, so a recognizer that exits or stalls before reading
        // can be canceled by the supervising worker.
        let writer = scope.spawn(move || {
            for block in pcm.chunks(4096) {
                let bytes: Vec<u8> = block.iter().flat_map(|sample| sample.to_le_bytes()).collect();
                input.write_all(&bytes)?;
            }
            Ok::<_, std::io::Error>(())
        });
        let deadline = Instant::now() + Duration::from_secs(240);
        let status = loop {
            let reason = if cancel.load(Ordering::Relaxed) {
                Some("Transcription canceled.")
            } else if Instant::now() >= deadline {
                Some("The local recognizer timed out.")
            } else {
                None
            };
            if let Some(reason) = reason {
                let _ = child.kill();
                let _ = child.wait();
                break Err(reason.to_owned());
            }
            match child.try_wait() {
                Ok(Some(status)) => break status.success().then_some(()).ok_or_else(|| format!("Local recognition exited with {status}.")),
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(error.to_string());
                }
            }
        };
        let read = reader.join().map_err(|_| "The recognizer output reader stopped.".to_owned())?.map_err(|error| error.to_string());
        // The Python process can return a useful JSON error before accepting any PCM.
        let sent = writer.join().map_err(|_| "The recognizer input writer stopped.".to_owned())?.map_err(|error| error.to_string());
        status?;
        Ok::<_, String>((read?, sent))
    })?;
    if bytes.len() as u64 > OUTPUT_LIMIT {
        return Err("The local recognizer result was too large.".into());
    }
    match serde_json::from_slice(&bytes).map_err(|error| format!("The local recognizer returned an invalid result: {error}"))? {
        Reply::Ready { words } => {
            sent?;
            Ok(words)
        }
        Reply::Failed { error } => Err(error),
    }
}
