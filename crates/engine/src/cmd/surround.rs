//! Surround mixing: the main output format and the surround panners of tracks and sends.
use super::{CommandSpec, always, bad, bool_or, f32_or, has_selection, str_param, tracks_required};

use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, Mixer, OutputPath, Route, SEND_SLOTS, Session, SurroundPan, TrackKind};

use soundcraft_model::{side_contribution, surround_height::HeightMode};

mod delivery_groups;
mod divergence;
mod glide;
mod height_commit;
mod object_presentation;
mod renderer_inputs;
mod renderer_motion;
mod renderer_returns;
mod spatial_cluster;
mod tracking_dsp;
mod trajectory;
mod transfer;

pub(crate) use transfer::can_map;

pub fn specs() -> Vec<CommandSpec> {
    let mut commands = vec![
        spatial_cluster::spec(),
        object_presentation::spec(),
        trajectory::spec(),
        transfer::spec(),
        divergence::spec(),
        glide::spec(),
        height_commit::spec(),
        renderer_motion::spec(),
        cmd!("setup.renderer_monitor_bus", "Select Renderer Monitor Bus", [], None, "{bus?: id|null}", always, renderer_monitor_bus),
        cmd!(
            "setup.renderer_monitor",
            "Renderer Monitor Profile",
            [],
            None,
            "{profile?: {downmix, trim_db: [output, center, surround, height]}}",
            always,
            renderer_monitor_profile
        ),
        cmd!(
            "mix.surround_pan",
            "Set Surround Pan",
            [],
            None,
            "{tracks?, x?: -1..1 (left..right), y?: -1..1 (back..front), z?: 0..1 (height), height_mode?: manual|front_rises|edges_rise, divergence?: 0..1, center?: 0..100, side?: 0..100, lfe_db?: -144..12, clear?: bool}",
            has_selection,
            surround_pan
        ),
        cmd!(
            "mix.send_surround_pan",
            "Set Send Surround Pan",
            [],
            None,
            "{track?, slot: 0..9|a..j, x?, y?, z?, divergence?, center?, lfe_db?, clear?: bool}",
            has_selection,
            send_surround_pan
        ),
        cmd!(
            "setup.main_format",
            "Main Output Format",
            [],
            None,
            "{format: stereo|LCR|Quad|5.0|5.1|6.1|7.0|7.1|7.1.2|5.1.4|7.1.4|9.1.6|1st Order Ambisonics…}",
            always,
            main_format
        ),
    ];
    commands.extend(delivery_groups::specs());
    commands.extend(renderer_inputs::specs());
    commands.extend(renderer_returns::specs());
    commands.extend(tracking_dsp::specs());
    commands
}

/// Apply the provided fields of `p` on top of `base`, clamped.
fn apply_fields(base: SurroundPan, p: &Value) -> SurroundPan {
    let mut sp = base;
    sp.x = f32_or(p, "x", sp.x);
    sp.y = f32_or(p, "y", sp.y);
    sp.z = f32_or(p, "z", sp.z);
    sp.divergence = f32_or(p, "divergence", sp.divergence);
    sp.center = f32_or(p, "center", sp.center);
    sp.lfe_db = f32_or(p, "lfe_db", sp.lfe_db);
    sp.sanitize();
    sp
}

/// The surround pan a mixer starts from: its own, else its stereo pan position on the front edge.
fn current(m: &Mixer) -> SurroundPan {
    m.surround.unwrap_or_else(|| SurroundPan::from_stereo(if m.pan.len() == 1 { m.pan.first().copied().unwrap_or(0.0) } else { 0.0 }))
}

