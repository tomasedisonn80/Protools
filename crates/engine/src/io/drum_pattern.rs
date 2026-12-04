//! Stream one isolated instrument pattern lane into each phase-aligned WAV.

use super::{
    BOUNCE_BLOCK_FRAMES, ClipNames, EncodeOptions, MAX_BOUNCE_SECS, Range, Result, Session, TrackId, bounce_output::BounceSink, clip_file, make_dir,
    sanitize_name, time_stamp,
};
use crate::EngineError;
use soundcraft_mix::RangeRender;
use soundcraft_model::{ChannelFormat, Mixer, OutputPath, drum_pattern};

pub(crate) fn bounce_lanes(session: &Session, track: TrackId, dir: &str, range: Range) -> Result<Vec<(u8, String)>> {
    let frames = u64::try_from(range.len())
        .ok()
        .filter(|&frames| frames > 0 && frames <= session.sample_rate.samples(MAX_BOUNCE_SECS) as u64)
        .ok_or_else(|| EngineError::Io("Lane audio needs a nonempty render range of at most four hours.".into()))?;
    let source = session.track(track).ok_or_else(|| EngineError::Io("The drum track no longer exists.".into()))?;
    let kit = source.instrument.as_ref().ok_or_else(|| EngineError::Io("Choose a Drum Synth instrument track.".into()))?;
    let lanes: Vec<_> = drum_pattern::lanes(kit).collect();
    if lanes.iter().all(|lane| lane.steps == 0) {
        return Err(EngineError::Io("Program at least one drum pattern lane before exporting audio.".into()));
    }
    let mut pattern = session.clone();
    pattern.tracks.retain(|strip| strip.id == track);
    soundcraft_model::plugin_aux::clear_slot(&mut pattern.edit, track, None);
    pattern.outputs = vec![OutputPath { name: "Pattern".into(), first_channel: 0, format: ChannelFormat::Stereo }];
    soundcraft_model::freeze::set_cache(&mut pattern, track, None);
    soundcraft_model::set_manual_delay(&mut pattern.edit, track, 0, true);
    soundcraft_model::console::set_track_bypass(&mut pattern.edit, track, true);
    pattern.edit.set_flag(&soundcraft_model::inactive_output_flag(track), false);
    let strip = pattern.track_mut(track).ok_or_else(|| EngineError::Io("The drum track no longer exists.".into()))?;
    // Capture the instrument before external strip effects, track MIDI, and routing.
    strip.inactive = false;
    strip.format = ChannelFormat::Stereo;
    strip.mixer = Mixer::new(ChannelFormat::Stereo);
    if let Some(playlist) = strip.playlist_mut() {
        playlist.clips.clear();
    }
    strip.automation.clear();

    make_dir(dir)?;
    let title = sanitize_name(&source.name);
    let options = EncodeOptions::new(craft_audio::EncodeFormat::Wav)
        .with_bwf(time_stamp(session, range.start, session.sample_rate))
        .with_layout(craft_audio::ChannelLayout::from_mask_and_channels(ChannelFormat::Stereo.channel_mask(), 2));
    let mut names = ClipNames::default();
    let mut files = Vec::with_capacity(lanes.len());
    for lane in lanes.iter().filter(|lane| lane.steps != 0) {
        let mut isolated = pattern.clone();
        let mut insert = kit.clone();
        for other in lanes.iter().filter(|other| other.note != lane.note) {
            drum_pattern::set_lane(&mut insert, other.note, None);
        }
        drum_pattern::set_enabled(&mut insert, true);
        if let Some(strip) = isolated.track_mut(track) {
            strip.instrument = Some(insert);
        }
        let stem = format!("{title} - Pad {:03}", lane.note);
        let path = clip_file(dir, &stem, options.format.extension(), &mut names, |path| {
            cfg!(not(target_arch = "wasm32")) && super::write_entry_exists(path).unwrap_or_default()
        })?;
        let mut sink = BounceSink::open_mode(&path, &options, session.sample_rate.hz(), 2, frames, true);
        sink.require_open()?;
        let mut render = RangeRender::new(&isolated, None, range, BOUNCE_BLOCK_FRAMES);
        while let Some((block, count)) = render.next_block(&isolated) {
            sink.write(block, count);
            if sink.failed() {
                break;
            }
        }
        sink.finish().result?;
        files.push((lane.note, path.to_string_lossy().into_owned()));
    }
    Ok(files)
}
