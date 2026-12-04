//! A native client for the SoundCraft renderer status protocol.
use egui::Ui;
use serde_json::{Value, json};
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
    Connected,
    Lost(String),
}

pub(crate) struct Client {
    endpoint: String,
    state: State,
    events: Option<Receiver<State>>,
    stop: Option<Sender<()>>,
}

impl Default for Client {
    fn default() -> Self {
        Self { endpoint: "127.0.0.1:9952".into(), state: State::Idle, events: None, stop: None }
    }
}

impl Client {
    fn disconnect(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        self.events = None;
        self.state = State::Idle;
    }

    fn connect(&mut self, ctx: &egui::Context) {
        self.disconnect();
        let (events, incoming) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let endpoint = self.endpoint.trim().to_owned();
        let ctx = ctx.clone();
        self.events = Some(incoming);
        self.stop = Some(stop);
        self.state = State::Connecting;
        let worker = std::thread::Builder::new().name("renderer-link".into()).spawn(move || {
            let send = |state| {
                let _ = events.send(state);
                ctx.request_repaint();
            };
            if let Err(error) = serve(&endpoint, &stopped, &send) {
                send(State::Lost(error.to_string()));
            }
        });
        if let Err(error) = worker {
            self.events = None;
            self.stop = None;
            self.state = State::Lost(error.to_string());
        }
    }

    pub(crate) fn show(&mut self, ui: &mut Ui) {
        let text = crate::localization::text;
        if let Some(events) = &self.events {
            for state in events.try_iter() {
                self.state = state;
            }
        }
        let active = matches!(self.state, State::Connecting | State::Connected);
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
            State::Idle => ui.label(text("Renderer Offline")),
            State::Connecting => ui.label(text("Connecting to Renderer")),
            State::Connected => ui.label(text("Renderer Connected")),
            State::Lost(reason) => ui.label(text("Renderer Connection Lost")).on_hover_text(reason.as_str()),
        };
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn serve(endpoint: &str, stop: &Receiver<()>, send: &impl Fn(State)) -> io::Result<()> {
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
    send(State::Connected);
    while matches!(stop.recv_timeout(PING_INTERVAL), Err(RecvTimeoutError::Timeout)) {
        let reply = exchange(&mut stream, &json!({"type":"ping"}))?;
        if reply["type"] != "pong" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "The renderer did not acknowledge a status ping"));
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

    fn read_request(stream: &mut BufReader<TcpStream>) -> Value {
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        if line.is_empty() { Value::Null } else { serde_json::from_str(&line).unwrap() }
    }

    fn send_reply(stream: &mut BufReader<TcpStream>, value: Value) {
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

    fn wait_for(harness: &mut Harness<'_, SoundApp>, label: &str) {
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