fn surround_pan(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "mix.surround_pan";
    let tracks = tracks_required(e, id, p)?;
    let clear = bool_or(p, "clear", false);
    let height_mode = p
        .get("height_mode")
        .map(|value| value.as_str().and_then(HeightMode::parse).ok_or_else(|| bad(id, "choose manual, front_rises, or edges_rise height")))
        .transpose()?;
    let sides = p
        .get("side")
        .map(|value| {
            value
                .as_f64()
                .filter(|value| value.is_finite())
                .map(|value| value.clamp(0.0, 100.0) as f32)
                .ok_or_else(|| bad(id, "side contribution must be a percentage"))
        })
        .transpose()?;
    let finite = |key| p.get(key).and_then(Value::as_f64).is_some_and(f64::is_finite);
    let changes_space = height_mode.is_some() || sides.is_some() || ["x", "y", "z", "divergence", "center"].into_iter().any(finite);
    let s = e.session_mut();
    let mut out = Vec::new();
    for t in tracks {
        let flag = soundcraft_model::surround_lfe_only_flag(t);
        let was_lfe_only = s.edit.flag(&flag);
        let Some(tr) = s.track_mut(t) else { continue };
        if matches!(tr.kind, TrackKind::Master | TrackKind::Vca) {
            continue;
        }
        let lfe_only = !clear && !changes_space && (was_lfe_only || (tr.mixer.surround.is_none() && finite("lfe_db")));
        let mut base = current(&tr.mixer);
        if lfe_only {
            base.center = 0.0;
        }
        tr.mixer.surround = (!clear).then(|| apply_fields(base, p));
        let surround = tr.mixer.surround;
        if clear {
            soundcraft_model::surround_divergence::SurroundDivergence::default().store(&mut s.edit, t);
        }
        if let Some(percent) = if clear { Some(100.0) } else { sides } {
            side_contribution::set(&mut s.edit, t, percent);
        }
        out.push(json!({"track": t, "surround": surround, "side":side_contribution::read(&s.edit, t)}));
        s.edit.set_flag(&flag, lfe_only);
        if let Some(mode) = if clear { Some(HeightMode::Manual) } else { height_mode } {
            mode.store(&mut s.edit, t);
        }
    }
    Ok(json!({"tracks": out}))
}

fn send_surround_pan(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "mix.send_surround_pan";
    let t = tracks_required(e, id, p)?.first().copied().ok_or_else(|| bad(id, "no track"))?;
    let slot = send_slot(p).ok_or_else(|| bad(id, format!("`slot` must be 0..{} or a..j", SEND_SLOTS - 1)))?;
    let clear = bool_or(p, "clear", false);
    let s = e.session_mut();
    let tr = s.track_mut(t).ok_or_else(|| bad(id, "no track"))?;
    let base = current(&tr.mixer);
    let snd = tr.mixer.sends.get_mut(slot).and_then(Option::as_mut).ok_or_else(|| bad(id, "empty send slot"))?;
    let start = snd.surround.unwrap_or(if snd.follow_main_pan { base } else { SurroundPan::from_stereo(snd.pan) });
    snd.surround = if clear { None } else { Some(apply_fields(start, p)) };
    Ok(json!({"track": t, "slot": slot, "surround": snd.surround}))
}

fn send_slot(p: &Value) -> Option<usize> {
    let v = p.get("slot")?;
    let i = match (v.as_u64(), v.as_str()) {
        (Some(n), _) => usize::try_from(n).ok()?,
        (_, Some(s)) => {
            let s = s.trim().to_ascii_lowercase();
            match s.as_bytes() {
                [c @ b'a'..=b'j'] => usize::from(c - b'a'),
                _ => s.parse().ok()?,
            }
        }
        _ => return None,
    };
    (i < SEND_SLOTS).then_some(i)
}

/// Set the main output path's format (creating it if missing) and resize master faders to match.
pub fn set_main_format(s: &mut Session, fmt: ChannelFormat) {
    let n = fmt.channels();
    let new_name = format!("Out 1-{n}");
    match s.outputs.first_mut() {
        Some(o) => {
            o.format = fmt;
            // Rename the default-style "Out 1-N" path to the new width; custom names stay.
            let default_style = o.name.strip_prefix("Out 1-").is_some_and(|x| x.parse::<usize>().is_ok());
            if default_style && o.name != new_name {
                let old = std::mem::replace(&mut o.name, new_name.clone());
                soundcraft_model::route_color::rename_output(&mut s.edit, &old, &new_name);
                soundcraft_model::io_paths::rename_output_links(&mut s.edit, &old, &new_name);
                for t in &mut s.tracks {
                    if t.mixer.output == Route::Hardware(old.clone()) {
                        t.mixer.output = Route::Hardware(new_name.clone());
                    }
                }
            }
        }
        None => s.outputs.push(OutputPath { name: new_name, first_channel: 0, format: fmt }),
    }
    for t in s.tracks.iter_mut().filter(|t| t.kind == TrackKind::Master) {
        if t.format != fmt {
            t.format = fmt;
            t.mixer.pan = Mixer::new(fmt).pan;
        }
    }
}

