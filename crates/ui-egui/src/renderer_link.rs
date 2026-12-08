//! A native client for the SoundCraft renderer status protocol.
use egui::Ui;
use serde::Deserialize;
use serde_json::{Value, json};
use soundcraft_model::{
    Session,
    renderer_inputs::{InputDeclaration, PositionUpdate},
};
use soundcraft_time::FrameRate;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

const IO_TIMEOUT: Duration = Duration::from_millis(800);
const PING_INTERVAL: Duration = Duration::from_millis(300);
const MAX_RESPONSE: u64 = 8192;

enum State {
    Idle,
    Connecting,
    Connected(RateLimits),
    Lost(String),
}

pub(crate) struct Client {
    endpoint: String,
    state: State,
    events: Option<Receiver<State>>,
    stop: Option<Sender<()>>,
    last_import: Option<(u64, Vec<String>)>,
    motion: Option<Receiver<Vec<PositionUpdate>>>,
    record_motion: bool,
}

impl Default for Client {
    fn default() -> Self {
        Self {
            endpoint: "127.0.0.1:9952".into(),
            state: State::Idle,
            events: None,
            stop: None,
            last_import: None,
            motion: None,
            record_motion: false,
        }
    }
}

impl Client {
    fn disconnect(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        self.events = None;
        self.state = State::Idle;
        self.last_import = None;
        self.motion = None;
        self.record_motion = false;
    }

    fn connect(&mut self, ctx: &egui::Context) {
        self.disconnect();
        let (events, incoming) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let (send_motion, motion) = mpsc::sync_channel(8);
        let endpoint = self.endpoint.trim().to_owned();
        let ctx = ctx.clone();
        self.events = Some(incoming);
        self.motion = Some(motion);
        self.stop = Some(stop);
        self.state = State::Connecting;
        let worker = std::thread::Builder::new().name("renderer-link".into()).spawn(move || {
            let send = |state| {
                let _ = events.send(state);
                ctx.request_repaint();
            };
            let position = |updates| {
                if send_motion.try_send(updates).is_ok() {
                    ctx.request_repaint();
                }
            };
            if let Err(error) = serve(&endpoint, &stopped, &send, &position) {
                send(State::Lost(error.to_string()));
            }
        });
        if let Err(error) = worker {
            self.events = None;
            self.motion = None;
            self.stop = None;
            self.state = State::Lost(error.to_string());
        }
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, session: &Session, playing: bool) -> Actions {
        let mut import = None;
        let text = crate::localization::text;
        if let Some(events) = &self.events {
            for state in events.try_iter() {
                self.state = state;
            }
        }
        let active = matches!(self.state, State::Connecting | State::Connected(_));
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(text("Renderer Endpoint"));
            ui.add_enabled(!active, egui::TextEdit::singleline(&mut self.endpoint).desired_width(150.0)).labelled_by(label.id);
            if active {
                if ui.button(text("Disconnect Renderer")).clicked() {
                    self.disconnect();
                }
            } else if ui.add_enabled(!self.endpoint.trim().is_empty(), egui::Button::new(text("Connect Renderer"))).clicked() {
                self.connect(ui.ctx());
            }
        });
        match &self.state {
            State::Idle => {
                ui.label(text("Renderer Offline"));
            }
            State::Connecting => {
                ui.label(text("Connecting to Renderer"));
            }
            State::Connected(limits) => {
                ui.label(text("Renderer Connected"));
                let compatible = limits.supports(session);
                ui.add_enabled(compatible, egui::Checkbox::new(&mut self.record_motion, text("Record Renderer Motion")));
                limits.show(ui, session);

                if !limits.inputs.is_empty() && ui.add_enabled(compatible, egui::Button::new(text("Import Renderer Inputs"))).clicked() {
                    import = Some(limits.inputs.clone());
                }
            }
            State::Lost(reason) => {
                ui.label(text("Renderer Connection Lost")).on_hover_text(reason.as_str());
            }
        }
        if let Some((count, conflicts)) = &self.last_import {
            ui.label(crate::localized_format!("Imported {count} renderer inputs", count = count));
            for name in conflicts {
                ui.label(crate::localized_format!("Skipped renderer input {name} because its name or address is already used", name = name));
            }
        }
        let positions = self.drain_positions(session, playing);
        Actions { import, positions }
    }

    pub(crate) fn drain_positions(&self, session: &Session, playing: bool) -> Vec<PositionUpdate> {
        let accept = playing && self.record_motion && matches!(&self.state, State::Connected(limits) if limits.supports(session));
        let Some(events) = &self.motion else { return Vec::new() };
        let pending = events.try_iter().flatten();
        if accept {
            pending.collect()
        } else {
            pending.for_each(drop);
            Vec::new()
        }
    }

    pub(crate) fn disarm_motion(&mut self) {
        self.record_motion = false;
    }

    pub(crate) fn record_import(&mut self, report: &Value) {
        let count = report["imported"].as_u64().unwrap_or(0);
        let conflicts = report["conflicts"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        self.last_import = Some((count, conflicts));
    }
}

