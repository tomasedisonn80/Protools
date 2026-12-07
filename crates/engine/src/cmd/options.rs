//! Options menu toggles and Setup › Session settings.
use super::{CommandSpec, always, bad, bool_or, position_param, str_param};

use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{BitDepthSetting, EditState};
use soundcraft_time::FrameRate;

macro_rules! toggle {
    ($id:literal, $label:literal, [$($m:literal),*], $sc:expr, $field:ident) => {
        cmd!(noundo $id, $label, [$($m),*], $sc, "{value?: bool}", always, |e, p| {
            let s = e.session_mut();
            s.edit.$field = p.get("value").and_then(Value::as_bool).unwrap_or(!s.edit.$field);
            Ok(json!({"value": s.edit.$field}))
        })
    };
}

pub(crate) const ALIGN_AUDIO_IMPORT_TAIL: &str = "options.align_audio_import_tail";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        toggle!("options.loop_record", "Loop Record", ["Options"], Some("Alt+L"), loop_record),
        toggle!("options.quickpunch", "Punch Recording", ["Options"], Some("Cmd+Shift+P"), quickpunch),
        toggle!("options.pre_post_roll", "Pre/Post-Roll", ["Options"], Some("Cmd+K"), pre_post_roll),
        toggle!("options.loop_playback", "Loop Playback", ["Options"], Some("Cmd+Shift+L"), loop_playback),
        toggle!("options.link_timeline_edit", "Link Timeline and Edit Selection", ["Options"], Some("Shift+/"), link_timeline_edit),
        cmd!(noundo "options.link_track_edit", "Link Track and Edit Selection", ["Options"], None, "{value?: bool}", always, |e, p| {
            let old = e.session().edit.link_track_edit;
            let value = bool_or(p, "value", !old);
            if value != old {
                let edit = &mut e.session_mut().edit;
                edit.link_track_edit = value;
                if value {
                    soundcraft_model::header_selection::clear(edit);
                } else {
                    let captured = edit.selected_tracks.clone();
                    soundcraft_model::header_selection::set(edit, &captured);
                }
            }
            Ok(json!({"value":value}))
        }),
        toggle!("options.insertion_follows_playback", "Insertion Follows Playback", ["Options"], None, insertion_follows_playback),
        toggle!("options.tab_to_transient", "Tab to Transient", ["Options"], Some("Cmd+Alt+Tab"), tab_to_transient),
        cmd!(noundo "options.align_audio_import_tail", "Align Imported Audio Tail to Edit Cursor", ["Options"], None, "{value?: bool}", always, |e, p| {
            let old = e.session().edit.flag(ALIGN_AUDIO_IMPORT_TAIL);
            let value = bool_or(p, "value", !old);
            if value != old {
                e.session_mut().edit.set_flag(ALIGN_AUDIO_IMPORT_TAIL, value);
            }
            Ok(json!({"value": value}))
        }),
        toggle!("options.mirrored_midi", "Mirrored MIDI Editing", ["Options"], None, mirrored_midi),
        toggle!("options.automation_follows_edit", "Automation Follows Edit", ["Options"], None, automation_follows_edit),
        toggle!("options.markers_follow_edit", "Markers Follow Edit", ["Options"], None, markers_follow_edit),
        toggle!("options.layered_editing", "Layered Editing", ["Options"], None, layered_editing),
        toggle!("options.click", "Click", ["Options"], None, click),
        toggle!("options.countoff", "Count Off", [], None, countoff),
        toggle!("options.midi_merge", "MIDI Merge", [], None, midi_merge),
        cmd!(noundo "options.midi_merge_release", "MIDI Merge Release Mode", [], None,
        "{mode?: latch|until_next_event}", always, |e, p| {
            use crate::io::MidiMergeRelease;
            let mut mode = MidiMergeRelease::of(&e.session().edit);
            if let Some(request) = p.get("mode") {
                mode = MidiMergeRelease::ALL.into_iter().find(|mode| request.as_str() == Some(mode.id()))
                    .ok_or_else(|| bad("options.midi_merge_release", "choose latch or until_next_event"))?;
                if mode != MidiMergeRelease::of(&e.session().edit) {
                    mode.store(&mut e.session_mut().edit);
                }
            }
            Ok(json!({"mode": mode.id()}))
        }),
        toggle!("options.pre_fader_metering", "Pre-Fader Metering", ["Options"], None, pre_fader_metering),
        toggle!("options.delay_compensation", "Delay Compensation", ["Options"], None, delay_compensation),
        cmd!(noundo "options.destructive_record", "Destructive Record", ["Options"], None, "{value?: bool}", always, |e, p| record_mode(e, p, "destructive")),
        cmd!(noundo "options.trackpunch", "TrackPunch", ["Options"], Some("Cmd+Shift+T"), "{value?: bool}", always, |e, p| record_mode(e, p, "trackpunch")),
        cmd!(noundo "options.scrolling", "Edit Window Scrolling", ["Options", "Edit Window Scrolling"], None, "{mode: none|after_playback|page|continuous|center}", always, |e, p| {
            let m = str_param(p, "mode").filter(|m| ["none", "after_playback", "page", "continuous", "center"].contains(m)).ok_or_else(|| bad("options.scrolling", "unknown mode"))?.to_string();
            e.session_mut().edit.scrolling = m.clone();
            Ok(json!({"mode": m}))
        }),
        cmd!(noundo "options.solo_mode", "Solo Mode", ["Options", "Solo Mode"], None, "{mode: sip|afl|pfl, latch?: bool, xor?: bool}", always, |e, p| {
            let m = str_param(p, "mode").unwrap_or("sip").to_string();
            let mut v = m.clone();
            if bool_or(p, "xor", false) { v.push_str("+xor") }
            e.session_mut().edit.solo_mode = v.clone();
            Ok(json!({"mode": v}))
        }),
        cmd!(noundo "options.keyboard_focus", "Keyboard Focus", [], None, "{focus?: commands|clips|groups|none} — toggles Commands Keyboard Focus when omitted", always, |e, p| {
            let s = e.session_mut();
            let f = match str_param(p, "focus") {
                Some(f @ ("commands" | "clips" | "groups" | "none")) => f.to_string(),
                Some(other) => return Err(bad("options.keyboard_focus", format!("unknown focus `{other}`"))),
                None => if s.edit.keyboard_focus == "commands" { "none".into() } else { "commands".into() },
            };
            s.edit.keyboard_focus = f.clone();
            Ok(json!({"focus": f}))
        }),
        cmd!(noundo "options.pre_roll", "Pre-Roll Amount", [], None, "{length: samples|{seconds}}", always, |e, p| {
            let v = position_param(e, "options.pre_roll", p, "length")?.unwrap_or(0).max(0);
            e.session_mut().edit.pre_roll = v;
            Ok(json!({"pre_roll": v}))
        }),
        cmd!(noundo "options.post_roll", "Post-Roll Amount", [], None, "{length}", always, |e, p| {
            let v = position_param(e, "options.post_roll", p, "length")?.unwrap_or(0).max(0);
            e.session_mut().edit.post_roll = v;
            Ok(json!({"post_roll": v}))
        }),
        cmd!(
            noundo "setup.record_input_delay",
            "Record Input Delay",
            ["Setup", "Session"],
            None,
            "{samples?: 0..10000000} — interface round-trip delay removed from recorded takes",
            always,
            record_input_delay
        ),
        cmd!(
            noundo "setup.midi_record_offset",
            "MIDI Record Offset",
            ["Setup", "MIDI"],
            None,
            "{samples?: -10000000..10000000} — audible delay removed from freshly captured MIDI",
            always,
            midi_record_offset
        ),
        cmd!(
            "setup.session",
            "Session",
            ["Setup"],
            Some("Cmd+2"),
            "{frame_rate?: '29.97 Drop'…, feet_frames_rate?: 24|23.976|null, bit_depth?: 16|24|32f, recording_format?: wav|aiff, split_mono?: bool, stereo_pan_depth_db?: 0|-3|-4.5|-6, timecode_start?: position, name?, align_bus_meters?: bool, align_input_meters?: bool}",
            always,
            session_setup
        ),
        cmd!(noundo "setup.preferences", "Preferences...", ["Setup"], None, "{}", always, |e, _| Ok(json!({"edit": e.session().edit.clone()}))),
        cmd!(noundo "setup.clip_auto_fade", "Automatic Clip Fade Length", [], None, "{ms?: 0..1000} — playback ramp on clip edges without an explicit fade", always, clip_auto_fade),
        cmd!(noundo "setup.reset_edit_state", "Reset Edit Settings", [], None, "{}", always, |e, _| {
            let s = e.session_mut();
            let keep = (s.edit.selection, s.edit.selected_tracks.clone());
            let recording_format = soundcraft_model::recording::RecordingFormat::of(s);
            let split = soundcraft_model::recording::split_mono(s);
            let mut linked = crate::io::split_source::saved_flags(s);
            linked.extend(crate::io::native_source::saved_flags(s));
            linked.extend(crate::io::adm_link::saved_flags(s));
            linked.extend(s.edit.flags.iter().filter(|key| {
                key.starts_with(soundcraft_model::AUTOMATION_WRITE_SAFE_PREFIX)
                    || key.starts_with(soundcraft_model::AUTOMATION_LANE_PREFIX)
                    || key.starts_with(soundcraft_model::clip_gain::BYPASS_PREFIX)
                    || key.starts_with(soundcraft_model::clip_gain::FADE_OFFSET_PREFIX)
                    || key.starts_with(soundcraft_model::fade_link::PREFIX)
                    || key.starts_with(super::clip_analysis::FLAG_PREFIX)
                    || key.starts_with(soundcraft_model::elastic_playback::MODE)
                    || key.starts_with(soundcraft_model::elastic_playback::PLAN)
                    || key.starts_with("adm.track.")
                    || key.starts_with(soundcraft_model::INACTIVE_INPUT_PREFIX)
                    || key.starts_with(soundcraft_model::SURROUND_LFE_ONLY_PREFIX)
            }).cloned());
            let source_timestamps: Vec<_> = s.edit.values.iter().filter(|(key, _)| key.starts_with(soundcraft_model::source_timestamp::USER_TIMESTAMP_PREFIX)).map(|(key, value)| (key.clone(), *value)).collect();
            let pan_depth = soundcraft_model::stereo_pan_depth(&s.edit);
            let console = soundcraft_model::console::ConsoleColoration::of(&s.edit);
            let console_post_tracks: Vec<_> = soundcraft_model::console::post_insert_tracks(&s.edit).collect();
            let console_bypassed_tracks: Vec<_> = soundcraft_model::console::bypassed_tracks(&s.edit).collect();
            let insert_keys: Vec<_> = s.edit.flags.iter().filter(|key| soundcraft_model::sidechain::is_key_setting(key)).cloned().collect();
            s.edit = EditState::default();
            s.edit.selection = keep.0;
            s.edit.selected_tracks = keep.1;
            recording_format.store(s);
            console.store(&mut s.edit);
            for track in console_post_tracks {
                soundcraft_model::console::ConsolePlacement::Post.store(&mut s.edit, track);
            }
            s.edit.flags.extend(insert_keys);
            for track in console_bypassed_tracks {
                soundcraft_model::console::set_track_bypass(&mut s.edit, track, true);
            }
            soundcraft_model::recording::set_split_mono(s, split);
            s.edit.flags.extend(linked);
            s.edit.values.extend(source_timestamps);
            if let Some(depth) = pan_depth {
                s.edit.values.insert(soundcraft_model::STEREO_PAN_DEPTH.into(), depth);
            }
            Ok(json!({}))
        }),
    ]
}

