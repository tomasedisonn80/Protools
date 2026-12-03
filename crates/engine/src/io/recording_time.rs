//! Available recording time calculated from the same armed tracks and folders as take planning.

use super::{Engine, Path, PathBuf, Session, TrackId, recording_directory, recording_tracks};
use serde::Serialize;
use soundcraft_model::recording::TakeHeader;
use std::collections::HashMap;
use std::io;

#[derive(Clone, Debug, Serialize)]
pub struct RecordingTime {
    pub sample_rate: u32,
    pub bytes_per_sample: u64,
    pub volumes: Vec<RecordingVolume>,
    pub unavailable: Vec<UnavailableRecordingTarget>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RecordingVolume {
    pub folders: Vec<PathBuf>,
    pub tracks: usize,
    pub channels: usize,
    pub available_bytes: u64,
    /// Whole seconds of continuous recording. File headers and concurrent writes can reduce it.
    pub seconds: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct UnavailableRecordingTarget {
    pub track: TrackId,
    pub name: String,
    pub error: String,
}

/// Estimate time at the input's actual capture rate, or at the session rate when it is unknown.
/// Inspect destinations without creating any folders or takes.
pub fn recording_time(engine: &Engine, unsaved_dir: &Path, input_rate: Option<u32>) -> RecordingTime {
    let scratch_document = unsaved_dir.join("session.scraft");
    let document = engine.path.as_deref().map_or(scratch_document.as_path(), Path::new);
    let session = engine.session();
    let rate = input_rate.filter(|rate| *rate > 0).unwrap_or_else(|| session.sample_rate.hz());
    estimate(session, document, rate, volume_space)
}

#[derive(Clone)]
struct VolumeSpace {
    key: String,
    available_bytes: u64,
}

fn estimate(session: &Session, document: &Path, rate: u32, mut query: impl FnMut(&Path) -> io::Result<VolumeSpace>) -> RecordingTime {
    let mut report = RecordingTime { sample_rate: rate, bytes_per_sample: TakeHeader::SAMPLE_BYTES, volumes: Vec::new(), unavailable: Vec::new() };
    let mut folders = HashMap::new();
    let mut volumes = HashMap::new();
    for track in recording_tracks(session) {
        let target = recording_directory(session, track.id, document).map_err(|error| error.to_string()).and_then(|folder| {
            let space = folders.entry(folder.clone()).or_insert_with(|| query(&folder).map_err(|error| format!("{}: {error}", folder.display())));
            space.clone().map(|space| (folder, space))
        });
        let (folder, space) = match target {
            Ok(target) => target,
            Err(error) => {
                report.unavailable.push(UnavailableRecordingTarget { track: track.id, name: track.name.clone(), error });
                continue;
            }
        };

        let index = *volumes.entry(space.key).or_insert_with(|| {
            let index = report.volumes.len();
            report.volumes.push(RecordingVolume { folders: Vec::new(), tracks: 0, channels: 0, available_bytes: space.available_bytes, seconds: 0 });
            index
        });
        let volume = &mut report.volumes[index];
        volume.tracks += 1;
        volume.channels += track.channels();
        // A quota can make the available bytes different at two paths on the same volume.
        volume.available_bytes = volume.available_bytes.min(space.available_bytes);
        if !volume.folders.contains(&folder) {
            volume.folders.push(folder);
        }
    }
    for volume in &mut report.volumes {
        let bytes_per_second = (volume.channels as u64).saturating_mul(u64::from(rate)).saturating_mul(report.bytes_per_sample);
        volume.seconds = volume.available_bytes.checked_div(bytes_per_second).unwrap_or(0);
    }
    report
}

/// The default Audio Files directory may not exist yet. Ask its nearest existing ancestor's volume.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd", windows))]
fn probe_directory(path: &Path) -> io::Result<PathBuf> {
    crate::file_access::check_write(path).map_err(io::Error::other)?;
    crate::file_access::check_read(path).map_err(io::Error::other)?;
    let path = std::path::absolute(path)?;
    for ancestor in path.ancestors() {
        match std::fs::metadata(ancestor) {
            Ok(meta) if meta.is_dir() => return Ok(std::fs::canonicalize(ancestor)?),
            Ok(_) => return Err(io::ErrorKind::NotADirectory.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !ancestor.is_symlink() => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
fn volume_space(path: &Path) -> io::Result<VolumeSpace> {
    use std::os::unix::fs::MetadataExt;
    let path = probe_directory(path)?;
    let stat = rustix::fs::statvfs(&path)?;
    if stat.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY) {
        return Err(io::ErrorKind::ReadOnlyFilesystem.into());
    }
    let key = std::fs::metadata(path)?.dev().to_string();
    Ok(VolumeSpace { key, available_bytes: stat.f_bavail.saturating_mul(stat.f_frsize) })
}

#[cfg(windows)]
fn volume_space(path: &Path) -> io::Result<VolumeSpace> {
    let path = probe_directory(path)?;
    let path = path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "recording folder is not Unicode"))?;
    let io_error = |error: winsafe::co::ERROR| io::Error::other(error.to_string());
    let key = winsafe::GetVolumePathName(path).map_err(io_error)?;
    let mut available_bytes = 0;
    let directory = if path.ends_with('\\') { path.to_owned() } else { format!("{path}\\") };
    winsafe::GetDiskFreeSpaceEx(Some(&directory), Some(&mut available_bytes), None, None).map_err(io_error)?;
    Ok(VolumeSpace { key: key.to_lowercase(), available_bytes })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd", windows)))]
fn volume_space(_path: &Path) -> io::Result<VolumeSpace> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::{Engine, Session, TrackId, VolumeSpace, estimate, recording_time};
    use soundcraft_model::{ChannelFormat, TrackKind};

    fn armed_track(session: &mut Session, name: &str, format: ChannelFormat) -> TrackId {
        let track = session.add_track(TrackKind::Audio, format, Some(name));
        session.track_mut(track).unwrap().mixer.record_arm = true;
        track
    }

    #[test]
    fn recording_time_groups_allocated_tracks_by_volume_and_uses_capture_width() {
        // These are synthetic volume capacities. The directories exercise real allocation lookup.
        let root = crate::autosave::create_unique_folder(&std::env::temp_dir(), "record-time").unwrap();
        let first = root.join("Primary");
        let shared = root.join("Also Primary");
        let second = root.join("Secondary");
        for path in [&first, &shared, &second] {
            std::fs::create_dir(path).unwrap();
        }
        let mut session = Session::default();
        armed_track(&mut session, "Stereo", ChannelFormat::Stereo);
        let mono = armed_track(&mut session, "Voice", ChannelFormat::Mono);
        let remote = armed_track(&mut session, "Room", ChannelFormat::Mono);
        let missing = armed_track(&mut session, "Missing", ChannelFormat::Mono);
        let inactive = armed_track(&mut session, "Inactive", ChannelFormat::Stereo);
        session.track_mut(inactive).unwrap().inactive = true;
        session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Disarmed"));
        for (track, path) in [(None, &first), (Some(mono), &shared), (Some(remote), &second), (Some(missing), &root.join("Missing"))] {
            super::super::set_recording_folder(&mut session, track, path.to_str());
        }
        let document = root.join("Project.scraft");
        let report = estimate(&session, &document, 48_000, |path| {
            let (key, available_bytes) = match path.file_name().and_then(|name| name.to_str()).unwrap() {
                "Primary" => ("first", 1_200_000_000),
                "Also Primary" => ("first", 1_152_000_000),
                "Secondary" => ("second", 96_000_000),
                _ => panic!("unexpected destination {}", path.display()),
            };
            Ok(VolumeSpace { key: key.to_owned(), available_bytes })
        });
        assert_eq!(report.bytes_per_sample, 4);
        assert_eq!(report.volumes.len(), 2);
        let primary = &report.volumes[0];
        assert_eq!((primary.folders.len(), primary.tracks, primary.channels, primary.seconds), (2, 2, 3, 2000));
        let secondary = &report.volumes[1];
        assert_eq!((secondary.folders.len(), secondary.tracks, secondary.channels, secondary.seconds), (1, 1, 1, 500));
        assert_eq!(report.unavailable.len(), 1);
        assert_eq!(report.unavailable[0].track, missing);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd", windows))]
    #[test]
    fn recording_time_probes_the_native_volume_without_creating_take_folders() {
        let root = crate::autosave::create_unique_folder(&std::env::temp_dir(), "record-time-native").unwrap();
        let mut session = Session::default();
        armed_track(&mut session, "Vocal", ChannelFormat::Mono);
        let engine = Engine::new(session);
        let report = recording_time(&engine, &root, Some(96_000));
        assert!(report.unavailable.is_empty(), "{:?}", report.unavailable);
        assert_eq!(report.sample_rate, 96_000);
        assert_eq!(report.volumes.len(), 1);
        assert_eq!(report.volumes[0].seconds, report.volumes[0].available_bytes / (96_000 * 4));
        assert!(!root.join("Audio Files").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
