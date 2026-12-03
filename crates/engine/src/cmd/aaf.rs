use super::{CommandSpec, always, bad, has_selection, range_param, str_param, tracks_required};
use crate::Engine;
use crate::cmd;
use std::path::Path;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "file.preview_aaf", "Analyze AAF", [], None, "{path, media_dir, composition?} — read-only plan and source properties", always, |_,p| {
            let path = str_param(p,"path").ok_or_else(|| bad("file.preview_aaf","path required"))?;
            let media = str_param(p,"media_dir").ok_or_else(|| bad("file.preview_aaf","media_dir required"))?;
            crate::aaf::preview(path,media,str_param(p,"composition"))
        }),
        cmd!(noundo "file.export_aaf", "Selected Tracks as AAF...", ["File", "Export"], None,
            "{path, tracks?, start?, end?} — editable mono or stereo tracks with linked WAV media", has_selection, |e,p| {
            const ID: &str = "file.export_aaf";
            let path = str_param(p, "path").ok_or_else(|| bad(ID, "`path` required"))?;
            let tracks = tracks_required(e, ID, p)?;
            let range = range_param(e, ID, p)?;
            crate::aaf::write_export(e.session(), Path::new(path), &tracks, range)
        }),
        cmd!(
            "file.import_omf",
            "Session Data (OMF)...",
            ["File", "Import"],
            None,
            "{path, media_dir?} — OMF 2 audio tracks with embedded PCM or linked WAV/AIFF",
            stopped,
            |e, p| {
                const ID: &str = "file.import_omf";
                stopped(e).map_err(|why| bad(ID, why))?;
                let path = str_param(p, "path").ok_or_else(|| bad(ID, "`path` required"))?;
                let folder = str_param(p, "media_dir").map(Path::new);
                let (session, report) = crate::aaf::import_omf(e.session(), Path::new(path), folder)?;
                *e.session_mut() = session;
                Ok(report)
            }
        ),
        cmd!(
            "file.import_aaf",
            "Session Data (AAF)...",
            ["File", "Import"],
            None,
            "{plan, media_dir, selected:[track indices], media?: copy, mapping?: absolute|relative, offset_samples?: 0} — new tracks, full source handles, undoable",
            stopped,
            |e, p| {
                stopped(e).map_err(|why| bad("file.import_aaf", why))?;
                let (session, report) = crate::aaf::import_into(e.session(), p)?;
                *e.session_mut() = session;
                Ok(report)
            }
        ),
    ]
}
fn stopped(e: &Engine) -> std::result::Result<(), String> {
    if e.transport.playing || e.transport.recording { Err("Stop playback and recording before importing session data".into()) } else { Ok(()) }
}
