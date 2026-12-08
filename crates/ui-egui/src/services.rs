use std::path::{Path, PathBuf};

/// Host services (file dialogs) injected by the app; absent in tests and on the web. They return
/// paths as picked: the caller converts one to text where a command takes it ([`crate::dialogs::unicode`]).
#[derive(Default)]
pub struct Services {
    pub pick_open: Option<Box<dyn Fn(&str, &[&str]) -> Option<PathBuf>>>,
    /// Like `pick_open`, but the user may select several files. Empty when cancelled.
    pub pick_open_many: Option<Box<dyn Fn(&str) -> Vec<PathBuf>>>,
    /// The purpose and the file to start from.
    pub pick_save: Option<Box<dyn Fn(&str, &Path) -> Option<PathBuf>>>,
    /// The folder to start in.
    pub pick_folder: Option<Box<dyn Fn(&Path) -> Option<PathBuf>>>,
    /// Pick an application explicitly for notation handoff.
    pub pick_notation_companion: Option<Box<dyn Fn() -> Option<PathBuf>>>,
    /// Open an existing score in the chosen application.
    pub launch_notation_companion: Option<NotationLaunchFn>,
    /// Write a fresh archive of the desktop application's own diagnostic logs.
    pub save_logs: Option<SaveLogsFn>,
    /// Optional on-device speech recognition. It receives only 16 kHz mono PCM.
    pub recognize_speech: Option<RecognizeSpeechFn>,
    /// Desktop profile storage for browser waveform data. Source files are only read.
    pub workspace_waveform_cache: Option<PathBuf>,
    /// Desktop profile storage for recursively indexed audio metadata.
    pub workspace_metadata_index: Option<PathBuf>,
    /// Desktop profile storage for timed Workspace transcripts.
    pub workspace_speech_index: Option<PathBuf>,
    #[cfg(test)]
    pub(crate) mmc_output_fixture: Option<MmcOutputFixture>,
    /// The app binary's last step as the app leaves, run once at the end of its `on_exit`. On
    /// macOS every quit ends the process inside AppKit's terminate, after eframe's `on_exit`, so
    /// code after `eframe::run_native` never runs there.
    pub at_exit: Option<AtExitFn>,
}

#[cfg(test)]
pub(crate) type MmcOutputFixture = Box<dyn Fn(&str, &[u8; 6]) -> Result<(), String>>;

/// Runs once when the app leaves ([`Services::at_exit`]).
pub type AtExitFn = Box<dyn FnOnce()>;

/// Start the selected application with one MusicXML path.
pub type NotationLaunchFn = Box<dyn Fn(&Path, &Path) -> Result<(), String>>;

/// Save logs to the requested local file and return how many logs were included.
pub type SaveLogsFn = Box<dyn Fn(&Path) -> Result<usize, String>>;

/// Worker-safe local recognizer. Timestamp offsets are in milliseconds relative to the PCM span.
pub type RecognizeSpeechFn = std::sync::Arc<
    dyn Fn(&[i16], &std::sync::atomic::AtomicBool) -> Result<Vec<soundcraft_engine::transcript::speech::ModelWord>, String> + Send + Sync,
>;

impl Services {
    /// Run [`Services::at_exit`] at most once: a second exit, or a hook that already ran from the
    /// app's own exit path, does nothing.
    pub fn run_exit_hook(&mut self) {
        if let Some(at_exit) = self.at_exit.take() {
            at_exit();
        }
    }
}