pub(crate) struct Actions {
    pub(crate) import: Option<Vec<InputDeclaration>>,
    pub(crate) positions: Vec<PositionUpdate>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.disconnect();
    }
}

#[derive(Deserialize)]
struct RateLimits {
    #[serde(default)]
    sample_rates: Vec<u32>,
    #[serde(default)]
    timecode_rates: Vec<TimecodeRate>,
    #[serde(default)]
    inputs: Vec<InputDeclaration>,
}

#[derive(Deserialize)]
struct TimecodeRate {
    numerator: u32,
    denominator: u32,
    #[serde(default)]
    drop_frame: bool,
}

impl TimecodeRate {
    fn allows(&self, frame_rate: FrameRate) -> bool {
        let (num, den) = frame_rate.rational();
        self.numerator > 0
            && self.denominator > 0
            && i64::from(self.numerator) * den == i64::from(self.denominator) * num
            && self.drop_frame == frame_rate.is_drop()
    }
}

impl RateLimits {
    fn support_by_rate(&self, session: &Session) -> (bool, bool) {
        let sample_rate = self.sample_rates.is_empty() || self.sample_rates.contains(&session.sample_rate.hz());
        let timecode = self.timecode_rates.is_empty() || self.timecode_rates.iter().any(|capability| capability.allows(session.frame_rate));
        (sample_rate, timecode)
    }

    fn supports(&self, session: &Session) -> bool {
        let (sample_rate, timecode) = self.support_by_rate(session);
        sample_rate && timecode
    }

    fn show(&self, ui: &mut Ui, session: &Session) -> bool {
        if self.sample_rates.is_empty() && self.timecode_rates.is_empty() {
            return true;
        }
        let rate = session.sample_rate.hz();
        let (valid_sample_rate, valid_timecode) = self.support_by_rate(session);
        if !valid_sample_rate {
            ui.label(crate::localized_format!("Renderer does not support the session sample rate of {rate} Hz", rate = rate));
        }
        if !valid_timecode {
            ui.label(crate::localized_format!(
                "Renderer does not support the session timecode rate of {rate} fps",
                rate = session.frame_rate.label()
            ));
        }
        if valid_sample_rate && valid_timecode {
            ui.label(crate::localization::text("Renderer accepts the session rates"));
        }
        valid_sample_rate && valid_timecode
    }
}