fn record_mode(e: &mut Engine, p: &Value, mode: &str) -> Result<Value> {
    let s = e.session_mut();
    let on = p.get("value").and_then(Value::as_bool).unwrap_or(s.edit.record_mode != mode);
    s.edit.record_mode = if on { mode.to_string() } else { "normal".into() };
    Ok(json!({"record_mode": s.edit.record_mode}))
}

fn clip_auto_fade(e: &mut Engine, p: &Value) -> Result<Value> {
    let before = soundcraft_mix::automatic_clip_fade_ms(e.session());
    let Some(value) = p.get("ms") else {
        return Ok(json!({"ms": before}));
    };
    let ms = value
        .as_f64()
        .filter(|ms| ms.is_finite() && (0.0..=soundcraft_mix::MAX_AUTO_CLIP_FADE_MS).contains(ms))
        .ok_or_else(|| bad("setup.clip_auto_fade", "enter a fade length from 0 to 1000 ms"))?;
    if ms != before {
        let values = &mut e.session_mut().edit.values;
        if ms == 0.0 {
            values.remove(soundcraft_mix::AUTO_CLIP_FADE_KEY);
        } else {
            values.insert(soundcraft_mix::AUTO_CLIP_FADE_KEY.to_owned(), ms);
        }
    }
    Ok(json!({"ms": ms}))
}

