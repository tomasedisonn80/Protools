//! Opt-in local OSC beat follower. The peer announces its quarter-note phase and rate.
//! Its clock affects transport playback, never the session tempo map or edit selections.
use crate::{
    SoundApp,
    localization::text,
    network_surface::wire::{self, Arg},
};
use serde_json::{Value, json};
use soundcraft_model::Session;
use soundcraft_time::{MAX_POSITION, Samples};
use std::net::{SocketAddr, UdpSocket};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

pub(crate) const COMMAND: &str = "setup.tempo_sync";
const ADDRESS: &str = "/soundcraft/tempo/beat";
const TIMEOUT: Duration = Duration::from_millis(650);
const TICK: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug)]
struct Pulse {
    sequence: i32,
    bpm: f64,
    beat: f64,
    running: bool,
    received: Instant,
}

impl Pulse {
    fn decode(data: &[u8], key: &str, now: Instant) -> Option<Self> {
        let packet = wire::decode(data).ok()?;
        let [Arg::Int(sequence), Arg::Text(token), Arg::Float(bpm), Arg::Float(beat), Arg::Int(running)] = packet.args.as_slice() else {
            return None;
        };
        if packet.address != ADDRESS
            || token != key
            || *sequence < 0
            || !(25.0..=400.0).contains(bpm)
            || !(0.0..=100_000.0).contains(beat)
            || !matches!(running, 0 | 1)
        {
            return None;
        }
        Some(Self { sequence: *sequence, bpm: f64::from(*bpm), beat: f64::from(*beat), running: *running == 1, received: now })
    }

    fn at(self, now: Instant) -> f64 {
        let advance = if self.running { now.saturating_duration_since(self.received).as_secs_f64() * self.bpm / 60.0 } else { 0.0 };
        self.beat + advance
    }
}

struct Input {
    port: u16,
    last: Arc<Mutex<Option<Pulse>>>,
    done: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
}

impl Input {
    fn bind(port: u16, key: String, ctx: egui::Context) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(("127.0.0.1", port))?;
        let port = socket.local_addr()?.port();
        socket.set_read_timeout(Some(Duration::from_millis(35)))?;
        let last = Arc::new(Mutex::new(None));
        let done = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let (publish, stop, fault) = (last.clone(), done.clone(), failed.clone());
        std::thread::Builder::new().name("osc-beat-sync".into()).spawn(move || {
            let mut data = [0; 512];
            let mut peer: Option<SocketAddr> = None;
            let mut previous = None::<Pulse>;
            while !stop.load(Ordering::Relaxed) {
                match socket.recv_from(&mut data) {
                    Ok((n, source)) if source.ip().is_loopback() && n < data.len() => {
                        let now = Instant::now();
                        let Some(pulse) = Pulse::decode(&data[..n], &key, now) else { continue };
                        let expired = previous.is_none_or(|last| now.saturating_duration_since(last.received) > TIMEOUT);
                        if !expired && (peer != Some(source) || previous.is_some_and(|last| pulse.sequence <= last.sequence)) {
                            continue;
                        }
                        peer = Some(source);
                        previous = Some(pulse);
                        *publish.lock().unwrap_or_else(PoisonError::into_inner) = Some(pulse);
                        ctx.request_repaint();
                    }
                    Ok(_) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => {
                        fault.store(true, Ordering::Relaxed);
                        ctx.request_repaint();
                        return;
                    }
                }
            }
        })?;
        Ok(Self { port, last, done, failed })
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct State {
    input: Option<Input>,
    window: bool,
    draft_port: u16,
    draft_key: String,
    pulse: Option<Pulse>,
    drives: bool,
    suspended: bool,
    status: &'static str,
    target: Option<Samples>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            input: None,
            window: false,
            draft_port: 50323,
            draft_key: String::new(),
            pulse: None,
            drives: false,
            suspended: false,
            status: "off",
            target: None,
        }
    }
}

impl State {
    fn report(&self) -> Value {
        json!({"port":self.input.as_ref().map(|input|input.port), "state":self.status,
            "bpm":self.pulse.map(|pulse|pulse.bpm), "beat":self.pulse.map(|pulse|pulse.beat), "target_sample":self.target})
    }
}

fn release(app: &mut SoundApp) {
    if std::mem::take(&mut app.tempo_sync.drives) {
        if app.is_playing() && !app.engine.transport.recording {
            app.stop_play();
        } else if let Some(player) = &app.player {
            player.set_speed(1.0);
        }
    }
    app.tempo_sync.target = None;
}

