//! Native picture output. The monitor owns its connection and decoder; it never stalls UI,
//! audio, or the desktop picture viewer. Slow receivers can only keep one pending picture.
use crate::{
    SoundApp,
    localization::text,
    video_track::{MovieKey, PreviewOptions, online, open_movie, picture_at, present_frame},
};
use serde_json::{Value, json};
use soundcraft_engine::file_access;
use soundcraft_video::{
    Movie,
    convert::ViewingSpace,
    output::{self, Mode},
};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

pub(crate) const COMMAND: &str = "video.external_output";
const IO_TIMEOUT: Duration = Duration::from_millis(450);
const RETRY: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    Off,
    Waiting,
    Connecting,
    Active(Mode),
    Retry(String),
    Unavailable(String),
}

#[derive(Clone)]
struct Request {
    key: MovieKey,
    path: String,
    seconds: f64,
    space: ViewingSpace,
}

impl Request {
    fn same(&self, other: &Self) -> bool {
        self.key == other.key && self.seconds.to_bits() == other.seconds.to_bits() && self.space == other.space
    }
}

struct Mailbox {
    target: Option<Request>,
    generation: u64,
    stop: bool,
    status: Status,
}

struct Worker {
    mailbox: Arc<(Mutex<Mailbox>, Condvar)>,
}

fn lock<T>(state: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Worker {
    fn start(addr: SocketAddr, scope: Option<Arc<file_access::AutomationRoots>>, ctx: egui::Context) -> std::io::Result<Self> {
        let mailbox = Arc::new((Mutex::new(Mailbox { target: None, generation: 0, stop: false, status: Status::Waiting }), Condvar::new()));
        let thread_mailbox = mailbox.clone();
        std::thread::Builder::new().name("external-picture".into()).spawn(move || {
            file_access::confine(scope.as_ref(), || work(addr, &thread_mailbox, &ctx));
        })?;
        Ok(Self { mailbox })
    }

    fn submit(&self, target: Option<Request>) {
        let mut state = lock(&self.mailbox.0);
        if match (&state.target, &target) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        } {
            return;
        }
        state.target = target;
        state.generation = state.generation.wrapping_add(1);
        self.mailbox.1.notify_one();
    }

    fn status(&self) -> Status {
        lock(&self.mailbox.0).status.clone()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        lock(&self.mailbox.0).stop = true;
        self.mailbox.1.notify_one();
    }
}

fn connected(addr: SocketAddr) -> std::io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&addr, IO_TIMEOUT)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

fn set_status(mailbox: &Mutex<Mailbox>, ctx: &egui::Context, status: Status) {
    let mut state = lock(mailbox);
    if state.status != status {
        state.status = status;
        ctx.request_repaint();
    }
}

