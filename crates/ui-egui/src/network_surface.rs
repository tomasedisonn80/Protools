//! Banked mixer faders over an explicit TCP connection to a compatible OSC surface.
//! Network reads and writes happen off the UI thread. The peer is never a command interpreter.
pub(crate) mod wire;

use crate::{SoundApp, localization::text};
use serde_json::{Value, json};
use soundcraft_model::{Session, TrackId, TrackKind};
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use std::time::{Duration, Instant};
use wire::{Arg, Message};

pub(crate) const COMMAND: &str = "setup.network_surface";
const PREFIX_HELLO: &str = "/soundcraft/hello";
const DEVICE: &str = "/soundcraft/device";
const BANK: &str = "/soundcraft/bank";
const STRIP: &str = "/soundcraft/strip";
const FADER: &str = "/soundcraft/fader";
const PAGE: &str = "/soundcraft/page";
const COUNT: usize = 8;

#[derive(Clone, Debug, PartialEq)]
struct Strip {
    index: TrackId,
    name: String,
    db: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    bank: usize,
    generation: i32,
    strips: [Option<Strip>; COUNT],
}

impl Snapshot {
    fn write(&self, stream: &mut TcpStream) -> io::Result<()> {
        wire::send(stream, &Message::new(BANK, vec![Arg::Int(self.generation), Arg::Int(self.bank as i32), Arg::Int(COUNT as i32)]))?;
        for (index, strip) in self.strips.iter().enumerate() {
            let (name, db, present) = strip
                .as_ref()
                .map_or_else(|| (String::new(), -120.0, 0), |s| (s.name.chars().filter(|ch| !ch.is_control()).take(60).collect(), s.db, 1));
            wire::send(
                stream,
                &Message::new(STRIP, vec![Arg::Int(self.generation), Arg::Int(index as i32), Arg::Int(present), Arg::Text(name), Arg::Float(db)]),
            )?;
        }
        Ok(())
    }
}

enum Event {
    Connected(String),
    Fader { generation: i32, strip: usize, db: f32 },
    Page { generation: i32, delta: isize },
    Disconnected(String),
}

