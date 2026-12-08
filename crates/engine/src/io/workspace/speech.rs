//! Profile-local, non-project transcription of explicitly chosen Workspace folders.

use super::{EntryMatch, WorkspaceFileVersion, decode_workspace_audio_bounded, extension, walk, workspace_children};
use crate::{
    EngineError, Result,
    io::{canonical_path, open_checked_file, read_directory_metadata, read_entry_exists},
    transcript::speech::{ANALYSIS_RATE, MAX_SECONDS, ModelWord, pcm16k_from},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

const FORMAT: u16 = 1;
const MAX_FILES: usize = 128;
const MAX_WORDS: usize = 2048;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Deserialize, Serialize)]
pub struct WorkspaceSpeechTranscript {
    relative: PathBuf,
    revision: WorkspaceFileVersion,
    words: Vec<ModelWord>,
}

impl WorkspaceSpeechTranscript {
    pub fn relative_path(&self) -> &Path {
        &self.relative
    }

    pub fn words(&self) -> &[ModelWord] {
        &self.words
    }

    pub fn matches_phrase(&self, phrase: &str) -> bool {
        let query: Vec<_> = tokens(phrase).collect();
        if query.is_empty() {
            return phrase.trim().is_empty();
        }
        let words: Vec<_> = self.words.iter().flat_map(|word| tokens(&word.text)).collect();
        words.windows(query.len()).any(|candidate| candidate == query)
    }
}

fn tokens(text: &str) -> impl Iterator<Item = String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|term| !term.is_empty()).map(str::to_lowercase)
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct WorkspaceSpeechIndex {
    transcripts: Vec<WorkspaceSpeechTranscript>,
    pub skipped: usize,
    pub limited: bool,
}

impl WorkspaceSpeechIndex {
    pub fn transcripts(&self) -> &[WorkspaceSpeechTranscript] {
        &self.transcripts
    }
}

#[derive(Deserialize, Serialize)]
struct Entry {
    format: u16,
    key: [u8; 32],
    index: WorkspaceSpeechIndex,
}

fn folder_key(root: &Path, cache: &Path) -> (PathBuf, [u8; 32]) {
    let key: [u8; 32] = Sha256::digest(root.as_os_str().as_encoded_bytes()).into();
    (cache.join(format!("{:02x}.json", key[0])), key)
}

fn current_revision(root: &Path, relative: &Path) -> Option<WorkspaceFileVersion> {
    if relative.as_os_str().is_empty() || relative.components().any(|part| !matches!(part, Component::Normal(_))) {
        return None;
    }
    let (file, resolved) = open_checked_file(&root.join(relative)).ok()?;
    if resolved != root.join(relative) {
        return None;
    }
    Some(WorkspaceFileVersion::from_metadata(&file.metadata().ok()?)).filter(WorkspaceFileVersion::has_modified_time)
}

fn valid_words(words: &[ModelWord]) -> bool {
    words.len() <= MAX_WORDS
        && words.iter().all(|word| {
            !word.text.trim().is_empty()
                && word.text.len() <= 256
                && !word.text.chars().any(char::is_control)
                && word.start_ms < word.end_ms
                && word.end_ms <= MAX_SECONDS as u64 * 1000
        })
        && words.windows(2).all(|pair| pair[0].start_ms <= pair[1].start_ms)
}

pub fn load_workspace_speech(root: &Path, cache: &Path, canceled: &AtomicBool) -> Result<Option<WorkspaceSpeechIndex>> {
    let root = canonical_path(root)?;
    read_directory_metadata(&root)?;
    let (slot, key) = folder_key(&root, cache);
    // A new profile/slot is normal. For an existing slot, distinguish malformed data
    // from a collision and do not treat access errors as an empty index.
    if !read_entry_exists(&slot)? {
        return Ok(None);
    }
    let (file, _) = open_checked_file(&slot)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|error| EngineError::Io(error.to_string()))?;
    let damaged = || EngineError::Io("The saved Workspace speech index is unreadable. Analyze the folder again.".into());
    if bytes.len() as u64 > MAX_BYTES {
        return Err(damaged());
    }
    let Entry { format, key: stored, mut index } = serde_json::from_slice(&bytes).map_err(|_| damaged())?;
    if stored != key {
        return Ok(None);
    }
    if format != FORMAT || index.transcripts.len() > MAX_FILES || index.transcripts.iter().any(|file| !valid_words(&file.words)) {
        return Err(damaged());
    }
    let previous = index.transcripts.len();
    index.transcripts.retain(|file| !canceled.load(Ordering::Relaxed) && current_revision(&root, &file.relative).as_ref() == Some(&file.revision));
    index.skipped = index.skipped.saturating_add(previous - index.transcripts.len());
    Ok((!canceled.load(Ordering::Relaxed)).then_some(index))
}