pub(crate) fn disconnect(app: &mut SoundApp) {
    release(app);
    app.tempo_sync.input = None;
    app.tempo_sync.pulse = None;
    app.tempo_sync.status = "off";
    app.tempo_sync.suspended = false;
}

pub(crate) fn toggle(app: &mut SoundApp, p: &Value) -> Value {
    app.tempo_sync.window = p.get("value").and_then(Value::as_bool).unwrap_or(!app.tempo_sync.window);
    json!({"value":app.tempo_sync.window})
}

pub(crate) fn command(app: &mut SoundApp, p: &Value, ctx: Option<egui::Context>) -> Result<Value, String> {
    let Some(port) = p.get("port") else { return Ok(app.tempo_sync.report()) };
    if port.is_null() {
        disconnect(app);
        return Ok(app.tempo_sync.report());
    }
    let port = port
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&v| v == 0 || v >= 1024)
        .ok_or_else(|| text("Choose an unreserved Tempo Sync port").to_owned())?;
    let token = p
        .get("token")
        .and_then(Value::as_str)
        .filter(|token| (8..=64).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)))
        .ok_or_else(|| text("Use an 8 to 64 character Tempo Sync key").to_owned())?;
    if app.engine.transport.recording
        || app.online_external_timecode()
        || app.transport_link.following()
        || (app.is_playing() && !app.tempo_sync.drives)
    {
        return Err(text("Stop other transport control before joining Tempo Sync").to_owned());
    }
    let ctx = ctx.or_else(|| app.docking_context.clone()).ok_or_else(|| text("Open the desktop to start Tempo Sync").to_owned())?;
    let new = Input::bind(port, token.to_owned(), ctx).map_err(|error| error.to_string())?;
    disconnect(app);
    app.tempo_sync.draft_key.clear();
    app.tempo_sync.input = Some(new);
    app.tempo_sync.status = "waiting";
    Ok(app.tempo_sync.report())
}

fn project(s: &Session, beat: f64, bpm: f64) -> Option<(Samples, f32)> {
    let ticks = (beat * soundcraft_midi::PPQ as f64).round() as i64;
    let next = ticks.saturating_add((soundcraft_midi::PPQ as i64 / 16).max(1));
    let at = s.tempo.tick_to_samples(ticks, s.sample_rate);
    let following = s.tempo.tick_to_samples(next, s.sample_rate);
    let quarter_frames = s.sample_rate.as_f64() * 60.0 / bpm;
    let speed = (following.saturating_sub(at) as f64) * 16.0 / quarter_frames;
    ((0..=MAX_POSITION).contains(&at) && (0.1..=4.0).contains(&speed)).then_some((at, speed as f32))
}

pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(input) = &app.tempo_sync.input else { return };
    ctx.request_repaint_after(TICK);
    if input.failed.load(Ordering::Relaxed) || app.engine.transport.recording || app.online_external_timecode() || app.transport_link.following() {
        disconnect(app);
        app.tempo_sync.status = "disconnected";
        return;
    }
    let incoming = input.last.lock().unwrap_or_else(PoisonError::into_inner).take();
    let now = Instant::now();
    if let Some(pulse) = incoming {
        app.tempo_sync.pulse = Some(pulse);
    }
    let Some(pulse) = app.tempo_sync.pulse else { return };
    if now.saturating_duration_since(pulse.received) > TIMEOUT {
        release(app);
        app.tempo_sync.status = "lost";
        app.tempo_sync.pulse = None;
        app.tempo_sync.suspended = false;
        return;
    }
    if !pulse.running {
        release(app);
        app.tempo_sync.status = "parked";
        app.tempo_sync.suspended = false;
        return;
    }
    if app.tempo_sync.drives && !app.is_playing() {
        // A local stop takes precedence until the peer sends another start.
        release(app);
        app.tempo_sync.suspended = true;
    }
    if app.tempo_sync.suspended || (app.is_playing() && !app.tempo_sync.drives) {
        app.tempo_sync.status = "suspended";
        return;
    }
    let Some((aim, rate)) = project(app.engine.session(), pulse.at(now), pulse.bpm) else {
        release(app);
        app.tempo_sync.status = "unsupported_rate";
        return;
    };
    let Some(player) = &app.player else {
        app.tempo_sync.status = "no_player";
        return;
    };
    app.tempo_sync.target = Some(aim);
    if !app.tempo_sync.drives {
        app.start_tempo_peer_playback(aim, rate);
        app.tempo_sync.drives = true;
    } else if incoming.is_some() {
        let rate_hz = app.engine.session().sample_rate.as_f64();
        let sample_error = aim.saturating_sub(player.position()) as f64;
        if sample_error.abs() > rate_hz * 0.14 {
            player.locate(aim);
            app.engine.transport.position = aim;
            player.set_speed(rate);
        } else {
            let correction = (sample_error / (rate_hz * 0.45)).clamp(-0.12, 0.12) as f32;
            player.set_speed((rate + correction).clamp(0.1, 4.0));
        }
    }
    app.tempo_sync.status = "following";
}

