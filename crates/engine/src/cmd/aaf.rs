use super::{CommandSpec, always, bad, has_selection, range_param, str_param, tracks_required};
use crate::cmd;
use crate::{Engine, Result, aaf::ExportFormat};
use serde_json::Value;
use std::path::Path;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "file.preview_aaf", "Analyze AAF", [], None, "{path, media_dir?, composition?, effect_media?: supported|original|rendered} — read-only plan and source properties", always, |_,p| {
            let path = str_param(p,"path").ok_or_else(|| bad("file.preview_aaf","path required"))?;
            let media = str_param(p,"media_dir");
            crate::aaf::preview_with_effect_media(path, media, str_param(p,"composition"), crate::aaf::effect_media(p)?)
        }),
        cmd!(noundo "file.export_aaf_report", "Save AAF Translation Report", [], None,
        "{path, report} — save translation_report from AAF analysis or import as JSON at a new path", always, |_,p| {
            const ID: &str = "file.export_aaf_report";
            let path = str_param(p, "path").ok_or_else(|| bad(ID, "`path` required"))?;
            let report = p.get("report").ok_or_else(|| bad(ID, "`report` required"))?;
            crate::aaf::save_translation_report(path, report)
        }),
        cmd!(noundo "file.export_aaf", "Selected Tracks as AAF...", ["File", "Export"], None,
            "{path, tracks?, start?, end?, render_fades?: bool, media?: linked|embedded, align_to_frames?: false} — editable mono or stereo audio", has_selection,
            |e,p| export(e, p, "file.export_aaf", ExportFormat::Aaf)),
        cmd!(noundo "file.export_omf", "Selected Tracks as OMF...", ["File", "Export"], None,
            "{path, tracks?, start?, end?} — OMF 2 with linked WAV files and a media manifest", has_selection,
            |e,p| export(e, p, "file.export_omf", ExportFormat::Omf)),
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
            "{plan, path? (required for embedded PCM), composition?, media_dir?, effect_media?: supported|original|rendered (same as analysis), selected:[track indices], import_markers?: false, import_volume_automation?: false, media?: copy, mapping?: absolute|relative, offset_samples?: 0} — new tracks, full source handles, undoable",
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

fn export(e: &Engine, p: &Value, command: &str, format: ExportFormat) -> Result<Value> {
    let path = str_param(p, "path").ok_or_else(|| bad(command, "`path` required"))?;
    let tracks = tracks_required(e, command, p)?;
    let range = range_param(e, command, p)?;
    let render_fades =
        p.get("render_fades").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(command, "`render_fades` must be a boolean")))?;
    if render_fades && !matches!(format, ExportFormat::Aaf) {
        return Err(bad(command, "Rendering fades is available for AAF export"));
    }
    let embedded = match p.get("media") {
        None => false,
        Some(value) if value.as_str() == Some("linked") => false,
        Some(value) if value.as_str() == Some("embedded") && matches!(format, ExportFormat::Aaf) => true,
        _ => return Err(bad(command, "`media` must be linked, or embedded for AAF export")),
    };
    let align_to_frames =
        p.get("align_to_frames").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(command, "`align_to_frames` must be a boolean")))?;
    if align_to_frames && !matches!(format, ExportFormat::Aaf) {
        return Err(bad(command, "Frame alignment is available for AAF export"));
    }
    let options = crate::aaf::ExportOptions { format, render_fades, embedded, align_to_frames };
    crate::aaf::write_export(e.session(), Path::new(path), &tracks, range, options)
}
fn stopped(e: &Engine) -> std::result::Result<(), String> {
    if e.transport.playing || e.transport.recording { Err("Stop playback and recording before importing session data".into()) } else { Ok(()) }
}