fn work(addr: SocketAddr, mailbox: &(Mutex<Mailbox>, Condvar), ctx: &egui::Context) {
    let mut handled = 0u64;
    let mut decoded: Option<(MovieKey, Movie)> = None;
    let mut stream: Option<TcpStream> = None;
    let mut accepted = None;
    let mut sent = None;
    loop {
        let mut common = lock(&mailbox.0);
        while !common.stop && handled == common.generation {
            common = mailbox.1.wait(common).unwrap_or_else(PoisonError::into_inner);
        }
        if common.stop {
            return;
        }
        handled = common.generation;
        let target = common.target.clone();
        drop(common);
        let Some(target) = target else {
            stream = None;
            accepted = None;
            sent = None;
            set_status(&mailbox.0, ctx, Status::Waiting);
            continue;
        };
        let picture = (|| -> Result<_, String> {
            if decoded.as_ref().is_none_or(|(key, _)| *key != target.key) {
                decoded = Some((target.key, open_movie(&target.path)?));
            }
            let movie = &mut decoded.as_mut().ok_or("Picture decoder unavailable")?.1;
            let source = movie.frame_at(target.seconds).map_err(|error| error.to_string())?;
            let aspect = movie.info().pixel_aspect;
            let w = f64::from(source.width) * aspect;
            let h = f64::from(source.height);
            let scale = (1920.0 / w).min(1080.0 / h).min(1.0);
            let raster = ((w * scale).round().clamp(1.0, 1920.0) as u32, (h * scale).round().clamp(1.0, 1080.0) as u32);
            let stamp = (target.key, source.index, target.space);
            let (rate_numerator, rate_denominator) =
                movie.nominal_frame_rate().unwrap_or_else(|| ((movie.info().frame_rate * 1000.0).round().clamp(1000.0, 240_000.0) as u32, 1000));
            let mode = Mode { width: raster.0, height: raster.1, rate_numerator, rate_denominator, color: target.space };
            Ok((source, aspect, mode, stamp))
        })();
        let (source, aspect, mode, stamp) = match picture {
            Ok(picture) => picture,
            Err(error) => {
                set_status(&mailbox.0, ctx, Status::Unavailable(error));
                continue;
            }
        };
        if sent == Some(stamp) && accepted == Some(mode) {
            continue;
        }
        let Ok(frame) =
            present_frame(source, aspect, PreviewOptions { raster: Some((mode.width, mode.height)), space: mode.color, ..Default::default() })
        else {
            set_status(&mailbox.0, ctx, Status::Unavailable("Could not scale external picture".into()));
            continue;
        };
        let transmit = (|| -> std::io::Result<()> {
            if stream.is_none() {
                set_status(&mailbox.0, ctx, Status::Connecting);
                stream = Some(connected(addr)?);
            }
            let stream = stream.as_mut().ok_or(std::io::ErrorKind::NotConnected)?;
            if accepted != Some(mode) {
                output::negotiate(stream, mode)?;
                accepted = Some(mode);
            }
            {
                let state = lock(&mailbox.0);
                if state.stop || state.target.is_none() {
                    return Ok(());
                }
            }
            output::send_frame(stream, mode, &frame)?;
            output::confirm_frame(stream)?;
            sent = Some(stamp);
            set_status(&mailbox.0, ctx, Status::Active(mode));
            Ok(())
        })();
        if let Err(error) = transmit {
            stream = None;
            accepted = None;
            sent = None;
            set_status(&mailbox.0, ctx, Status::Retry(error.to_string()));
            let common = lock(&mailbox.0);
            // Back off on the same endpoint even when the UI offers a new frame every tick.
            let (common, _) =
                mailbox.1.wait_timeout_while(common, RETRY, |state| !state.stop && state.target.is_some()).unwrap_or_else(PoisonError::into_inner);
            // Retry the latest request, including a still whose position did not change.
            handled = common.generation.wrapping_sub(1);
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    address: Option<SocketAddr>,
    draft: String,
    space: ViewingSpace,
    worker: Option<Worker>,
    scope: Option<Arc<file_access::AutomationRoots>>,
    start_error: Option<String>,
}

impl State {
    pub(crate) fn disable(&mut self) {
        self.worker = None;
        self.address = None;
        self.scope = None;
        self.start_error = None;
    }

    fn status(&self) -> Status {
        if let Some(worker) = &self.worker {
            worker.status()
        } else if let Some(error) = &self.start_error {
            Status::Unavailable(error.clone())
        } else if self.address.is_some() {
            Status::Waiting
        } else {
            Status::Off
        }
    }

    fn configure(&mut self, p: &Value) -> Result<Value, String> {
        let space: ViewingSpace = p
            .get("space")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| "Choose sRGB or Display P3".to_owned())?
            .unwrap_or(self.space);
        if let Some(next) = p.get("address") {
            if next.is_null() {
                self.disable();
            } else {
                let address = next
                    .as_str()
                    .and_then(|value| value.trim().parse::<SocketAddr>().ok())
                    .filter(|addr| addr.ip().is_loopback() && addr.port() != 0)
                    .ok_or_else(|| "Enter a loopback monitor address such as 127.0.0.1:50321".to_string())?;
                self.disable();
                self.address = Some(address);
                self.draft = address.to_string();
                self.scope = file_access::current();
            }
        }
        self.space = space;
        let status = match self.status() {
            Status::Off => json!({"state":"off"}),
            Status::Waiting => json!({"state":"waiting"}),
            Status::Connecting => json!({"state":"connecting"}),
            Status::Retry(details) => json!({"state":"retrying","details":details}),
            Status::Unavailable(details) => json!({"state":"unavailable","details":details}),
            Status::Active(mode) => {
                json!({"state":"active","width":mode.width,"height":mode.height,"rate":[mode.rate_numerator,mode.rate_denominator],"space":mode.color})
            }
        };
        Ok(json!({"address":self.address.map(|addr|addr.to_string()),"space":self.space,"status":status}))
    }
}

pub(crate) fn command(app: &mut SoundApp, params: &Value) -> Result<Value, String> {
    app.video_output.configure(params)
}

pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(address) = app.video_output.address else { return };
    let position = app.picture_position();
    let s = app.engine.session();
    let target = online(s).then(|| picture_at(s, position)).flatten().and_then(|picture| {
        let path = picture.path.ok()?;
        Some(Request { key: picture.key, path: path.into(), seconds: picture.target.secs_at(position).max(0.0), space: app.video_output.space })
    });
    let state = &mut app.video_output;
    if state.worker.is_none() && state.start_error.is_none() {
        match Worker::start(address, state.scope.clone(), ctx.clone()) {
            Ok(worker) => state.worker = Some(worker),
            Err(error) => state.start_error = Some(error.to_string()),
        }
    }
    if let Some(worker) = &state.worker {
        worker.submit(target);
    }
    if app.engine.transport.playing {
        ctx.request_repaint_after(Duration::from_millis(12));
    }
}