struct Link {
    receiver: Receiver<Event>,
    snapshot: Arc<Mutex<Option<Snapshot>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn emit(events: &SyncSender<Event>, ctx: &egui::Context, event: Event) -> io::Result<()> {
    events.try_send(event).map_err(|_| io::Error::other("Network surface event queue closed or full"))?;
    ctx.request_repaint();
    Ok(())
}

impl Link {
    fn open(address: SocketAddr, ctx: egui::Context) -> io::Result<Self> {
        let (events, receiver) = mpsc::sync_channel(64);
        let snapshot = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let sent = snapshot.clone();
        let stopped = stop.clone();
        std::thread::Builder::new().name("network-surface".into()).spawn(move || {
            if let Err(error) = worker(address, &sent, &stopped, &events, &ctx) {
                let _ = emit(&events, &ctx, Event::Disconnected(error.to_string()));
            }
        })?;
        Ok(Self { receiver, snapshot, stop })
    }
}

fn worker(
    address: SocketAddr,
    snapshot: &Mutex<Option<Snapshot>>,
    stop: &AtomicBool,
    events: &SyncSender<Event>,
    ctx: &egui::Context,
) -> io::Result<()> {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_millis(25)))?;
    stream.set_write_timeout(Some(Duration::from_millis(350)))?;
    wire::send(&mut stream, &Message::new(PREFIX_HELLO, vec![Arg::Int(1)]))?;
    let mut packets = wire::Receiver::default();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Network surface did not identify itself"));
        }
        if let Some(message) = packets.next(&mut stream)? {
            if message.address == DEVICE
                && let [Arg::Int(1), Arg::Text(name)] = message.args.as_slice()
                && !name.trim().is_empty()
                && !name.chars().any(char::is_control)
            {
                emit(events, ctx, Event::Connected(name.clone()))?;
                break;
            }
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Network surface identification was invalid"));
        }
    }
    while !stop.load(Ordering::Relaxed) {
        let next = snapshot.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(next) = next {
            next.write(&mut stream)?;
        }
        if let Some(message) = packets.next(&mut stream)? {
            let event = match (message.address.as_str(), message.args.as_slice()) {
                (FADER, [Arg::Int(generation), Arg::Int(strip), Arg::Float(db)])
                    if db.is_finite() && (-120.0..=12.0).contains(db) && (0..COUNT as i32).contains(strip) =>
                {
                    Some(Event::Fader { generation: *generation, strip: *strip as usize, db: *db })
                }
                (PAGE, [Arg::Int(generation), Arg::Int(delta)]) if [-1, 1].contains(delta) => {
                    Some(Event::Page { generation: *generation, delta: *delta as isize })
                }
                _ => None,
            };
            if let Some(event) = event {
                emit(events, ctx, event)?;
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct State {
    address: Option<SocketAddr>,
    draft: String,
    link: Option<Link>,
    name: Option<String>,
    error: Option<String>,
    bank: usize,
    generation: i32,
    last: Option<Snapshot>,
}

impl State {
    pub(crate) fn disconnect(&mut self) {
        self.address = None;
        self.link = None;
        self.name = None;
        self.error = None;
        self.bank = 0;
        self.generation = 0;
        self.last = None;
    }

    fn update(&mut self, session: &Session) {
        let tracks: Vec<_> = session.tracks.iter().filter(|t| !matches!(t.kind, TrackKind::Master | TrackKind::Vca)).collect();
        self.bank = self.bank.min(tracks.len().saturating_sub(1) / COUNT).min(i32::MAX as usize);
        let strips = std::array::from_fn(|index| {
            tracks.get(self.bank * COUNT + index).map(|t| Strip { index: t.id, name: t.name.clone(), db: t.mixer.volume_db })
        });
        let mapping_changed = self.last.as_ref().is_none_or(|last| {
            self.bank != last.bank || !last.strips.iter().zip(&strips).all(|(a, b)| a.as_ref().map(|s| s.index) == b.as_ref().map(|s| s.index))
        });
        if mapping_changed {
            self.generation = self.generation.wrapping_add(1);
        }
        let current = Snapshot { bank: self.bank, generation: self.generation, strips };
        if self.last.as_ref() != Some(&current) {
            if let Some(link) = &self.link {
                *link.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = Some(current.clone());
            }
            self.last = Some(current);
        }
    }

    fn report(&self) -> Value {
        let state = if self.error.is_some() {
            "disconnected"
        } else if self.name.is_some() {
            "connected"
        } else if self.address.is_some() {
            "connecting"
        } else {
            "off"
        };
        json!({"state":state,"device":self.name,"address":self.address.map(|a|a.to_string()),"bank":self.bank,"error":self.error})
    }
}

pub(crate) fn command(app: &mut SoundApp, params: &Value) -> Result<Value, String> {
    let state = &mut app.network_surface;
    if let Some(address) = params.get("address") {
        if address.is_null() {
            state.disconnect();
        } else {
            let address = address
                .as_str()
                .and_then(|a| a.trim().parse::<SocketAddr>().ok())
                .filter(|a| a.port() > 0 && !a.ip().is_unspecified() && !a.ip().is_multicast())
                .ok_or_else(|| text("Enter the surface IP address and TCP port").to_owned())?;
            state.disconnect();
            state.address = Some(address);
            state.draft = address.to_string();
        }
    }
    Ok(state.report())
}

pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    let state = &mut app.network_surface;
    let Some(address) = state.address else { return };
    if state.link.is_none() && state.error.is_none() {
        match Link::open(address, ctx.clone()) {
            Ok(link) => state.link = Some(link),
            Err(error) => state.error = Some(error.to_string()),
        }
    }
    let Some(link) = &state.link else { return };
    let mut events = Vec::with_capacity(16);
    for _ in 0..64 {
        match link.receiver.try_recv() {
            Ok(event) => events.push(event),
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                if !matches!(events.last(), Some(Event::Disconnected(_))) {
                    events.push(Event::Disconnected(text("Network surface connection closed").into()));
                }
                break;
            }
        }
    }
    if state.name.is_some() {
        state.update(app.engine.session());
    }
    for event in events {
        let state = &mut app.network_surface;
        match event {
            Event::Connected(name) => state.name = Some(name),
            Event::Disconnected(reason) => {
                state.name = None;
                state.link = None;
                state.error = Some(reason);
                break;
            }
            Event::Page { generation, delta } if state.name.is_some() && state.generation == generation => {
                state.bank = state.bank.saturating_add_signed(delta);
            }
            Event::Fader { generation, strip, db } if state.name.is_some() && state.generation == generation => {
                let track = state
                    .last
                    .as_ref()
                    .and_then(|s| s.strips.get(strip))
                    .and_then(Option::as_ref)
                    .filter(|mapped| mapped.db.to_bits() != db.to_bits())
                    .map(|mapped| mapped.index);
                if let Some(track) = track {
                    app.move_track_fader(track, db, false);
                }
            }
            _ => {}
        }
        if app.network_surface.name.is_some() {
            app.network_surface.update(app.engine.session());
        }
    }
    if app.network_surface.name.is_some() {
        app.network_surface.update(app.engine.session());
    }
}

pub(crate) fn controls(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.collapsing(text("Network Control Surface"), |ui| {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(text("Surface TCP address"));
            let field = ui.text_edit_singleline(&mut app.network_surface.draft).labelled_by(label.id);
            if ui.button(text("Connect network surface")).clicked() || (field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))) {
                action = Some(json!({"address":app.network_surface.draft}));
            }
            if ui.add_enabled(app.network_surface.address.is_some(), egui::Button::new(text("Disconnect network surface"))).clicked() {
                action = Some(json!({"address":null}));
            }
        });
        if let Some(params) = action
            && let Err(error) = app.run(COMMAND, params)
        {
            app.ui.status = error;
        }
        let state = &app.network_surface;
        let (status, details) = if let Some(name) = &state.name {
            (text("Network surface connected"), Some(format!("{name} · {} {}", text("Bank"), state.bank + 1)))
        } else if let Some(error) = &state.error {
            (text("Network surface disconnected"), Some(error.clone()))
        } else if state.address.is_some() {
            (text("Waiting for network surface"), None)
        } else {
            (text("Network surface is off"), None)
        };
        let response = ui.label(status);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        if let Some(details) = details {
            ui.label(details);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use soundcraft_model::{ChannelFormat, TrackKind};
    use std::net::{Shutdown, TcpListener};

    fn receive(receiver: &mut wire::Receiver, stream: &mut TcpStream) -> Message {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(message) = receiver.next(stream).unwrap() {
                return message;
            }
            assert!(Instant::now() < until, "surface stopped sending feedback");
        }
    }

    fn pump(h: &mut Harness<'_, SoundApp>, mut ready: impl FnMut(&SoundApp) -> bool) {
        let until = Instant::now() + Duration::from_secs(3);
        while !ready(h.state()) {
            assert!(Instant::now() < until, "{}", h.state().network_surface.report());
            h.run_steps(2);
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    fn feedback(reader: &mut wire::Receiver, stream: &mut TcpStream, bank: i32, visible: &[(&str, f32)], expected_count: usize) -> i32 {
        let bank_packet = receive(reader, stream);
        let [Arg::Int(generation), Arg::Int(actual_bank), Arg::Int(count)] = bank_packet.args.as_slice() else { panic!("{bank_packet:?}") };
        assert_eq!(bank_packet.address, BANK);
        assert_eq!((*actual_bank, *count), (bank, 8));
        for index in 0..8 {
            let strip = receive(reader, stream);
            let [Arg::Int(mapped), Arg::Int(which), Arg::Int(present), Arg::Text(name), Arg::Float(db)] = strip.args.as_slice() else {
                panic!("{strip:?}")
            };
            assert_eq!(strip.address, STRIP);
            assert_eq!((*mapped, *which, *present), (*generation, index, i32::from(index < expected_count as i32)));
            if let Some(expected) = visible.get(index as usize) {
                assert_eq!((name.as_str(), *db), *expected);
            } else if *present == 0 {
                assert!(name.is_empty());
            }
        }
        *generation
    }

    #[test]
    fn network_surface_identifies_banks_updates_faders_both_ways_and_reports_disconnect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        let tracks: Vec<_> =
            (0..10).map(|i| engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some(&format!("Channel {}", i + 1)))).collect();
        let mut app = SoundApp::new(engine, None, crate::Services::default());
        app.network_surface.draft = address.to_string();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(
            |ui, app| {
                step(app, ui.ctx());
                controls(app, ui);
            },
            app,
        );
        h.run_steps(2);
        h.get_by_label("Network Control Surface").click();
        h.run_steps(2);
        h.get_by_label("Connect network surface").click();
        h.run_steps(2);

        let until = Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("surface connection did not open: {error}"),
            }
        };
        stream.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let mut reader = wire::Receiver::default();
        assert_eq!(receive(&mut reader, &mut stream), Message::new(PREFIX_HELLO, vec![Arg::Int(1)]));
        wire::send(&mut stream, &Message::new(DEVICE, vec![Arg::Int(1), Arg::Text("Authorized fixture console".into())])).unwrap();
        pump(&mut h, |app| app.network_surface.name.as_deref() == Some("Authorized fixture console"));
        assert!(h.query_by_role_and_label(egui::Role::Status, "Network surface connected").is_some());
        assert!(h.query_by_label("Authorized fixture console · Bank 1").is_some());
        let old_generation = feedback(&mut reader, &mut stream, 0, &[("Channel 1", 0.0)], 8);
        wire::send(&mut stream, &Message::new(PAGE, vec![Arg::Int(old_generation), Arg::Int(1)])).unwrap();
        pump(&mut h, |app| app.network_surface.bank == 1);
        let generation = feedback(&mut reader, &mut stream, 1, &[("Channel 9", 0.0), ("Channel 10", 0.0)], 2);
        assert_ne!(generation, old_generation);

        // A late strip packet from the previous bank must not touch the newly mapped track.
        wire::send(&mut stream, &Message::new(FADER, vec![Arg::Int(old_generation), Arg::Int(0), Arg::Float(-33.0)])).unwrap();
        wire::send(&mut stream, &Message::new(FADER, vec![Arg::Int(generation), Arg::Int(1), Arg::Float(-9.5)])).unwrap();
        let level = |app: &SoundApp, track| app.engine.session().track(track).unwrap().mixer.volume_db;
        pump(&mut h, |app| level(app, tracks[9]) == -9.5);
        assert_eq!(level(h.state(), tracks[0]), 0.0);
        assert_eq!(level(h.state(), tracks[8]), 0.0);
        assert_eq!(feedback(&mut reader, &mut stream, 1, &[("Channel 9", 0.0), ("Channel 10", -9.5)], 2), generation);

        h.state_mut().run("mix.volume", json!({"tracks":[tracks[8]],"db":-13.25})).unwrap();
        h.run_steps(2);
        assert_eq!(feedback(&mut reader, &mut stream, 1, &[("Channel 9", -13.25), ("Channel 10", -9.5)], 2), generation);

        stream.shutdown(Shutdown::Both).unwrap();
        drop(stream);
        pump(&mut h, |app| app.network_surface.error.is_some());
        let status = h.get_by_role_and_label(egui::Role::Status, "Network surface disconnected");
        assert_eq!(status.accesskit_node().live(), egui::accesskit::Live::Polite);
        let report = h.state_mut().run(COMMAND, json!({})).unwrap();
        assert_eq!(report["state"], "disconnected");
        assert!(report["device"].is_null());
        assert_eq!(level(h.state(), tracks[8]), -13.25);
        assert_eq!(level(h.state(), tracks[9]), -9.5);
    }
}
