//! Run the locally selected companion and hand it one absolute MusicXML path.
use std::path::Path;
use std::process::Command;

pub(crate) fn launch(application: &Path, score: &Path) -> Result<(), String> {
    let mut command = command(application, score)?;
    let (ready, started) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("soundcraft-notation-companion".into())
        .spawn(move || match command.spawn() {
            Ok(mut process) => {
                let _ = ready.send(Ok(()));
                let _ = process.wait();
            }
            Err(error) => {
                let _ = ready.send(Err(error.to_string()));
            }
        })
        .map_err(|error| error.to_string())?;
    started.recv().map_err(|error| error.to_string())?
}

fn command(application: &Path, score: &Path) -> Result<Command, String> {
    if !application.is_absolute() || !score.is_absolute() {
        return Err("choose an absolute application and score path".into());
    }
    #[cfg(target_os = "macos")]
    if application.is_dir() && application.extension().is_some_and(|extension| extension == "app") {
        let mut command = Command::new("/usr/bin/open");
        command.arg("-a").arg(application).arg(score);
        return Ok(command);
    }
    let metadata = application.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("choose a notation application executable".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err("the notation application is not executable".into());
        }
    }
    let mut command = Command::new(application);
    command.arg(score);
    Ok(command)
}
