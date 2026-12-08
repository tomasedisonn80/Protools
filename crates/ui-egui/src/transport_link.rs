//! A single authorized leader/follower connection. All socket IO stays off the audio thread.
use craft_automation::security::{ProofRole, generate_nonce, generate_token, handshake_proof, is_hex256, proof_matches};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{Session, Track, TrackId, TrackKind};
use soundcraft_time::{MAX_POSITION, Range, Samples};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const VERSION: u8 = 1;
const MAX_LINE: usize = 2048;
const MAX_SOLO_TRACKS: usize = 16;
const MAX_SOLO_NAME: usize = 96;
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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TransportState {
    pub(crate) at: Samples,
    pub(crate) playing: bool,
    pub(crate) jump: u64,
    pub(crate) selection: Option<Range>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    solo: Option<SoloSnapshot>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SoloTrack {
    name: String,
    kind: TrackKind,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SoloSnapshot {
    Tracks(Vec<SoloTrack>),
    Unavailable,
}

impl SoloTrack {
    fn matches(&self, track: &Track) -> bool {
        self.kind == track.kind && self.name == track.name
    }

    fn of(track: &Track) -> Self {
        Self { name: track.name.clone(), kind: track.kind }
    }

    fn valid(&self) -> bool {
        !self.name.is_empty() && self.name.len() <= MAX_SOLO_NAME && self.kind != TrackKind::Video
    }
}

fn solo_snapshot(session: &Session) -> SoloSnapshot {
    let mut tracks = Vec::new();
    for track in session.tracks.iter().filter(|t| !t.inactive && t.mixer.solo && t.kind != TrackKind::Video) {
        let key = SoloTrack::of(track);
        if tracks.len() >= MAX_SOLO_TRACKS || !key.valid() || session.tracks.iter().filter(|t| key.matches(t)).count() != 1 {
            return SoloSnapshot::Unavailable;
        }
        tracks.push(key);
    }
    SoloSnapshot::Tracks(tracks)
}

fn map_solo(session: &Session, snapshot: &SoloSnapshot) -> Option<Vec<TrackId>> {
    let SoloSnapshot::Tracks(keys) = snapshot else { return None };
    let mut ids = Vec::with_capacity(keys.len());
    for key in keys {
        let mut matches = session.tracks.iter().filter(|track| key.matches(track));
        let track = matches.next()?;
        if track.inactive || matches.next().is_some() || ids.contains(&track.id) {
            return None;
        }
        ids.push(track.id);
    }
    ids.sort_unstable();
    Some(ids)
}

pub(crate) fn overlay_solo(session: &mut std::sync::Arc<Session>, ids: &[TrackId]) {
    let desired = |track: &Track| track.kind != TrackKind::Video && ids.binary_search(&track.id).is_ok();
    if session.tracks.iter().any(|track| track.mixer.solo != desired(track) && track.kind != TrackKind::Video) {
        for track in &mut std::sync::Arc::make_mut(session).tracks {
            if track.kind != TrackKind::Video {
                track.mixer.solo = desired(track);
            }
        }
    }
}

fn valid_position(at: Samples) -> bool {
    (0..=MAX_POSITION).contains(&at)
}

fn valid_range(range: Range) -> bool {
    valid_position(range.start) && valid_position(range.end) && range.start <= range.end
}

fn valid_state(state: &TransportState) -> bool {
    valid_position(state.at)
        && state.selection.is_none_or(valid_range)
        && match &state.solo {
            Some(SoloSnapshot::Tracks(tracks)) => tracks.len() <= MAX_SOLO_TRACKS && tracks.iter().all(SoloTrack::valid),
            _ => true,
        }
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
    FollowingPicture,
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
            Self::FollowingPicture => "Following linked picture",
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
    share_solo: bool,
    picture_only: bool,
    pub(crate) linked_solo: Option<Vec<TrackId>>,
    pub(crate) solo_display: Option<(u64, std::sync::Arc<Session>)>,
    picture_anchor: Option<Instant>,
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
            share_solo: false,
            picture_only: false,
            linked_solo: None,
            solo_display: None,
            picture_anchor: None,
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
        self.picture_anchor = None;
        self.picture_only = false;
        self.jump = 0;
        self.published = None;
        self.status = status;
    }

    fn active(&self) -> bool {
        !matches!(self.mode, Mode::Idle)
    }

    pub(crate) fn has_remote_position(&self) -> bool {
        (self.remote.is_some() && !self.picture_only) || (matches!(self.mode, Mode::Lead { .. }) && self.jump != 0)
    }

    pub(crate) fn picture_link_active(&self) -> bool {
        self.picture_only && self.picture_anchor.is_some()
    }

    pub(crate) fn picture_playing(&self) -> Option<bool> {
        self.picture_anchor.and(self.remote.as_ref()).map(|remote| remote.playing)
    }

    pub(crate) fn picture_position(&self, samples_per_second: f64) -> Option<Samples> {
        let anchor = self.picture_anchor?;
        let remote = self.remote.as_ref()?;
        let advance = if remote.playing { (anchor.elapsed().as_secs_f64() * samples_per_second) as Samples } else { 0 };
        Some(remote.at.saturating_add(advance).min(MAX_POSITION))
    }

    pub(crate) fn following(&self) -> bool {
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
                (Step::Streaming, Message::State { transport }) if follower && valid_state(&transport) => {
                    received = Some(transport);
                    self.status = if self.picture_only { Status::FollowingPicture } else { Status::Following };
                    self.key.clear();
                }
                (Step::Streaming, Message::ClockMismatch) if follower && self.status == Status::Connecting => return Err(Status::ClockMismatch),
                _ => return Err(Status::Rejected),
            }
        }
        if self.status == Status::Leading && peer.wire.ready() {
            let due = self.published.as_ref().is_none_or(|(last, prior)| {
                now.duration_since(*last) >= PUBLISH
                    || prior.playing != local.playing
                    || prior.jump != local.jump
                    || prior.selection != local.selection
                    || prior.solo != local.solo
            });
            if due {
                peer.wire.send(Message::State { transport: local.clone() }).map_err(|_| Status::Disconnected)?;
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
        if self.transport_link.picture_link_active() {
            self.video.break_presentation_span();
        }
        self.transport_link.reset(status);
        self.update_linked_solo();
    }

    fn update_linked_solo(&mut self) {
        let link = &self.transport_link;
        let solo = if link.share_solo && !link.picture_only {
            link.remote.as_ref().and_then(|remote| remote.solo.as_ref()).and_then(|snapshot| map_solo(self.engine.session(), snapshot))
        } else {
            None
        };
        let changed = self.transport_link.linked_solo != solo;
        if changed {
            self.transport_link.linked_solo = solo;
            self.refresh_playback_monitor();
        }
        if let Some(ids) = &self.transport_link.linked_solo {
            if changed || self.transport_link.solo_display.as_ref().is_none_or(|(revision, _)| *revision != self.engine.revision) {
                let mut display = self.engine.session_arc();
                overlay_solo(&mut display, ids);
                self.transport_link.solo_display = Some((self.engine.revision, display));
            }
        } else {
            self.transport_link.solo_display = None;
        }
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
        let mut local = TransportState {
            at: position,
            playing: self.is_playing(),
            jump: self.transport_link.jump,
            selection: self
                .transport_link
                .share_selection
                .then(|| soundcraft_engine::cmd::dynamic_playback_range(session))
                .filter(|range| valid_range(*range)),
            solo: (self.transport_link.share_solo && matches!(self.transport_link.mode, Mode::Lead { .. })).then(|| solo_snapshot(session)),
        };
        // JSON escaping can make individually valid names exceed a frame's byte budget.
        if local.solo.is_some() && serde_json::to_vec(&Message::State { transport: local.clone() }).is_ok_and(|bytes| bytes.len() >= MAX_LINE) {
            local.solo = Some(SoloSnapshot::Unavailable);
        }
        let now = Instant::now();
        match self.transport_link.poll(clock, local, now) {
            Ok(Some(remote)) => {
                if self.transport_link.picture_only {
                    if self.transport_link.remote.as_ref().is_none_or(|prior| prior.jump != remote.jump || prior.playing != remote.playing) {
                        self.video.break_presentation_span();
                    }
                    if self.transport_link.picture_anchor.is_none() {
                        self.ui.show_video = true;
                    }
                    self.transport_link.picture_anchor = Some(now);
                    self.transport_link.remote = Some(remote);
                } else {
                    self.apply_linked_transport(remote);
                }
            }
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
        self.update_linked_solo();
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
        return Some(Ok(
            json!({"state":status_label(link.status), "selection":link.share_selection, "solo":link.share_solo, "solo_active":link.linked_solo.is_some(), "picture":link.picture_only}),
        ));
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
            .inspect(|_| {
                link.share_selection = params["selection"].as_bool().unwrap_or(link.share_selection);
                link.share_solo = params["solo"].as_bool().unwrap_or(link.share_solo);
                link.picture_only = id == "ui.transport_follow" && params["picture"].as_bool().unwrap_or_default();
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
        ui.add_enabled(!link.picture_only, egui::Checkbox::new(&mut link.share_selection, text("Share Playback Selection")));
        ui.add_enabled(!link.picture_only, egui::Checkbox::new(&mut link.share_solo, text("Share Solo States")));
        if link.linked_solo.is_some() {
            ui.label(text("Solo follows the transport leader"));
        } else if link.share_solo && link.remote.as_ref().and_then(|remote| remote.solo.as_ref()).is_some() && !link.picture_only {
            ui.label(text("Linked solo could not match the tracks. Local solo stays active."));
        }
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
                } else if ui
                    .add_enabled(port.is_some_and(|p| p != 0) && is_hex256(&link.draft), egui::Button::new(text("Follow Picture Only")))
                    .clicked()
                {
                    Some(("ui.transport_follow", json!({"port":port, "code":link.draft, "picture":true})))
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
    fn linked_transport_solo_matches_names_without_overwriting_the_follower_mix() {
        use soundcraft_model::{ChannelFormat, Clip, FileFormat};

        let mut leader = fixture();
        let mut follower = fixture();
        let lead_voice = leader.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Voice"));
        leader.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Backing"));
        // Reverse order so the peer cannot accidentally match the leader's TrackId.
        let backing = follower.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Backing"));
        let voice = follower.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Voice"));
        assert_ne!(lead_voice, voice);
        let session = follower.engine.session_mut();
        for (id, sample) in [(voice, 0.25), (backing, 0.125)] {
            let source = soundcraft_engine::io::add_source(
                session,
                "Generated linked-solo signal",
                craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![sample; 8192]; 2] },
                None,
                FileFormat::Wav,
            );
            let clip = Clip::audio(session.new_clip_id(), "Local signal", source, 0, 0, 8192);
            soundcraft_engine::edit::place_clip(session, id, clip);
        }
        follower.run("mix.solo", json!({"track":backing,"value":true})).unwrap();
        let (player, mut callback) = crate::Player::callback_fixture(follower.engine.session_arc());
        follower.player = Some(player);
        leader.transport_link.share_solo = true;
        follower.transport_link.share_solo = true;
        pair(&mut leader, &mut follower, false);
        assert_eq!(follower.transport_link.linked_solo.as_deref(), Some([].as_slice()));

        leader.run("mix.solo", json!({"track":lead_voice,"value":true})).unwrap();
        leader.run("transport.play", json!({"from":0})).unwrap();
        leader.handle_transport(0.0);
        pump(&mut leader, &mut follower, |_, f| f.is_playing() && f.transport_link.linked_solo.as_deref() == Some([voice].as_slice()));
        let authored = follower.engine.session();
        assert!(!authored.track(voice).unwrap().mixer.solo);
        assert!(authored.track(backing).unwrap().mixer.solo);
        assert!(follower.solo_button_value(authored.track(voice).unwrap()));
        assert!(follower.solo_mutes_display(authored.track(backing).unwrap()));
        let mut audio = [0.0; 512];
        callback(&mut audio);
        assert_eq!(&audio[128..130], &[0.25, 0.25]);

        let duplicate = follower.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Guide"));
        // Ordinary creation uniquifies names; a foreign or manually renamed session can collide.
        follower.engine.session_mut().track_mut(duplicate).unwrap().name = "Voice".into();
        pump(&mut leader, &mut follower, |_, f| !f.follows_linked_solo());
        assert!(follower.solo_button_value(follower.engine.session().track(backing).unwrap()));
        assert!(!follower.solo_button_value(follower.engine.session().track(duplicate).unwrap()));
        follower.engine.session_mut().track_mut(duplicate).unwrap().name = "Guide".into();
        pump(&mut leader, &mut follower, |_, f| f.follows_linked_solo());

        follower.run("ui.transport_unlink", json!({})).unwrap();
        leader.run("mix.solo", json!({"track":lead_voice,"value":false})).unwrap();
        pump(&mut leader, &mut follower, |l, _| l.transport_link.status == Status::Disconnected);
        assert!(!follower.is_playing());
        follower.run("transport.play", json!({"from":0})).unwrap();
        follower.handle_transport(0.0);
        callback(&mut audio);
        assert_eq!(&audio[128..130], &[0.125, 0.125]);
    }

    #[test]
    fn linked_transport_picture_only_decodes_remote_frames_without_rolling_audio() {
        let _palette = crate::theme::lock_test_palette();
        use egui_kittest::Harness;
        use soundcraft_model::{ChannelFormat, Clip, FileFormat};

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-linked-picture").unwrap());
        let path = dir.0.join("Original linked picture.mp4");
        let movie = soundcraft_video::synth::h264_mp4(60, 1).unwrap();
        std::fs::write(&path, &movie).unwrap();

        let mut leader = fixture();
        let mut follower = fixture();
        follower.run("file.import_video", json!({"path":path,"import_audio":false})).unwrap();
        let session = follower.engine.session_mut();
        let tone = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Must remain stopped"));
        let source = soundcraft_engine::io::add_source(
            session,
            "Generated picture sentinel",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.4; 120_000]; 2] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Sentinel", source, 0, 0, 120_000);
        soundcraft_engine::edit::place_clip(session, tone, clip);
        let (player, mut callback) = crate::Player::callback_fixture(follower.engine.session_arc());
        follower.player = Some(player);

        let port = leader.run("ui.transport_lead", json!({"port":0})).unwrap()["port"].as_u64().unwrap();
        let code = leader.transport_link.key.clone();
        follower.run("ui.transport_follow", json!({"port":port,"code":code,"picture":true})).unwrap();
        pump(&mut leader, &mut follower, |_, f| f.transport_link.status == Status::FollowingPicture);
        assert!(follower.ui.show_video);
        let mut h = Harness::builder()
            .with_size(egui::vec2(1000.0, 760.0))
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .build_ui_state(|ui, app: &mut SoundApp| crate::video_window::show(app, ui.ctx()), follower);
        let ctx = egui::Context::default();
        for (command, args, at, index) in
            [("transport.play", json!({"from":24_500}), 24_500, 12), ("transport.locate", json!({"at":78_500}), 78_500, 39)]
        {
            leader.run(command, args).unwrap();
            leader.handle_transport(0.0);
            pump(&mut leader, h.state_mut(), |_, f| f.transport_link.remote.as_ref().is_some_and(|r| r.at == at));
            let movie_key = crate::video_track::picture_at(h.state().engine.session(), at).unwrap().key;
            let deadline = Instant::now() + TIMEOUT;
            loop {
                leader.tick_transport_link(&ctx);
                h.state_mut().tick_transport_link(&ctx);
                h.run_steps(1);
                if h.state().video.current_frame(movie_key) == Some(index) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "missing picture frame {index}, current {:?}, timeline {}",
                    h.state().video.current_frame(movie_key),
                    h.state().picture_position()
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(h.state().picture_link_playing(), Some(true));
            assert!(!h.state().is_playing());
            let mut audio = [1.0; 512];
            callback(&mut audio);
            assert_eq!(audio, [0.0; 512]);
        }
        leader.run("transport.stop", json!({})).unwrap();
        leader.handle_transport(0.0);
        pump(&mut leader, h.state_mut(), |_, f| f.picture_link_playing() == Some(false));
        assert_eq!(h.state().picture_position(), 78_500);
        h.state_mut().run("ui.transport_unlink", json!({})).unwrap();
        assert_eq!(h.state().picture_link_playing(), None);
        assert_eq!(std::fs::read(path).unwrap(), movie);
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