fn record_input_delay(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.record_input_delay";
    if let Some(value) = p.get("samples") {
        let samples = value
            .as_i64()
            .filter(|samples| (0..=10_000_000).contains(samples))
            .ok_or_else(|| bad(ID, "give a whole `samples` delay from 0 to 10000000"))?;
        let edit = &mut e.session_mut().edit;
        if samples == 0 {
            edit.values.remove(crate::io::INPUT_DELAY_KEY);
        } else {
            edit.values.insert(crate::io::INPUT_DELAY_KEY.into(), samples as f64);
        }
    }
    Ok(json!({"samples": crate::io::input_delay(e.session())}))
}

fn midi_record_offset(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.midi_record_offset";
    if let Some(value) = p.get("samples") {
        let samples = value
            .as_i64()
            .filter(|samples| (-10_000_000..=10_000_000).contains(samples))
            .ok_or_else(|| bad(ID, "give a whole `samples` offset from -10000000 to 10000000"))?;
        let edit = &mut e.session_mut().edit;
        if samples == 0 {
            edit.values.remove(crate::io::RECORD_OFFSET_KEY);
        } else {
            edit.values.insert(crate::io::RECORD_OFFSET_KEY.into(), samples as f64);
        }
    }
    Ok(json!({"samples": crate::io::record_offset(&e.session().edit)}))
}