pub(crate) fn controls(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.collapsing(text("External Picture Output"), |ui| {
        let mut action = None;
        let mut color = app.video_output.space;
        ui.horizontal(|ui| {
            let label = ui.label(text("Monitor address"));
            let input = ui.text_edit_singleline(&mut app.video_output.draft).labelled_by(label.id);
            if (input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || ui.button(text("Connect picture monitor")).clicked() {
                action = Some(json!({"address":app.video_output.draft}));
            }
            if ui.add_enabled(app.video_output.address.is_some(), egui::Button::new(text("Disconnect picture monitor"))).clicked() {
                action = Some(json!({"address":null}));
            }
        });
        let label = |space| {
            text(match space {
                ViewingSpace::Srgb => "sRGB",
                ViewingSpace::DisplayP3 => "Display P3",
            })
        };
        egui::ComboBox::from_label(text("External picture color space")).selected_text(label(color)).show_ui(ui, |ui| {
            ui.selectable_value(&mut color, ViewingSpace::Srgb, label(ViewingSpace::Srgb));
            ui.selectable_value(&mut color, ViewingSpace::DisplayP3, label(ViewingSpace::DisplayP3));
        });
        if color != app.video_output.space {
            action.get_or_insert_with(|| json!({}))["space"] = json!(color);
        }
        if let Some(params) = action
            && let Err(error) = app.run(COMMAND, params)
        {
            app.ui.status = error;
        }
        let (status, details) = match app.video_output.status() {
            Status::Off => (text("External picture output is off"), None),
            Status::Waiting => (text("Waiting for timeline picture"), None),
            Status::Connecting => (text("Connecting to picture monitor"), None),
            Status::Active(mode) => (
                text("Picture monitor connected"),
                Some(format!("{} × {} · {:.3} fps", mode.width, mode.height, f64::from(mode.rate_numerator) / f64::from(mode.rate_denominator))),
            ),
            Status::Retry(error) => (text("Picture monitor disconnected. Retrying."), Some(error)),
            Status::Unavailable(error) => (text("External picture is unavailable"), Some(error)),
        };
        let response = ui.label(status);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, status));
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_live(egui::accesskit::Live::Polite);
        });
        if let Some(details) = details {
            ui.label(details);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_time::Samples;
    use soundcraft_video::{Frame, output::Packet};
    use std::io;
    use std::net::{Shutdown, TcpListener};
    use std::path::PathBuf;
    use std::time::Instant;

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn accept(listener: &TcpListener) -> TcpStream {
        let start = Instant::now();
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                    stream.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
                    return stream;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock && start.elapsed() < Duration::from_secs(4) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("picture monitor never connected: {error}"),
            }
        }
    }

    fn proposal(stream: &mut TcpStream, previous: Option<Mode>, space: ViewingSpace) -> Mode {
        let Packet::Mode(mode) = output::receive(stream, previous).unwrap() else { panic!("expected a mode proposal before any pixels") };
        assert_eq!((mode.width, mode.height), (64, 16));
        assert_eq!(mode.rate_numerator, 24 * mode.rate_denominator);
        assert_eq!(mode.color, space);
        output::acknowledge(stream, true).unwrap();
        mode
    }

    fn frame(stream: &mut TcpStream, mode: Mode, index: usize) -> Frame {
        let Packet::Frame(frame) = output::receive(stream, Some(mode)).unwrap() else { panic!("unexpected mode proposal") };
        assert_eq!(frame.index, index);
        assert!((frame.time - index as f64 / 24.0).abs() < 0.000_1);
        output::acknowledge(stream, true).unwrap();
        frame
    }

    #[test]
    fn external_picture_output_negotiates_ordered_frames_changes_color_and_recovers_from_disconnect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = listener.local_addr().unwrap();
        let file = Fixture(std::env::temp_dir().join(format!("sc-external-picture-{}.mp4", std::process::id())));
        let chart = [[81, 90, 240], [145, 54, 34], [41, 240, 110], [184, 128, 128]];
        let bytes = soundcraft_video::synth::h264_mp4_with(8, 1, 4, 1, 24, &|index, x, _| {
            if x == 3 { [chart[3][0] + (index * 5) as u8, 128, 128] } else { chart[x] }
        })
        .unwrap();
        std::fs::write(&file.0, &bytes).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_video", &json!({"path":file.0,"import_audio":false})).unwrap();
        let mut app = SoundApp::new(engine, None, crate::Services::default());
        assert!(app.run(COMMAND, json!({"address":"192.0.2.12:50321"})).is_err());
        app.video_output.draft = endpoint.to_string();
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(
            |ui, app| {
                step(app, ui.ctx());
                controls(app, ui);
            },
            app,
        );
        h.run_steps(2);
        h.get_by_label("External Picture Output").click();
        h.run_steps(2);
        h.get_by_label("Connect picture monitor").click();
        h.run_steps(2);
        assert_eq!(h.state().video_output.address, Some(endpoint));
        h.state_mut().run("transport.play", json!({})).unwrap();
        h.state_mut().handle_transport(0.0);
        assert!(h.state().engine.transport.playing);

        let mut monitor = accept(&listener);
        let mode = proposal(&mut monitor, None, ViewingSpace::Srgb);
        let original = frame(&mut monitor, mode, 0);
        let mut expected = Movie::open(bytes).unwrap();
        assert_eq!(original.rgba, expected.frame(0).unwrap().rgba);
        let rate = h.state().engine.session().sample_rate.as_f64();
        let advance = |h: &mut Harness<SoundApp>, index: usize| {
            h.state_mut().engine.transport.position = ((index as f64 + 0.15) * rate / 24.0).round() as Samples;
            h.run_steps(2);
        };
        for index in [1, 2, 3] {
            advance(&mut h, index);
            let actual = frame(&mut monitor, mode, index);
            let raw = expected.frame(index).unwrap();
            assert_eq!(actual.rgba, raw.rgba);
        }

        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "External picture color space").click();
        h.run_steps(2);
        h.get_by_label("Display P3").click();
        h.run_steps(2);
        let converted_mode = proposal(&mut monitor, Some(mode), ViewingSpace::DisplayP3);
        let converted = frame(&mut monitor, converted_mode, 3);
        let raw = expected.frame(3).unwrap();
        let at = (converted.width as usize * 8 + 8) * 4;
        let pixel = &converted.rgba[at..at + 3];
        assert!(pixel.iter().zip([234u8, 51, 35]).all(|(a, b)| a.abs_diff(b) < 4), "{pixel:?}");
        assert_ne!(converted.rgba, raw.rgba);

        let ctx = h.ctx.clone();
        let app = h.state_mut();
        let s = app.engine.session_arc();
        let picture = picture_at(&s, app.picture_position()).unwrap();
        let viewer = soundcraft_engine::cmd::picture_viewing_space(&s);
        assert_eq!(viewer, ViewingSpace::Srgb);
        let desktop = app
            .video
            .deliver_test_preview(
                &ctx,
                picture.key,
                picture.path.unwrap(),
                picture.target.secs_at(app.picture_position()),
                PreviewOptions { space: viewer, ..Default::default() },
            )
            .unwrap();
        assert_eq!(desktop.rgba, raw.rgba);

        monitor.shutdown(Shutdown::Both).unwrap();
        drop(monitor);
        advance(&mut h, 4);
        let start = Instant::now();
        while !matches!(h.state().video_output.status(), Status::Retry(_)) {
            assert!(start.elapsed() < Duration::from_secs(3), "{}", h.state().ui.status);
            std::thread::sleep(Duration::from_millis(5));
        }
        h.run_steps(2);
        assert!(h.query_by_label("Picture monitor disconnected. Retrying.").is_some());

        let mut monitor = accept(&listener);
        let reconnect = proposal(&mut monitor, None, ViewingSpace::DisplayP3);
        assert_eq!(reconnect, converted_mode);
        frame(&mut monitor, reconnect, 4);
        advance(&mut h, 5);
        frame(&mut monitor, reconnect, 5);
        assert!(h.state().engine.transport.playing);
        h.get_by_label("Disconnect picture monitor").click();
        h.run_steps(2);
        assert_eq!(h.state().video_output.status(), Status::Off);
    }
}