pub(crate) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    if !app.tempo_sync.window {
        return;
    }
    let mut open = true;
    egui::Window::new(text("Tempo Sync")).id(egui::Id::unique("tempo_sync_window")).open(&mut open).show(ctx, |ui| {
        let state = &mut app.tempo_sync;
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(text("Tempo Sync UDP port"));
            ui.add(egui::DragValue::new(&mut state.draft_port).range(1024..=65535)).labelled_by(label.id);
            let label = ui.label(text("Tempo Sync key"));
            ui.add(egui::TextEdit::singleline(&mut state.draft_key).password(true)).labelled_by(label.id);
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button(text("Follow tempo peer")).clicked() {
                action = Some(json!({"port":state.draft_port,"token":state.draft_key}));
            }
            if ui.add_enabled(state.input.is_some(), egui::Button::new(text("Disconnect tempo peer"))).clicked() {
                action = Some(json!({"port":null}));
            }
        });
        let status = match state.status {
            "waiting" => text("Waiting for the tempo peer"),
            "following" => text("Following the tempo peer"),
            "parked" => text("Tempo peer is stopped"),
            "lost" => text("Tempo peer signal lost"),
            "suspended" => text("Tempo Sync suspended by local transport"),
            "unsupported_rate" => text("Tempo peer rate is outside the playback range"),
            "no_player" => text("Tempo Sync needs a native playback engine"),
            "disconnected" => text("Tempo peer disconnected"),
            _ => text("Tempo Sync is off"),
        };
        let label = ui.label(status);
        label.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        ui.ctx().accesskit_node_builder(label.id, |node| node.set_live(egui::accesskit::Live::Polite));
        if let Some(pulse) = state.pulse {
            ui.label(crate::localized_format!("Peer tempo: {:.2} BPM", pulse.bpm));
        }
        if let Some(params) = action
            && let Err(error) = command(app, &params, Some(ctx.clone()))
        {
            app.ui.status = error;
        }
    });
    app.tempo_sync.window = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_packets_require_pairing_finite_values_and_a_valid_transport_state() {
        let packet = |token: &str, bpm: f32, beat: f32, running| {
            wire::packet(&wire::Message::new(
                ADDRESS,
                vec![Arg::Int(7), Arg::Text(token.into()), Arg::Float(bpm), Arg::Float(beat), Arg::Int(running)],
            ))
            .unwrap()
        };
        let received = Instant::now();
        let key = "same-key";
        let good = Pulse::decode(&packet(key, 120.0, 3.0, 1), key, received).unwrap();
        assert_eq!(good.sequence, 7);
        assert!((good.at(received + Duration::from_millis(250)) - 3.5).abs() < 1e-9);
        assert!(Pulse::decode(&packet("different", 120.0, 3.0, 1), key, received).is_none());
        assert!(Pulse::decode(&packet(key, f32::NAN, 3.0, 1), key, received).is_none());
        assert!(Pulse::decode(&packet(key, 120.0, 3.0, 5), key, received).is_none());
        let paused = Pulse::decode(&packet(key, 120.0, 3.0, 0), key, received).unwrap();
        assert_eq!(paused.at(received + Duration::from_millis(250)), 3.0);
    }

    #[test]
    fn follower_projects_musical_position_without_rewriting_the_tempo_map() {
        let session = Session::default();
        let (at, ratio) = project(&session, 4.0, 180.0).unwrap();
        let authored = session.tempo.tick_to_samples(4 * soundcraft_midi::PPQ as i64, session.sample_rate);
        assert_eq!(at, authored);
        assert!((ratio - 1.5).abs() < 0.01, "{ratio}");
        assert_ne!(at, (4.0 * 60.0 / 180.0 * session.sample_rate.as_f64()) as Samples);
    }

    #[cfg(all(feature = "pd-tempo-test", target_os = "linux"))]
    #[test]
    fn pure_data_peer_changes_tempo_and_soundcraft_audio_keeps_the_same_beat_phase() {
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let mut engine = soundcraft_engine::Engine::default();
        engine.session_mut().sample_rate = soundcraft_time::SampleRate::HZ_48000;
        let s = engine.session_mut();
        let track = s.add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Stereo, Some("Original beat fixture"));
        let wave: Vec<_> = (0..480_000).map(|i| ((i % 120) as f32 * std::f32::consts::TAU / 120.0).sin() * 0.2).collect();
        let source = soundcraft_engine::io::add_source(
            s,
            "Beat fixture",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![wave.clone(), wave] },
            None,
            soundcraft_model::FileFormat::Wav,
        );
        let clip = soundcraft_model::Clip::audio(s.new_clip_id(), "Beat fixture", source, 0, 0, 480_000);
        soundcraft_engine::edit::place_clip(s, track, clip);
        let original_rate = s.tempo.tick_to_samples(soundcraft_midi::PPQ as i64, s.sample_rate);
        let original_selection = s.edit.selection;
        let unrelated = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let other_rate = unrelated.engine.session().tempo.tick_to_samples(soundcraft_midi::PPQ as i64, unrelated.engine.session().sample_rate);
        let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        let ctx = egui::Context::default();
        let token = "dex-pd-fixture";
        let report = command(&mut app, &json!({"port":0,"token":token}), Some(ctx.clone())).unwrap();
        let pd = std::env::var_os("SOUNDCRAFT_TEST_PD").unwrap_or_else(|| "pd".into());
        let patch = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/codex-dex/fixtures/tempo-peer.pd");
        let startup = format!("dex-port {}; dex-key symbol {token}; dex-automate bang", report["port"].as_u64().unwrap());
        let mut peer = Child(
            std::process::Command::new(pd)
                .args(["-nogui", "-noaudio", "-stderr", "-open"])
                .arg(patch)
                .args(["-send", &startup])
                .stdout(std::process::Stdio::null())
                .spawn()
                .expect("install Pure Data or set SOUNDCRAFT_TEST_PD"),
        );
        let begin = Instant::now();
        let mut rendered = 0;
        let mut aligned = [0; 2];
        let mut audible = [0; 2];
        let mut changing = None;
        loop {
            let now = Instant::now();
            let target = (now.saturating_duration_since(begin).as_secs_f64() * 48_000.0) as usize;
            let amount = target.saturating_sub(rendered);
            let mut samples = vec![0.0; amount * 2];
            callback(&mut samples);
            rendered += amount;
            app.handle_transport(0.004);
            step(&mut app, &ctx);
            let player = app.player.as_ref().unwrap();
            if let Some(pulse) = app.tempo_sync.pulse {
                let fast = pulse.bpm > 150.0;
                let index = usize::from(fast);
                if fast {
                    changing.get_or_insert(now);
                }
                if pulse.beat > 0.6 && (!fast || now.saturating_duration_since(changing.unwrap()) > Duration::from_millis(200)) {
                    let ours = app.engine.session().tempo.samples_to_ticks_f(player.position(), app.engine.session().sample_rate)
                        / soundcraft_midi::PPQ as f64;
                    let error = (ours - pulse.at(Instant::now())).abs();
                    let rate = if fast { 1.5 } else { 1.0 };
                    if error < 0.125 && (player.speed() - rate).abs() < 0.1 && app.tempo_sync.status == "following" {
                        aligned[index] += 1;
                        if samples.iter().any(|value| value.abs() > 0.12) {
                            audible[index] += 1;
                        }
                    }
                }
            }
            if aligned.iter().all(|&observations| observations >= 20) && audible.iter().all(|&observations| observations >= 12) {
                break;
            }
            assert!(begin.elapsed() < Duration::from_secs(5), "aligned={aligned:?}, audible={audible:?}, {}", app.tempo_sync.report());
            assert!(peer.0.try_wait().unwrap().is_none(), "Pure Data exited early");
            std::thread::sleep(Duration::from_millis(4));
        }

        peer.0.kill().unwrap();
        peer.0.wait().unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while app.tempo_sync.status != "lost" {
            assert!(Instant::now() < until);
            step(&mut app, &ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.is_playing());
        assert_eq!(app.player.as_ref().unwrap().speed(), 1.0);
        assert_eq!(app.engine.session().edit.selection, original_selection);
        assert_eq!(app.engine.session().tempo.tick_to_samples(soundcraft_midi::PPQ as i64, app.engine.session().sample_rate), original_rate);
        assert!(!app.engine.can_undo());
        assert_eq!(unrelated.engine.session().tempo.tick_to_samples(soundcraft_midi::PPQ as i64, unrelated.engine.session().sample_rate), other_rate);
        assert!(!unrelated.is_playing());
    }
}