fn session_setup(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_model::recording::RecordingFormat;
    let fr = match str_param(p, "frame_rate") {
        Some(f) => {
            Some(FrameRate::ALL.into_iter().find(|r| r.label().eq_ignore_ascii_case(f)).ok_or_else(|| bad("setup.session", "unknown frame rate"))?)
        }
        None => None,
    };
    use soundcraft_model::{FeetFramesRate, SessionPosition};
    let film = p
        .get("feet_frames_rate")
        .map(|value| {
            if value.is_null() {
                return Ok(None);
            }
            let rate = match (value.as_str(), value.as_f64()) {
                (Some("24"), _) | (_, Some(24.0)) => Some(FeetFramesRate::Fps24),
                (Some("23.976"), _) | (_, Some(23.976)) => Some(FeetFramesRate::Fps23_976),
                _ => None,
            };
            rate.map(Some).ok_or_else(|| bad("setup.session", "Feet+Frames rate must be 24, 23.976 or null"))
        })
        .transpose()?;
    let bd = match p.get("bit_depth").map(|v| v.to_string().trim_matches('"').to_ascii_lowercase()) {
        Some(b) if b == "16" => Some(BitDepthSetting::Int16),
        Some(b) if b == "24" => Some(BitDepthSetting::Int24),
        Some(b) if b.starts_with("32") => Some(BitDepthSetting::Float32),
        Some(_) => return Err(bad("setup.session", "bit_depth must be 16, 24 or 32f")),
        None => None,
    };
    let tc = position_param(e, "setup.session", p, "timecode_start")?;
    let split = p.get("split_mono").map(|value| value.as_bool().ok_or_else(|| bad("setup.session", "`split_mono` must be a boolean"))).transpose()?;
    let recording_format = p
        .get("recording_format")
        .map(|format| format.as_str().and_then(RecordingFormat::parse).ok_or_else(|| bad("setup.session", "`recording_format` must be WAV or AIFF")))
        .transpose()?;
    let pan_depth = p
        .get("stereo_pan_depth_db")
        .map(|value| {
            value
                .as_f64()
                .filter(|depth| soundcraft_model::STEREO_PAN_DEPTHS.contains(depth))
                .ok_or_else(|| bad("setup.session", "stereo_pan_depth_db must be 0, -3, -4.5 or -6"))
        })
        .transpose()?;
    let mut meter_timing = soundcraft_model::meter_timing::MeterTiming::of(&e.session().edit);
    for (key, setting) in [("align_bus_meters", &mut meter_timing.busses), ("align_input_meters", &mut meter_timing.inputs)] {
        if let Some(value) = p.get(key) {
            *setting = value.as_bool().ok_or_else(|| bad("setup.session", format!("`{key}` must be a boolean")))?;
        }
    }
    let s = e.session_mut();
    meter_timing.store(&mut s.edit);
    if let Some(depth) = pan_depth {
        s.edit.values.insert(soundcraft_model::STEREO_PAN_DEPTH.into(), depth);
    }
    if let Some(f) = fr {
        s.frame_rate = f;
    }
    if let Some(film) = film {
        s.set_feet_frames_rate(film);
    }
    if let Some(b) = bd {
        s.bit_depth = b;
    }
    if let Some(format) = recording_format {
        format.store(s);
    }
    if let Some(split) = split {
        soundcraft_model::recording::set_split_mono(s, split);
    }
    if let Some(t) = tc {
        s.timecode_start = t;
    }
    if let Some(n) = p.get("name").and_then(Value::as_str) {
        s.name = n.to_string();
    }
    Ok(
        json!({"frame_rate": s.frame_rate.label(), "feet_frames_rate": s.feet_frames_rate_override().map(FeetFramesRate::id), "bit_depth": s.bit_depth, "sample_rate": s.sample_rate.hz(), "recording_format": RecordingFormat::of(s).label(), "split_mono": soundcraft_model::recording::split_mono(s), "stereo_pan_depth_db": soundcraft_model::stereo_pan_depth(&s.edit).unwrap_or(-3.0), "align_bus_meters": meter_timing.busses, "align_input_meters": meter_timing.inputs}),
    )
}