fn main_format(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "setup.main_format";
    let name = str_param(p, "format").ok_or_else(|| bad(id, "`format` required"))?;
    let fmt = ChannelFormat::from_id(name).ok_or_else(|| bad(id, format!("unknown format `{name}`")))?;
    if !(2..=16).contains(&fmt.channels()) {
        return Err(bad(id, format!("the main output must have 2 to 16 channels (`{}` has {})", fmt.label(), fmt.channels())));
    }
    let s = e.session_mut();
    set_main_format(s, fmt);
    Ok(json!({"format": fmt.label(), "channels": fmt.channels(), "output": s.outputs.first().map(|o| o.name.clone())}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_audio::AudioBuffer;
    use soundcraft_model::{Clip, SourceAudio, SourceId};
    use std::sync::Arc;

    #[test]
    fn main_format_resizes_masters_and_renames_the_path() {
        let mut e = crate::demo::demo_engine();
        assert_eq!(e.session().main_format(), ChannelFormat::Stereo);
        let r = e.execute("setup.main_format", &json!({"format": "5.1"})).unwrap();
        assert_eq!(r["channels"], 6);
        assert_eq!(e.session().main_format(), ChannelFormat::Surround51);
        assert_eq!(e.session().outputs[0].name, "Out 1-6");
        assert!(e.session().tracks.iter().filter(|t| t.kind == TrackKind::Master).all(|t| t.format == ChannelFormat::Surround51));
        let out = soundcraft_mix::render_range(e.session(), soundcraft_time::Range::new(0, 4800), 512);
        assert_eq!(out.len(), 6);
        assert!(e.execute("setup.main_format", &json!({"format": "mono"})).is_err());
        assert!(e.execute("setup.main_format", &json!({"format": "nope"})).is_err());
        assert!(e.undo());
        assert_eq!(e.session().main_format(), ChannelFormat::Stereo);
        let insp = crate::inspect::session(&e, false);
        assert_eq!(insp["main_format"], "Stereo");
    }

    #[test]
    fn surround_pan_commands() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"count": 1, "format": "mono"})).unwrap();
        let t = e.session().tracks[0].id;
        e.execute("mix.surround_pan", &json!({"track": t.0, "x": -0.5, "divergence": 2.0})).unwrap();
        let sp = e.session().track(t).unwrap().mixer.surround.unwrap();
        assert_eq!((sp.x, sp.y, sp.divergence), (-0.5, 1.0, 1.0));
        e.execute("mix.surround_pan", &json!({"track": t.0, "y": f64::MAX})).unwrap();
        assert_eq!(e.session().track(t).unwrap().mixer.surround.unwrap().x, -0.5, "fields not given are kept");
        let insp = crate::inspect::session(&e, false);
        assert_eq!(insp["tracks"][0]["surround"]["x"], -0.5);
        e.execute("mix.surround_pan", &json!({"track": t.0, "clear": true})).unwrap();
        assert!(e.session().track(t).unwrap().mixer.surround.is_none());
        // Sends.
        assert!(e.execute("mix.send_surround_pan", &json!({"track": t.0, "slot": "a", "x": 1.0})).is_err(), "empty slot");
        e.execute("mix.new_bus", &json!({"name": "FX"})).unwrap();
        e.execute("mix.send", &json!({"track": t.0, "slot": 0, "bus": "FX"})).unwrap();
        e.execute("mix.send_surround_pan", &json!({"track": t.0, "slot": "a", "x": 1.0, "y": -1.0})).unwrap();
        let snd = e.session().track(t).unwrap().mixer.sends[0].clone().unwrap();
        assert_eq!(snd.surround.map(|s| (s.x, s.y)), Some((1.0, -1.0)));
        assert!(e.execute("mix.send_surround_pan", &json!({"track": t.0, "slot": 12})).is_err());
    }

    #[test]
    fn surround_bounce_writes_every_channel_with_its_mask() {
        let mut e = Engine::default();
        e.execute("setup.main_format", &json!({"format": "7.1"})).unwrap();
        e.execute("track.new", &json!({"count": 1, "format": "mono"})).unwrap();
        let t = e.session().tracks[0].id;
        {
            let s = e.session_mut();
            s.pool.insert(SourceId(77), Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 4800]] })));
            let cid = s.new_clip_id();
            s.track_mut(t).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(cid, "dc", SourceId(77), 0, 0, 4800));
        }
        e.execute("mix.surround_pan", &json!({"track": t.0, "x": 0.0, "y": 1.0})).unwrap();
        let dir = std::env::temp_dir().join(format!("sc-surround-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mix.wav");
        let ps = path.to_string_lossy().to_string();
        e.execute("file.bounce_mix", &json!({"path": ps, "start": 0, "end": 4800, "bit_depth": "32f"})).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(craft_audio::probe(&bytes, None).unwrap().layout.mask(), Some(0x63F));
        let (_, buf) = craft_audio::decode(&bytes, Some("wav")).unwrap();
        assert_eq!(buf.channels.len(), 8);
        assert!((buf.channels[2][1000] - 0.25).abs() < 1e-5, "front centre lands on C");
        // ITU stereo fold-down.
        e.execute("file.bounce_mix", &json!({"path": ps, "start": 0, "end": 4800, "bit_depth": "32f", "fold_down": "stereo"})).unwrap();
        let (_, buf) = craft_audio::decode(&std::fs::read(&path).unwrap(), Some("wav")).unwrap();
        assert_eq!(buf.channels.len(), 2);
        assert!((buf.channels[0][1000] - 0.25 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
        e.execute("file.bounce_mix", &json!({"path": ps, "start": 0, "end": 4800, "bit_depth": "32f", "fold_down": "mono"})).unwrap();
        let (_, mono) = craft_audio::decode(&std::fs::read(&path).unwrap(), Some("wav")).unwrap();
        assert_eq!(mono.num_channels(), 1);
        assert_eq!(mono.frames(), buf.frames());
        assert!((mono.channels[0][1000] - (buf.channels[0][1000] + buf.channels[1][1000]) * 0.5).abs() < 1e-4);
        assert!(e.execute("file.bounce_mix", &json!({"path": ps, "fold_down": "quad"})).is_err());
        // Stems follow the main format too.
        let sdir = dir.join("stems");
        let r = e.execute("file.bounce_stems", &json!({"dir": sdir.to_string_lossy(), "start": 0, "end": 4800})).unwrap();
        let f = r["files"][0].as_str().unwrap().to_string();
        let (_, buf) = craft_audio::decode(&std::fs::read(&f).unwrap(), Some("wav")).unwrap();
        assert_eq!(buf.channels.len(), 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn automatic_height_follows_a_horizontal_path_and_retains_manual_elevation() {
        let mut engine = Engine::default();
        engine.execute("setup.main_format", &json!({"format":"7.1.4"})).unwrap();
        engine.execute("track.new", &json!({"name":"Orbit","format":"mono"})).unwrap();
        let track = engine.session().track_by_name("Orbit").unwrap().id;
        let session = engine.session_mut();
        let buffer = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 1024]] };
        let source = crate::io::add_source(session, "Original mono signal", buffer, None, soundcraft_model::FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Original mono signal", source, 0, 0, 1024);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        let levels = |engine: &Engine| {
            let s = engine.session();
            let audio = soundcraft_mix::render_range(s, soundcraft_time::Range::new(0, 1024), 128);
            audio
                .iter()
                .zip(s.main_format().speakers())
                .filter(|(_, speaker)| speaker.is_height())
                .map(|(channel, _)| channel[200].powi(2))
                .sum::<f32>()
        };
        engine.execute("mix.surround_pan", &json!({"track":track,"x":0.2,"y":-1.0,"z":0.25})).unwrap();
        let manual = levels(&engine);
        assert!(manual > 0.001);
        for y in [0.0, 1.0] {
            engine.execute("mix.surround_pan", &json!({"track":track,"y":y})).unwrap();
            assert!((levels(&engine) - manual).abs() < 0.000_001);
        }
        engine.execute("mix.surround_pan", &json!({"track":track,"height_mode":"front_rises","y":-1.0})).unwrap();
        assert_eq!(levels(&engine), 0.0);
        engine.execute("mix.surround_pan", &json!({"track":track,"y":0.0})).unwrap();
        let middle = levels(&engine);
        assert!(middle > manual + 0.01);
        engine.execute("mix.surround_pan", &json!({"track":track,"y":1.0})).unwrap();
        assert!(levels(&engine) > middle + 0.01);
        assert_eq!(engine.session().track(track).unwrap().mixer.surround.unwrap().z, 0.25);
        let (bytes, _) = crate::io::session_bundle(engine.session()).unwrap();
        let mut reopened = Engine::default();
        crate::io::open_session_bytes(&mut reopened, "Elevation.scraftz", &bytes).unwrap();
        assert_eq!(levels(&reopened), levels(&engine));
        reopened.execute("mix.surround_pan", &json!({"track":track,"height_mode":"manual"})).unwrap();
        assert!((levels(&reopened) - manual).abs() < 0.000_001);
    }

    #[test]
    fn height_trajectory_points_are_drawn_through_the_automation_command() {
        use soundcraft_model::surround_automation::SurroundLane;
        let mut engine = Engine::default();
        engine.execute("setup.main_format", &json!({"format":"7.1.4"})).unwrap();
        engine.execute("track.new", &json!({"name":"Flying object","format":"mono"})).unwrap();
        let track = engine.session().track_by_name("Flying object").unwrap().id;
        engine.execute("mix.surround_pan", &json!({"track":track,"x":0.5,"y":-0.25,"z":0.0})).unwrap();
        for (at, height) in [(0, 0.0), (1024, 1.0)] {
            engine.execute("automation.set_point", &json!({"track":track,"param":SurroundLane::Height.id(),"at":at,"value":height})).unwrap();
        }
        let low = SurroundLane::read_position(engine.session().track(track).unwrap(), &engine.session().edit, 0);
        let high = SurroundLane::read_position(engine.session().track(track).unwrap(), &engine.session().edit, 1024);
        assert_eq!((low.x, low.y), (0.5, -0.25));
        assert_eq!((high.x, high.y), (low.x, low.y), "the drawn trajectory keeps the lateral position");
        assert!(low.z < 0.05 && high.z > 0.95, "the points move the object upward: {low:?} {high:?}");
    }

    #[test]
    fn side_contribution_replaces_the_discrete_side_channel_with_a_power_matched_phantom() {
        use soundcraft_model::{FileFormat, Speaker};
        let mut engine = Engine::default();
        engine.execute("setup.main_format", &json!({"format":"7.1"})).unwrap();
        engine.execute("track.new", &json!({"name":"Side source","format":"mono"})).unwrap();
        let track = engine.session().track_by_name("Side source").unwrap().id;
        let s = engine.session_mut();
        let source =
            crate::io::add_source(s, "Side probe", AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 1024]] }, None, FileFormat::Wav);
        let clip = Clip::audio(s.new_clip_id(), "Side probe", source, 0, 0, 1024);
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        engine.execute("mix.surround_pan", &json!({"track":track,"x":-1.0,"y":0.0,"lfe_db":-12.0})).unwrap();
        let measure = |engine: &Engine| {
            let s = engine.session();
            let pcm = soundcraft_mix::render_range(s, soundcraft_time::Range::new(0, 1024), 128);
            s.main_format().speakers().iter().copied().zip(pcm.iter().map(|channel| channel[300])).collect::<std::collections::HashMap<_, _>>()
        };
        let before = measure(&engine);
        let pan = engine.session().track(track).unwrap().mixer.surround;
        assert!(before[&Speaker::Lss] > 0.24 && before[&Speaker::Lfe] > 0.03);
        engine.execute("mix.surround_pan", &json!({"track":track,"side":50.0})).unwrap();
        let half = measure(&engine);
        assert!((half[&Speaker::Lss] - before[&Speaker::Lss] * std::f32::consts::FRAC_1_SQRT_2).abs() < 1.0e-5);
        engine.execute("mix.surround_pan", &json!({"track":track,"side":0.0})).unwrap();
        let phantom = measure(&engine);
        assert_eq!(phantom[&Speaker::Lss], 0.0);
        assert!(phantom[&Speaker::L] > 0.05 && phantom[&Speaker::Lrs] > 0.05);
        assert_eq!(
            (phantom[&Speaker::R], phantom[&Speaker::Rrs], phantom[&Speaker::Lfe]),
            (before[&Speaker::R], before[&Speaker::Rrs], before[&Speaker::Lfe])
        );
        let total = |levels: &std::collections::HashMap<Speaker, f32>| levels.values().map(|gain| gain * gain).sum::<f32>();
        assert!((total(&phantom) - total(&before)).abs() < 1.0e-6);
        assert_eq!(engine.session().track(track).unwrap().mixer.surround, pan);
        let (bytes, _) = crate::io::session_bundle(engine.session()).unwrap();
        let mut reopened = Engine::default();
        crate::io::open_session_bytes(&mut reopened, "Side contribution.scraftz", &bytes).unwrap();
        assert_eq!(measure(&reopened), phantom);
    }

    #[test]
    fn selecting_a_renderer_monitor_layout_leaves_the_project_output_alone() {
        use soundcraft_model::renderer_monitor;
        let mut e = Engine::default();
        e.execute("setup.main_format", &json!({"format":"5.1"})).unwrap();
        let outputs = e.session().outputs.clone();
        let stereo = e.execute("mix.new_bus", &json!({"name":"Stereo Monitor","format":"stereo"})).unwrap()["bus"].as_u64().unwrap();
        let surround = e.execute("mix.new_bus", &json!({"name":"Wide Monitor","format":"5.1"})).unwrap()["bus"].as_u64().unwrap();

        let report = e.execute("setup.renderer_monitor_bus", &json!({"bus":stereo})).unwrap();
        assert_eq!(report["bus"], stereo);
        assert_eq!(renderer_monitor::bus(e.session()).map(|bus| bus.format), Some(ChannelFormat::Stereo));
        assert_eq!(e.session().main_format(), ChannelFormat::Surround51, "the project output keeps its 5.1 format");
        assert_eq!(e.session().outputs, outputs, "the stored delivery paths are unchanged");

        e.execute("setup.renderer_monitor_bus", &json!({"bus":surround})).unwrap();
        assert_eq!(renderer_monitor::bus(e.session()).map(|bus| bus.format), Some(ChannelFormat::Surround51));
        assert_eq!(e.session().main_format(), ChannelFormat::Surround51);
        assert_eq!(
            soundcraft_mix::render_range(e.session(), soundcraft_time::Range::new(0, 64), 64).len(),
            6,
            "bounce still renders the project layout"
        );

        e.execute("setup.main_format", &json!({"format":"stereo"})).unwrap();
        assert_eq!(e.session().main_format(), ChannelFormat::Stereo, "the project output switches to stereo");
        assert_eq!(renderer_monitor::bus(e.session()).map(|bus| bus.format), Some(ChannelFormat::Surround51), "the monitor stays 5.1");
        assert_eq!(
            soundcraft_mix::render_range(e.session(), soundcraft_time::Range::new(0, 64), 64).len(),
            2,
            "the bounce follows the stereo project output"
        );
        e.execute("setup.main_format", &json!({"format":"5.1"})).unwrap();
        assert_eq!(e.session().main_format(), ChannelFormat::Surround51, "the project output returns to 5.1");

        e.execute("setup.renderer_monitor_bus", &json!({"bus":null})).unwrap();
        assert!(renderer_monitor::bus(e.session()).is_none());
        assert!(e.execute("setup.renderer_monitor_bus", &json!({"bus":9999})).is_err());
    }
}

