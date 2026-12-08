//! A single authorized leader/follower connection. All socket IO stays off the audio thread.
use craft_automation::security::{ProofRole, generate_nonce, generate_token, handshake_proof, is_hex256, proof_matches};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::Session;
use soundcraft_time::{MAX_POSITION, Range, Samples};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const VERSION: u8 = 1;
const MAX_LINE: usize = 2048;
const TIMEOUT: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(10);
const PUBLISH: Duration = Duration::from_millis(40);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Clock {
    hz: u32,
    numerator: i64,
    denominator: i64,
    drop_frame: bool,
    origin: Samples,
}

impl From<&Session> for Clock {
    fn from(s: &Session) -> Self {
        let (numerator, denominator) = s.frame_rate.rational();
        Self { hz: s.sample_rate.hz(), numerator, denominator, drop_frame: s.frame_rate.is_drop(), origin: s.timecode_start }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TransportState {
    pub(crate) at: Samples,
    pub(crate) playing: bool,
    pub(crate) jump: u64,
    pub(crate) selection: Option<Range>,
}

fn valid_state(state: TransportState) -> bool {
    let position = |at| (0..=MAX_POSITION).contains(&at);
    position(state.at) && state.selection.is_none_or(|range| position(range.start) && position(range.end) && range.start <= range.end)
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Message {
    Hello { version: u8, nonce: String },
    Challenge { nonce: String, proof: String },
    Authenticate { proof: String, clock: Clock },
    ClockMismatch,
    State { transport: TransportState },
}

struct Wire {
    stream: TcpStream,
    incoming: Vec<u8>,
    pending: Vec<u8>,
    written: usize,
}

impl Wire {
    fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        Ok(Self { stream, incoming: Vec::new(), pending: Vec::new(), written: 0 })
    }

    fn send(&mut self, msg: Message) -> io::Result<()> {
        debug_assert!(self.ready());
        self.pending = serde_json::to_vec(&msg)?;
        self.pending.push(b'\n');
        self.written = 0;
        self.flush()
    }

    fn ready(&self) -> bool {
        self.written == self.pending.len()
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.ready() {
            match self.stream.write(&self.pending[self.written..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => self.written += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn receive(&mut self) -> io::Result<Option<Message>> {
        if !self.incoming.contains(&b'\n') {
            let mut buf = [0; MAX_LINE];
            match self.stream.read(&mut buf) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => self.incoming.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        match self.incoming.iter().position(|&byte| byte == b'\n') {
            Some(end) if end < MAX_LINE => {
                let frame = serde_json::from_slice(&self.incoming[..end])?;
                self.incoming.drain(..=end);
                Ok(Some(frame))
            }
            Some(_) => Err(invalid()),
            None if self.incoming.len() >= MAX_LINE => Err(invalid()),
            None => Ok(None),
        }
    }
}

enum Step {
    AwaitHello,
    AwaitChallenge(String),
    AwaitProof { client: String, server: String },
    Streaming,
}

struct Peer {
    wire: Wire,
    step: Step,
    seen: Instant,
}

impl Peer {
    fn new(stream: TcpStream, follower: bool, now: Instant) -> io::Result<Self> {
        let mut wire = Wire::new(stream)?;
        let step = if follower {
            let nonce = generate_nonce().map_err(io::Error::other)?;
            wire.send(Message::Hello { version: VERSION, nonce: nonce.clone() })?;
            Step::AwaitChallenge(nonce)
        } else {
            Step::AwaitHello
        };
        Ok(Self { wire, step, seen: now })
    }
}

enum Mode {
    Idle,
    Lead { listener: TcpListener, clock: Clock },
    Follow { connecting: Option<Receiver<io::Result<TcpStream>>>, clock: Clock },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Status {
    #[default]
    Offline,
    Listening,
    Connecting,
    Leading,
    Following,
    Rejected,
    ClockMismatch,
    Disconnected,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Offline => "Transport link offline",
            Self::Listening => "Waiting for an authorized transport peer",
            Self::Connecting => "Connecting transport peer",
            Self::Leading => "Leading linked transport",
            Self::Following => "Following linked transport",
            Self::Rejected => "Transport pairing failed",
            Self::ClockMismatch => "Transport link timebases do not match",
            Self::Disconnected => "Transport peer disconnected",
        }
    }
}

pub(crate) struct Link {
    mode: Mode,
    peer: Option<Peer>,
    status: Status,
    port: String,
    draft: String,
    key: String,
    pub(crate) share_selection: bool,
    published: Option<(Instant, TransportState)>,
    pub(crate) jump: u64,
    pub(crate) remote: Option<TransportState>,
    pub(crate) drives_playback: bool,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            mode: Mode::Idle,
            peer: None,
            status: Status::Offline,
            port: "9954".into(),
            draft: String::new(),
            key: String::new(),
            share_selection: false,
            published: None,
            jump: 0,
            remote: None,
            drives_playback: false,
        }
    }
}

impl Link {
    fn lead(&mut self, port: u16, clock: Clock) -> io::Result<u16> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        self.key = generate_token().map_err(io::Error::other)?;
        self.port = port.to_string();
        self.mode = Mode::Lead { listener, clock };
        self.status = Status::Listening;
        Ok(port)
    }

    fn follow(&mut self, port: u16, key: &str, clock: Clock) -> io::Result<()> {
        if port == 0 || !is_hex256(key) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new().name("transport-link".into()).spawn(move || {
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            let _ = tx.send(TcpStream::connect_timeout(&address, TIMEOUT));
        })?;
        self.key = key.to_owned();
        self.draft.clear();
        self.mode = Mode::Follow { connecting: Some(rx), clock };
        self.status = Status::Connecting;
        Ok(())
    }

    fn reset(&mut self, status: Status) {
        self.mode = Mode::Idle;
        self.peer = None;
        self.key.clear();
        self.draft.clear();
        self.remote = None;
        self.jump = 0;
        self.published = None;
        self.status = status;
    }

    fn active(&self) -> bool {
        !matches!(self.mode, Mode::Idle)
    }

    pub(crate) fn has_remote_position(&self) -> bool {
        self.remote.is_some() || (matches!(self.mode, Mode::Lead { .. }) && self.jump != 0)
    }

    fn following(&self) -> bool {
        matches!(self.mode, Mode::Follow { .. })
    }

    fn open_peer(&mut self, now: Instant) -> Result<(), Status> {
        if self.peer.is_some() {
            return Ok(());
        }
        match &mut self.mode {
            Mode::Idle | Mode::Follow { connecting: None, .. } => {}
            Mode::Lead { listener, .. } => match listener.accept() {
                Ok((stream, _)) => self.peer = Some(Peer::new(stream, false, now).map_err(|_| Status::Disconnected)?),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => return Err(Status::Disconnected),
            },
            Mode::Follow { connecting, .. } => {
                let Some(rx) = connecting else { return Ok(()) };
                match rx.try_recv() {
                    Ok(Ok(stream)) => {
                        *connecting = None;
                        self.peer = Some(Peer::new(stream, true, now).map_err(|_| Status::Disconnected)?);
                    }
                    Err(TryRecvError::Empty) => {}
                    Ok(Err(_)) | Err(TryRecvError::Disconnected) => return Err(Status::Disconnected),
                }
            }
        }
        Ok(())
    }

    fn poll(&mut self, clock: Clock, local: TransportState, now: Instant) -> Result<Option<TransportState>, Status> {
        if match self.mode {
            Mode::Idle => return Ok(None),
            Mode::Lead { clock: c, .. } | Mode::Follow { clock: c, .. } => c != clock,
        } {
            return Err(Status::ClockMismatch);
        }
        self.open_peer(now)?;
        let follower = self.following();
        let Some(peer) = &mut self.peer else { return Ok(None) };
        peer.wire.flush().map_err(|_| Status::Disconnected)?;
        let authenticating = !matches!(peer.step, Step::Streaming);
        let disconnected = if authenticating || (follower && self.status == Status::Connecting) { Status::Rejected } else { Status::Disconnected };
        if now.duration_since(peer.seen) >= TIMEOUT && (authenticating || follower) {
            return Err(disconnected);
        }
        let mut received = None;
        // Limit work on the UI thread, even if a peer ignores the protocol.
        for _ in 0..8 {
            if !peer.wire.ready() {
                break;
            }
            let Some(msg) = peer.wire.receive().map_err(|_| disconnected)? else { break };
            peer.seen = now;
            match (&peer.step, msg) {
                (Step::AwaitHello, Message::Hello { version: VERSION, nonce }) if is_hex256(&nonce) => {
                    let server = generate_nonce().map_err(|_| Status::Rejected)?;
                    let proof = handshake_proof(&self.key, ProofRole::Server, &nonce, &server).map_err(|_| Status::Rejected)?;
                    peer.wire.send(Message::Challenge { nonce: server.clone(), proof }).map_err(|_| Status::Rejected)?;
                    peer.step = Step::AwaitProof { client: nonce, server };
                }
                (Step::AwaitChallenge(client), Message::Challenge { nonce, proof })
                    if is_hex256(&nonce) && proof_matches(&self.key, ProofRole::Server, client, &nonce, &proof) =>
                {
                    let proof = handshake_proof(&self.key, ProofRole::Client, client, &nonce).map_err(|_| Status::Rejected)?;
                    peer.wire.send(Message::Authenticate { proof, clock }).map_err(|_| Status::Rejected)?;
                    peer.step = Step::Streaming;
                }
                (Step::AwaitProof { client, server }, Message::Authenticate { proof, clock: remote })
                    if proof_matches(&self.key, ProofRole::Client, client, server, &proof) =>
                {
                    if clock != remote {
                        peer.wire.send(Message::ClockMismatch).map_err(|_| Status::Disconnected)?;
                        return Err(Status::ClockMismatch);
                    }
                    peer.step = Step::Streaming;
                    self.status = Status::Leading;
                    // No further connection is accepted with this pairing code.
                    self.key.clear();
                }
                (Step::Streaming, Message::State { transport }) if follower && valid_state(transport) => {
                    received = Some(transport);
                    self.status = Status::Following;
                    self.key.clear();
                }
                (Step::Streaming, Message::ClockMismatch) if follower && self.status == Status::Connecting => return Err(Status::ClockMismatch),
                _ => return Err(Status::Rejected),
            }
        }
        if self.status == Status::Leading && peer.wire.ready() {
            let due = self.published.is_none_or(|(last, prior)| {
                now.duration_since(last) >= PUBLISH
                    || prior.playing != local.playing
                    || prior.jump != local.jump
                    || prior.selection != local.selection
            });
            if due {
                peer.wire.send(Message::State { transport: local }).map_err(|_| Status::Disconnected)?;
                self.published = Some((now, local));
            }
        }
        Ok(received)
    }
}

impl crate::SoundApp {
    pub(crate) fn unlink_transport(&mut self) {
        self.finish_transport_link(Status::Offline);
    }

    fn finish_transport_link(&mut self, status: Status) {
        if std::mem::take(&mut self.transport_link.drives_playback) && !self.engine.transport.recording && self.is_playing() {
            self.stop_play();
        }
        self.transport_link.reset(status);
    }

    pub(crate) fn tick_transport_link(&mut self, ctx: &egui::Context) {
        if !self.transport_link.active() {
            return;
        }
        if self.transport_link.following() && (self.engine.transport.recording || self.waiting_for_midi_note || self.pending_online_record.is_some())
        {
            self.unlink_transport();
            return;
        }
        ctx.request_repaint_after(POLL);
        let session = self.engine.session();
        let clock = Clock::from(session);
        let position = self.position().clamp(0, MAX_POSITION);
        let local = TransportState {
            at: position,
            playing: self.is_playing(),
            jump: self.transport_link.jump,
            selection: self
                .transport_link
                .share_selection
                .then(|| soundcraft_engine::cmd::dynamic_playback_range(session))
                .filter(|range| valid_state(TransportState { at: position, playing: false, jump: 0, selection: Some(*range) })),
        };
        match self.transport_link.poll(clock, local, Instant::now()) {
            Ok(Some(remote)) => self.apply_linked_transport(remote),
            Ok(None) => {}
            Err(status) => {
                // A stranger cannot tear down a listening leader before pairing.
                if self.transport_link.status == Status::Listening && status == Status::Rejected {
                    self.transport_link.peer = None;
                } else {
                    self.finish_transport_link(status);
                }
            }
        }
    }
}

pub(crate) fn command(app: &mut crate::SoundApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if !matches!(id, "ui.transport_unlink" | "ui.transport_link_status" | "ui.transport_lead" | "ui.transport_follow") {
        return None;
    }
    let status_label = |status: Status| crate::localization::text(status.label()).to_owned();
    let clock = Clock::from(app.engine.session());
    let link = &mut app.transport_link;
    if id == "ui.transport_unlink" {
        app.unlink_transport();
        return Some(Ok(json!({"state":"offline"})));
    }
    if id == "ui.transport_link_status" {
        return Some(Ok(json!({"state":status_label(link.status), "selection":link.share_selection})));
    }
    if link.active() {
        return Some(Err(crate::localization::text("Unlink transport before starting a new link").into()));
    }
    let port = params.get("port").and_then(Value::as_u64).and_then(|port| u16::try_from(port).ok());
    let Some(port) = port else {
        return Some(Err(crate::localization::text("Enter a valid transport port").into()));
    };
    let result = if id == "ui.transport_lead" {
        link.lead(port, clock).map(|port| json!({"port":port}))
    } else {
        let key = params.get("code").and_then(Value::as_str).unwrap_or_default();
        link.follow(port, key, clock).map(|()| json!({"state":"connecting"}))
    };
    Some(
        result
            .map(|value| {
                link.share_selection = params["selection"].as_bool().unwrap_or(link.share_selection);
                value
            })
            .map_err(|_| status_label(if id == "ui.transport_lead" { Status::Disconnected } else { Status::Rejected })),
    )
}

pub(crate) fn controls(app: &mut crate::SoundApp, ui: &mut egui::Ui) {
    let text = crate::localization::text;
    ui.collapsing(text("Linked Transport"), |ui| {
        let link = &mut app.transport_link;
        let status = text(link.status.label());
        let response = ui.label(status);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        ui.checkbox(&mut link.share_selection, text("Share Playback Selection"));
        let action = if link.active() {
            if link.status == Status::Listening {
                ui.label(crate::localized_format!("Listening on port {}", link.port));
                if ui.button(text("Copy Transport Pairing Code")).clicked() {
                    ui.ctx().copy_text(link.key.clone());
                }
            }
            ui.button(text("Unlink Transport")).clicked().then(|| ("ui.transport_unlink", json!({})))
        } else {
            let port = ui.label(text("Transport Port"));
            ui.add(egui::TextEdit::singleline(&mut link.port).desired_width(80.0).char_limit(5)).labelled_by(port.id);
            let pairing = ui.label(text("Transport Pairing Code"));
            ui.add(egui::TextEdit::singleline(&mut link.draft).desired_width(220.0).char_limit(64).password(true)).labelled_by(pairing.id);
            ui.horizontal_wrapped(|ui| {
                let port = link.port.trim().parse::<u16>().ok();
                if ui.add_enabled(port.is_some(), egui::Button::new(text("Lead Transport"))).clicked() {
                    Some(("ui.transport_lead", json!({"port":port})))
                } else if ui
                    .add_enabled(port.is_some_and(|p| p != 0) && is_hex256(&link.draft), egui::Button::new(text("Follow Transport")))
                    .clicked()
                {
                    Some(("ui.transport_follow", json!({"port":port, "code":link.draft})))
                } else {
                    None
                }
            })
            .inner
        };
        if let Some((id, params)) = action
            && let Err(error) = app.run(id, params)
        {
            app.ui.status = error;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Services, SoundApp};
    use soundcraft_model::SessionPosition;
    use soundcraft_time::{FrameRate, TimeFormat};

    fn fixture() -> SoundApp {
        let mut engine = soundcraft_engine::Engine::default();
        let s = engine.session_mut();
        s.timecode_start = 3_600 * 48_000;
        s.frame_rate = FrameRate::Fps24;
        s.edit.link_timeline_edit = false;
        s.edit.insertion_follows_playback = true;
        SoundApp::new(engine, None, Services::default())
    }

    fn pump(leader: &mut SoundApp, follower: &mut SoundApp, finished: impl Fn(&SoundApp, &SoundApp) -> bool) {
        let ctx = egui::Context::default();
        let until = Instant::now() + TIMEOUT;
        loop {
            leader.tick_transport_link(&ctx);
            follower.tick_transport_link(&ctx);
            if finished(leader, follower) {
                return;
            }
            assert!(Instant::now() < until, "leader {:?}, follower {:?}", leader.transport_link.status, follower.transport_link.status);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn pair(leader: &mut SoundApp, follower: &mut SoundApp, sharing: bool) {
        let port = leader.run("ui.transport_lead", json!({"port":0,"selection":sharing})).unwrap()["port"].as_u64().unwrap();
        let code = leader.transport_link.key.clone();
        follower.run("ui.transport_follow", json!({"port":port,"code":code,"selection":sharing})).unwrap();
        pump(leader, follower, |l, f| l.transport_link.status == Status::Leading && f.transport_link.status == Status::Following);
    }

    fn timecode(app: &SoundApp) -> String {
        app.engine.session().format_timeline_position(app.position(), TimeFormat::Timecode)
    }

    #[test]
    fn linked_transport_tracks_nonzero_timecode_and_locates_then_unlinks() {
        let mut leader = fixture();
        let mut follower = fixture();
        pair(&mut leader, &mut follower, false);
        leader.run("transport.play", json!({"from":120_000})).unwrap();
        leader.handle_transport(0.0);
        pump(&mut leader, &mut follower, |_, f| f.is_playing());
        assert_eq!(follower.position(), 120_000);
        assert_eq!(timecode(&leader), "01:00:02:12");
        assert_eq!(timecode(&follower), timecode(&leader));

        leader.handle_transport(0.125);
        follower.handle_transport(0.125);
        assert_eq!(timecode(&follower), "01:00:02:15");

        leader.run("transport.locate", json!({"at":432_000})).unwrap();
        leader.handle_transport(0.0);
        pump(&mut leader, &mut follower, |_, f| f.position() == 432_000);
        assert_eq!(timecode(&follower), "01:00:09:00");
        leader.run("transport.stop", json!({})).unwrap();
        leader.handle_transport(0.0);
        pump(&mut leader, &mut follower, |_, f| !f.is_playing());

        follower.run("ui.transport_unlink", json!({})).unwrap();
        pump(&mut leader, &mut follower, |l, _| l.transport_link.status == Status::Disconnected);
        leader.run("transport.play", json!({"from":480_000})).unwrap();
        leader.handle_transport(0.0);
        follower.handle_transport(0.125);
        assert!(leader.is_playing());
        assert!(!follower.is_playing());
    }

    #[test]
    fn linked_transport_shares_only_the_playback_bounds_with_both_peers_opted_in() {
        let mut leader = fixture();
        let mut follower = fixture();
        let edit = Range::new(10_000, 12_000);
        let local = Range::new(20_000, 22_000);
        follower.engine.session_mut().edit.selection = edit;
        follower.engine.session_mut().edit.timeline_selection = local;
        pair(&mut leader, &mut follower, true);
        let update = |app: &mut SoundApp, start, end| {
            app.run("edit.select_timeline", json!({"start":start,"end":end})).unwrap();
        };
        update(&mut leader, 120_000, 124_000);
        pump(&mut leader, &mut follower, |_, f| f.engine.session().edit.timeline_selection == Range::new(120_000, 124_000));
        assert_eq!(follower.engine.session().edit.selection, edit);

        follower.transport_link.share_selection = false;
        update(&mut follower, local.start, local.end);
        update(&mut leader, 140_000, 150_000);
        leader.run("transport.play", json!({"from":140_000})).unwrap();
        leader.handle_transport(0.0);
        pump(&mut leader, &mut follower, |_, f| f.is_playing());
        assert_eq!(follower.engine.session().edit.timeline_selection, local);
        leader.run("transport.stop", json!({})).unwrap();
        leader.handle_transport(0.0);
        pump(&mut leader, &mut follower, |_, f| !f.is_playing());
        assert_eq!(follower.engine.session().edit.selection, edit);

        follower.transport_link.share_selection = true;
        leader.transport_link.share_selection = false;
        update(&mut leader, 160_000, 170_000);
        leader.run("transport.play", json!({"from":160_000})).unwrap();
        leader.handle_transport(0.0);
        pump(&mut leader, &mut follower, |_, f| f.position() == 160_000);
        assert_eq!(follower.engine.session().edit.timeline_selection, local);
    }

    #[test]
    fn linked_transport_refuses_the_wrong_pairing_code_and_mismatched_clock() {
        let mut leader = fixture();
        let mut stranger = fixture();
        let port = leader.run("ui.transport_lead", json!({"port":0})).unwrap()["port"].as_u64().unwrap();
        let unrelated_code = generate_token().unwrap();
        stranger.run("ui.transport_follow", json!({"port":port,"code":unrelated_code})).unwrap();
        pump(&mut leader, &mut stranger, |_, f| f.transport_link.status == Status::Rejected);
        assert_eq!(leader.transport_link.status, Status::Listening);
        assert!(!stranger.is_playing());

        let mut mismatched = fixture();
        mismatched.engine.session_mut().frame_rate = FrameRate::Fps25;
        let code = leader.transport_link.key.clone();
        mismatched.run("ui.transport_follow", json!({"port":port,"code":code})).unwrap();
        pump(&mut leader, &mut mismatched, |l, f| {
            l.transport_link.status == Status::ClockMismatch && f.transport_link.status == Status::ClockMismatch
        });
        assert!(!mismatched.is_playing());
    }
}
