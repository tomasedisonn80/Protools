//! Session information exported as a human-readable text report.

use super::session_text_timecode;
use crate::Engine;
use soundcraft_model::source_timestamp::clip_user_timestamp;
use soundcraft_model::{Session, Track, TrackId, TrackKind};
use soundcraft_time::TimeFormat;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

pub(crate) struct SessionTextOptions<'a> {
    pub tracks: Option<&'a [TrackId]>,
    pub files: bool,
    pub edits: bool,
    pub markers: bool,
    pub plugins: bool,
    pub timecode_subframes: bool,
    pub user_timestamps: bool,
}

impl Default for SessionTextOptions<'_> {
    fn default() -> Self {
        Self { tracks: None, files: true, edits: true, markers: true, plugins: false, timecode_subframes: false, user_timestamps: false }
    }
}

/// The complete default session report also displayed in Window › Session Info.
pub fn session_text(e: &Engine) -> String {
    session_text_with(e, &SessionTextOptions::default())
}

pub(crate) fn session_text_with(e: &Engine, options: &SessionTextOptions<'_>) -> String {
    let s = e.session();
    let selected = options.tracks.map(|ids| ids.iter().copied().collect::<HashSet<_>>());
    let tracks: Vec<_> = s.tracks.iter().filter(|track| selected.as_ref().is_none_or(|ids| ids.contains(&track.id))).collect();
    let sources = selected.as_ref().map(|_| tracks.iter().flat_map(|track| track.clips()).filter_map(|clip| clip.source()).collect::<HashSet<_>>());
    let files = || s.sources.iter().filter(|file| sources.as_ref().is_none_or(|ids| ids.contains(&file.id)));
    let audio_tracks = || tracks.iter().filter(|track| track.kind == TrackKind::Audio);
    let mut out = format!(
        "SESSION NAME:\t{}\nSAMPLE RATE:\t{}\nBIT DEPTH:\t{:?}\nTIMECODE FORMAT:\t{}\n# OF AUDIO TRACKS:\t{}\n# OF AUDIO CLIPS:\t{}\n# OF AUDIO FILES:\t{}\n\n",
        s.name,
        s.sample_rate.hz(),
        s.bit_depth,
        s.frame_rate.label(),
        audio_tracks().count(),
        audio_tracks().map(|track| track.clips().len()).sum::<usize>(),
        files().count(),
    );
    if options.edits && options.timecode_subframes {
        let _ = writeln!(out, "TIMECODE START SAMPLES:\t{}\n", s.timecode_start);
    }
    if options.files {
        out.push_str("F I L E S  I N  S E S S I O N\nFilename\tLocation\n");
        for src in files() {
            let _ = writeln!(out, "{}\t{}", src.name, src.path);
        }
    }
    if options.edits {
        out.push_str("\nT R A C K  L I S T I N G\n");
        for track in &tracks {
            write_track_edits(&mut out, s, track, options);
        }
    }
    if options.markers {
        out.push_str("M A R K E R S  L I S T I N G\n#\tLOCATION\tNAME\n");
        for marker in &s.markers {
            let _ = writeln!(out, "{}\t{}\t{}", marker.number, s.format_position(marker.start, TimeFormat::MinSecs), marker.name);
        }
    }
    if options.plugins {
        write_plugin_inventory(&mut out, &tracks);
    }
    out
}

fn write_track_edits(out: &mut String, s: &Session, t: &Track, options: &SessionTextOptions<'_>) {
    let timecode = |samples| session_text_timecode::format(samples, s.frame_rate, s.sample_rate);
    let format_edit = |samples: i64, origin| {
        if options.timecode_subframes { timecode(samples.saturating_add(origin)) } else { s.format_position(samples, TimeFormat::MinSecs) }
    };
    let _ = writeln!(
        out,
        "TRACK NAME:\t{}\nCOMMENTS:\t{}\nSTATE:\t{}{}{}",
        t.name,
        t.comments,
        if t.inactive { "Inactive " } else { "" },
        if t.mixer.mute { "Muted " } else { "" },
        if t.mixer.solo { "Solo" } else { "" },
    );
    out.push_str("CHANNEL\tEVENT\tCLIP NAME\tSTART TIME\tEND TIME\tDURATION\tSTATE");
    if options.user_timestamps {
        out.push_str("\tUSER TIMESTAMP");
    }
    out.push('\n');
    for (i, c) in t.clips().iter().enumerate() {
        let _ = write!(
            out,
            "1\t{}\t{}\t{}\t{}\t{}\t{}",
            i + 1,
            c.name,
            format_edit(c.start, s.timecode_start),
            format_edit(c.end(), s.timecode_start),
            format_edit(c.length, 0),
            if c.muted { "Muted" } else { "Unmuted" },
        );
        if options.user_timestamps {
            out.push('\t');
            if let Some(timestamp) = clip_user_timestamp(s, c) {
                let stamp = if options.timecode_subframes { timecode(timestamp) } else { timestamp.to_string() };
                out.push_str(&stamp);
            }
        }
        out.push('\n');
    }
    out.push('\n');
}

fn write_plugin_inventory(out: &mut String, tracks: &[&Track]) {
    let mut names = HashMap::new();
    names.extend(soundcraft_clap_host::cached().into_iter().flatten().map(|plugin| (plugin.id, plugin.name)));
    names.extend(soundcraft_vst3_host::cached().into_iter().flatten().map(|plugin| (plugin.id, plugin.name)));
    if tracks.iter().any(|track| track.mixer.inserts.iter().flatten().chain(track.instrument.iter()).any(|insert| insert.plugin.starts_with("au:"))) {
        // The Audio Unit registry lists descriptors without constructing plugin instances.
        names.extend(soundcraft_au_host::scan().into_iter().map(|plugin| (plugin.id, plugin.name)));
    }
    out.push_str("\nP L U G - I N  I N V E N T O R Y\nTrack\tSlot\tPlug-in\tID\n");
    for track in tracks {
        let inserts = track
            .mixer
            .inserts
            .iter()
            .enumerate()
            .filter_map(|(slot, insert)| Some((char::from(b'A' + slot.min(25) as u8).to_string(), insert.as_ref()?)));
        let instrument = track.instrument.iter().map(|instrument| ("Instrument".to_owned(), instrument));
        for (slot, insert) in inserts.chain(instrument) {
            let id = insert.plugin.as_str();
            let name = soundcraft_dsp::plugin_info(id).map(|info| info.name).or_else(|| names.get(id).map(String::as_str)).unwrap_or(id);
            let _ = writeln!(out, "{}\t{slot}\t{name}\t{id}", track.name);
        }
    }
}