fn renderer_monitor_profile(engine: &mut Engine, args: &Value) -> Result<Value> {
    use soundcraft_model::renderer_monitor::Profile;

    let current = Profile::read(&engine.session().edit);
    let Some(profile) = args.get("profile") else { return Ok(json!({"profile":current})) };
    let profile: Profile = serde_json::from_value(profile.clone()).map_err(|error| bad("setup.renderer_monitor", error.to_string()))?;
    if !profile.is_valid() {
        return Err(bad("setup.renderer_monitor", "monitor trim values must be between -24 and 12 dB"));
    }
    if profile != current {
        profile.store(&mut engine.session_mut().edit);
    }
    Ok(json!({"profile":profile}))
}

fn renderer_monitor_bus(engine: &mut Engine, params: &Value) -> Result<Value> {
    use soundcraft_model::{BusId, renderer_monitor};
    let current = renderer_monitor::bus(engine.session()).map(|bus| bus.id);
    let Some(value) = params.get("bus") else { return Ok(json!({"bus":current})) };
    let bus = if value.is_null() {
        None
    } else {
        let id = value
            .as_u64()
            .map(BusId)
            .filter(|&id| renderer_monitor::available(engine.session(), id))
            .ok_or_else(|| bad("setup.renderer_monitor_bus", "select an existing mix bus outside the raw renderer inputs"))?;
        Some(id)
    };
    if current != bus {
        renderer_monitor::set_bus(&mut engine.session_mut().edit, bus);
    }
    Ok(json!({"bus":bus}))
}