fn serve(endpoint: &str, stop: &Receiver<()>, send: &impl Fn(State), motion: &impl Fn(Vec<PositionUpdate>)) -> io::Result<()> {
    let stream = endpoint
        .to_socket_addrs()?
        .take(4)
        .find_map(|address| TcpStream::connect_timeout(&address, IO_TIMEOUT).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "Could not connect to the renderer endpoint"))?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut stream = BufReader::new(stream);
    let reply = exchange(&mut stream, &json!({"type":"hello","version":1}))?;
    if reply["type"] != "renderer" || reply["version"] != 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The renderer did not negotiate protocol version 1"));
    }
    send(State::Connected(serde_json::from_value(reply)?));
    while matches!(stop.recv_timeout(PING_INTERVAL), Err(RecvTimeoutError::Timeout)) {
        let reply = exchange(&mut stream, &json!({"type":"ping"}))?;
        if reply["type"] != "pong" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "The renderer did not acknowledge a status ping"));
        }
        if let Some(points) = reply.get("positions")
            && let Ok(points) = serde_json::from_value::<Vec<PositionUpdate>>(points.clone())
        {
            motion(points);
        }
    }
    Ok(())
}

fn exchange(stream: &mut BufReader<TcpStream>, request: &Value) -> io::Result<Value> {
    serde_json::to_writer(stream.get_mut(), request)?;
    stream.get_mut().write_all(b"\n")?;
    let mut bytes = Vec::new();
    stream.by_ref().take(MAX_RESPONSE).read_until(b'\n', &mut bytes)?;
    if bytes.last() != Some(&b'\n') {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "The renderer closed the connection or sent an incomplete response"));
    }
    serde_json::from_slice(&bytes).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Services, SoundApp};
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;
    use std::net::TcpListener;

    pub(super) fn read_request(stream: &mut BufReader<TcpStream>) -> Value {
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        if line.is_empty() { Value::Null } else { serde_json::from_str(&line).unwrap() }
    }

    pub(super) fn send_reply(stream: &mut BufReader<TcpStream>, value: Value) {
        serde_json::to_writer(stream.get_mut(), &value).unwrap();
        stream.get_mut().write_all(b"\n").unwrap();
    }

    fn accept_renderer(listener: &TcpListener) -> BufReader<TcpStream> {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut stream = BufReader::new(stream);
        assert_eq!(read_request(&mut stream), json!({"type":"hello","version":1}));
        send_reply(&mut stream, json!({"type":"renderer","version":1}));
        stream
    }

    pub(super) fn wait_for(harness: &mut Harness<'_, SoundApp>, label: &str) {
        for _ in 0..150 {
            harness.run_steps(1);
            if harness.query_by_label(label).is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        harness.get_by_label(label);
    }

    #[test]
    fn renderer_reports_a_real_link_loss_then_reconnects_with_routing_intact() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let (drop_link, dropped) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let first = accept_renderer(&listener);
            dropped.recv_timeout(Duration::from_secs(3)).unwrap();
            drop(first);
            let mut second = accept_renderer(&listener);
            let request = read_request(&mut second);
            if request["type"] == "ping" {
                send_reply(&mut second, json!({"type":"pong"}));
            }
        });
        let mut engine = Engine::default();
        let inputs = engine.execute("setup.create_renderer_inputs", &json!({})).unwrap();
        let mut app = SoundApp::new(engine, None, Services::default());
        app.renderer_link.endpoint = endpoint.to_string();
        app.run("window.renderer", json!({"value":true})).unwrap();
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
                |ui, app| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(3);
        harness.get_by_label("Connect Renderer").click();
        wait_for(&mut harness, "Renderer Connected");
        drop_link.send(()).unwrap();
        wait_for(&mut harness, "Renderer Connection Lost");
        harness.get_by_label("Connect Renderer").click();
        wait_for(&mut harness, "Renderer Connected");
        assert_eq!(harness.state_mut().run("setup.renderer_inputs", json!({})).unwrap(), inputs);
        harness.get_by_label("Disconnect Renderer").click();
        wait_for(&mut harness, "Renderer Offline");
        server.join().unwrap();
    }
}

#[cfg(test)]
mod rate_tests {
    use super::tests::{read_request, send_reply, wait_for};
    use super::*;
    use crate::{Services, SoundApp};
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;
    use std::net::TcpListener;