/// Analyze complete audio files without constructing or modifying a session. Unreadable,
/// changing or over-budget recordings are skipped and counted. Cancellation retains the old index.
pub fn index_workspace_speech(
    root: &Path,
    cache: &Path,
    canceled: &AtomicBool,
    recognize: impl Fn(&[i16], &AtomicBool) -> std::result::Result<Vec<ModelWord>, String>,
) -> Result<Option<WorkspaceSpeechIndex>> {
    let is_canceled = || canceled.load(Ordering::Relaxed);
    let root = canonical_path(root)?;
    let mut files = 0;
    let Some(report) = walk(&root, is_canceled, workspace_children, |path| {
        if !craft_audio::DECODE_EXTENSIONS.contains(&extension(path).as_str()) {
            return Ok(EntryMatch::Excluded);
        }
        files += 1;
        Ok(if files <= MAX_FILES { EntryMatch::Confirmed } else { EntryMatch::Limit })
    })?
    else {
        return Ok(None);
    };
    let mut index = WorkspaceSpeechIndex { skipped: report.skipped, limited: report.limited, ..WorkspaceSpeechIndex::default() };
    let mut remaining = MAX_BYTES - 1024;
    for path in report.paths {
        if is_canceled() {
            return Ok(None);
        }
        let Ok(relative) = path.strip_prefix(&root) else { continue };
        let Some(revision) = current_revision(&root, relative).filter(|_| relative.to_str().is_some()) else {
            index.skipped += 1;
            continue;
        };
        // Keep the decoded source in a fixed memory budget even at extreme sample rates.
        // One extra second lets the decoder confirm EOF at exactly the time limit.
        let Ok(Some(decoded)) = decode_workspace_audio_bounded(&path, false, true, MAX_SECONDS + 1, 8_640_001, &is_canceled) else {
            index.skipped += 1;
            continue;
        };
        let audio = decoded.audio;
        if decoded.source_frames != Some(audio.frames() as u64) || audio.frames() > audio.sample_rate as usize * MAX_SECONDS {
            index.skipped += 1;
            continue;
        }
        let pcm = pcm16k_from(&audio.channels, audio.sample_rate, 0, audio.frames(), None);
        if is_canceled() {
            return Ok(None);
        }
        let recognized = recognize(&pcm, canceled);
        if is_canceled() {
            return Ok(None);
        }
        let mut words = recognized.map_err(EngineError::Io)?;
        let duration = pcm.len() as u64 * 1000 / u64::from(ANALYSIS_RATE);
        for word in &mut words {
            word.end_ms = word.end_ms.min(duration);
        }
        if !valid_words(&words) {
            return Err(EngineError::Io("The local recognizer returned invalid word timing or text.".into()));
        }
        if current_revision(&root, relative).as_ref() != Some(&revision) {
            index.skipped += 1;
            continue;
        }
        let transcript = WorkspaceSpeechTranscript { relative: relative.to_owned(), revision, words };
        let bytes = serde_json::to_vec(&transcript).map_err(|error| EngineError::Io(error.to_string()))?.len() as u64 + 1;
        let Some(left) = remaining.checked_sub(bytes) else {
            index.limited = true;
            break;
        };
        remaining = left;
        index.transcripts.push(transcript);
    }
    if is_canceled() {
        return Ok(None);
    }
    let (slot, key) = folder_key(&root, cache);
    let entry = Entry { format: FORMAT, key, index };
    let bytes = serde_json::to_vec(&entry).map_err(|error| EngineError::Io(error.to_string()))?;
    if is_canceled() {
        return Ok(None);
    }
    super::cache::write_profile_slot(cache, &slot, "speech.tmp", &bytes)?;
    Ok(Some(entry.index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_access::{AutomationRoots, confine};

    #[test]
    fn workspace_speech_cache_checks_source_revision_scope_and_cancellation() {
        let fixture = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Speech-Cache").unwrap();
        let root = fixture.join("Media");
        let profile = fixture.join("Profile");
        let cache = profile.join("Speech");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.3; 24_000]] };
        let source = root.join("Waveform.wav");
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(&source, &bytes).unwrap();
        let scope = AutomationRoots::new(&[&root, &profile], &[&profile]).unwrap().unwrap();
        let canceled = AtomicBool::new(false);
        confine(Some(&scope), || {
            assert!(load_workspace_speech(&root, &cache, &canceled).unwrap().is_none());
            let index = index_workspace_speech(&root, &cache, &canceled, |pcm, _| {
                assert_eq!(pcm.len(), 8000);
                Ok(vec![
                    ModelWord { text: "open".into(), start_ms: 10, end_ms: 100 },
                    ModelWord { text: "the".into(), start_ms: 100, end_ms: 200 },
                    ModelWord { text: "window".into(), start_ms: 240, end_ms: 400 },
                ])
            })
            .unwrap()
            .unwrap();
            assert!(index.transcripts()[0].matches_phrase("THE, WINDOW"));
            assert!(!index.transcripts()[0].matches_phrase("open window"));
            assert!(!index.transcripts()[0].matches_phrase("waveform"));
            assert!(
                index_workspace_speech(&root, &cache, &canceled, |_, stop| {
                    stop.store(true, Ordering::Relaxed);
                    Ok(vec![])
                })
                .unwrap()
                .is_none()
            );
            canceled.store(false, Ordering::Relaxed);
            assert!(load_workspace_speech(&root, &cache, &canceled).unwrap().unwrap().transcripts()[0].matches_phrase("open the"));
            assert!(load_workspace_speech(&fixture, &cache, &canceled).is_err());
            assert!(index_workspace_speech(&root, &root, &canceled, |_, _| Ok(vec![])).is_err());
        });
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
        std::fs::write(source, b"replacement").unwrap();
        let index = load_workspace_speech(&root, &cache, &canceled).unwrap().unwrap();
        assert!(index.transcripts().is_empty());
        assert_eq!(index.skipped, 1);
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