    #[test]
    fn renderer_reports_audio_rate_and_drop_frame_mismatches_and_accepts_a_compatible_session() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut stream = BufReader::new(stream);
            assert_eq!(read_request(&mut stream), json!({"type":"hello","version":1}));
            send_reply(
                &mut stream,
                json!({
                    "type":"renderer","version":1,"sample_rates":[48000],
                    "timecode_rates":[{"numerator":60000,"denominator":2002,"drop_frame":true}],
                }),
            );
            while read_request(&mut stream)["type"] == "ping" {
                send_reply(&mut stream, json!({"type":"pong"}));
            }
        });
        let mut engine = Engine::default();
        engine.execute("session.new", &json!({"name":"High sample rate","sample_rate":96000})).unwrap();
        engine.execute("setup.session", &json!({"frame_rate":"29.97"})).unwrap();
        let mut app = SoundApp::new(engine, None, Services::default());
        app.renderer_link.endpoint = endpoint.to_string();
        app.run("window.renderer", json!({"value":true})).unwrap();
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
                |ui, app| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(3);
        harness.get_by_label("Connect Renderer").click();
        wait_for(&mut harness, "Renderer does not support the session sample rate of 96000 Hz");
        harness.get_by_label("Renderer does not support the session timecode rate of 29.97 fps");
        harness.state_mut().run("track.new", json!({"name":"Editable while incompatible","format":"mono"})).unwrap();

        harness.state_mut().run("setup.session", json!({"frame_rate":"29.97 Drop"})).unwrap();
        harness.run_steps(2);
        assert!(harness.query_by_label("Renderer does not support the session timecode rate of 29.97 fps").is_none());
        harness.get_by_label("Renderer does not support the session sample rate of 96000 Hz");
        harness.state_mut().engine.execute("session.new", &json!({"name":"Renderer session","sample_rate":48000})).unwrap();
        harness.state_mut().run("setup.session", json!({"frame_rate":"29.97 Drop"})).unwrap();
        wait_for(&mut harness, "Renderer accepts the session rates");
        harness.get_by_label("Disconnect Renderer").click();
        wait_for(&mut harness, "Renderer Offline");
        server.join().unwrap();
    }
}

#[cfg(test)]
mod input_tests {
    use super::tests::{read_request, send_reply, wait_for};
    use super::*;
    use crate::{Services, SoundApp};
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::Engine;
    use soundcraft_model::ChannelFormat;
    use std::net::TcpListener;

    #[test]
    fn renderer_window_imports_remote_bed_and_objects_and_shows_the_unrelated_name_conflict() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut stream = BufReader::new(stream);
            assert_eq!(read_request(&mut stream), json!({"type":"hello","version":1}));
            send_reply(
                &mut stream,
                json!({"type":"renderer","version":1,"inputs":[
                    {"address":0,"name":"Remote Bed","format":"7.1.2"},
                    {"address":17,"name":"Remote Mono","format":"Mono"},
                    {"address":18,"name":"Remote Stereo","format":"Stereo"},
                    {"address":19,"name":"Local Dialogue","format":"Mono"},
                ]}),
            );
            while read_request(&mut stream)["type"] == "ping" {
                send_reply(&mut stream, json!({"type":"pong"}));
            }
        });
        let mut engine = Engine::default();
        let local = engine.session_mut().add_bus("Local Dialogue", ChannelFormat::Stereo);
        let mut app = SoundApp::new(engine, None, Services::default());
        app.renderer_link.endpoint = endpoint.to_string();
        app.run("window.renderer", json!({"value":true})).unwrap();
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
                |ui, app| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(3);
        harness.get_by_label("Connect Renderer").click();
        wait_for(&mut harness, "Renderer Connected");
        harness.get_by_label("Import Renderer Inputs").click();
        wait_for(&mut harness, "Imported 3 renderer inputs");
        harness.get_by_label("Skipped renderer input Local Dialogue because its name or address is already used");
        let session = harness.state().engine.session();
        let mut result: Vec<_> =
            soundcraft_model::renderer_inputs::inputs(session).map(|(address, bus)| (address, bus.name.as_str(), bus.format.channels())).collect();
        result.sort_by_key(|item| item.0);
        assert_eq!(result, [(0, "Remote Bed", 10), (17, "Remote Mono", 1), (18, "Remote Stereo", 2)]);
        assert_eq!(session.bus(local).unwrap().format, ChannelFormat::Stereo);
        // Import adds rows and resizes the floating window. Let its hit regions settle.
        harness.run_steps(2);
        harness.get_by_label("Disconnect Renderer").click();
        wait_for(&mut harness, "Renderer Offline");
        server.join().unwrap();
    }
}

#[cfg(test)]
mod motion_tests {
    use super::tests::{read_request, send_reply, wait_for};
    use super::*;
    use crate::{Services, SoundApp};
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use soundcraft_engine::Engine;
    use soundcraft_model::{AutoParam, Clip, FileFormat, surround_automation::SurroundLane};
    use std::net::TcpListener;

    #[test]
    fn recording_enabled_in_the_renderer_captures_timed_poses_from_the_tcp_peer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut stream = BufReader::new(stream);
            assert_eq!(read_request(&mut stream), json!({"type":"hello","version":1}));
            send_reply(&mut stream, json!({"type":"renderer","version":1}));
            while read_request(&mut stream)["type"] == "ping" {
                send_reply(
                    &mut stream,
                    json!({"type":"pong","positions":[
                        {"address":1,"sample":256,"position":[-0.5,0.75,0.25]},
                        {"address":1,"sample":768,"position":[0.75,-0.5,1.0]}
                    ]}),
                );
            }
        });
        let mut engine = Engine::default();
        engine.execute("setup.create_renderer_inputs", &json!({})).unwrap();
        engine.execute("track.new", &json!({"name":"Captured object","format":"mono"})).unwrap();
        let track = engine.session().track_by_name("Captured object").unwrap().id;
        engine.execute("mix.assign_renderer_object", &json!({"track":track,"address":1})).unwrap();
        let session = engine.session_mut();
        let data = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 96_000]] };
        let source = soundcraft_engine::io::add_source(session, "Captured object", data, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Captured object", source, 0, 0, 96_000);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        let mut app = SoundApp::new(engine, None, Services::default());
        app.renderer_link.endpoint = endpoint.to_string();
        app.run("window.renderer", json!({"value":true})).unwrap();
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
                |ui, app| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(3);
        harness.get_by_label("Connect Renderer").click();
        wait_for(&mut harness, "Renderer Connected");
        let motion = harness.get_by_label("Record Renderer Motion");
        assert!(!motion.accesskit_node().is_disabled(), "the motion checkbox is enabled");
        motion.click_accesskit();
        harness.run_steps(3);
        assert!(harness.state().renderer_link.record_motion, "motion recording is armed");
        harness.state_mut().run("transport.play", json!({})).unwrap();
        harness.state_mut().handle_transport(0.0);
        harness.run_steps(1);
        assert!(harness.state().engine.transport.playing, "transport is rolling");
        let param = AutoParam::parse(SurroundLane::LeftRight.id()).unwrap();
        for _ in 0..80 {
            harness.run_steps(1);
            if harness.state().engine.session().track(track).unwrap().lane(&param).is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(6));
        }
        let session = harness.state().engine.session();
        let track = session.track(track).unwrap();
        let lane = track.lane(&param).unwrap();
        assert_eq!(lane.points.iter().map(|point| (point.at, point.value)).collect::<Vec<_>>(), [(256, -0.5), (768, 0.75)]);
        let end = SurroundLane::read_position(track, &session.edit, 768);
        assert_eq!([end.x, end.y, end.z], [0.75, -0.5, 1.0]);
        harness.get_by_label("Disconnect Renderer").click();
        wait_for(&mut harness, "Renderer Offline");
        server.join().unwrap();
    }
}
