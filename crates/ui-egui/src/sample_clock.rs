//! Native hardware clock setup and live status for the Linux ALSA control backend.
use crate::{SoundApp, localization::text};
use serde_json::{Value, json};
use soundcraft_playback::sample_clock_device::{self, Change, Profile, ReferenceControls, Source, Status, WordClockControls};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub(crate) const COMMAND: &str = "setup.sample_clock_device";
const POLL: Duration = Duration::from_millis(300);

#[derive(Default)]
struct Draft {
    card: String,
    has_reference: bool,
    source_control: u32,
    internal: u32,
    external: u32,
    lock: u32,
    measured: u32,
    has_word: bool,
    enabled_control: u32,
    rate: u32,
}

impl Draft {
    fn profile(&self) -> Profile {
        Profile {
            card: self.card.trim().to_owned(),
            reference: self.has_reference.then_some(ReferenceControls {
                source: self.source_control,
                internal: self.internal,
                external: self.external,
                locked: self.lock,
                measured_rate: (self.measured != 0).then_some(self.measured),
            }),
            word_clock: self.has_word.then_some(WordClockControls { enabled: self.enabled_control, rate: self.rate }),
        }
    }
}

struct Job {
    receiver: Receiver<Result<Status, String>>,
    writing: bool,
}

#[derive(Default)]
pub(crate) struct State {
    profile: Option<Profile>,
    draft: Draft,
    queued: Option<Change>,
    job: Option<Job>,
    next_poll: Option<Instant>,
    status: Option<Status>,
    error: Option<String>,
    was_locked: bool,
}

impl State {
    fn observe(&mut self, response: Result<Status, String>) {
        match response {
            Ok(status) => {
                match status.reference.as_ref().map(|value| (value.source, value.locked)) {
                    Some((Source::External, Some(true))) => self.was_locked = true,
                    Some((Source::External, _)) => {}
                    _ => self.was_locked = false,
                }
                self.status = Some(status);
                self.error = None;
            }
            Err(error) => {
                self.error = Some(error);
                self.status = None;
            }
        }
    }

    fn reference_state(&self) -> &'static str {
        if self.error.is_some() {
            return "unavailable";
        }
        match self.status.as_ref().and_then(|status| status.reference.as_ref()).map(|r| (r.source, r.locked)) {
            Some((Source::External, Some(true))) => "locked",
            Some((Source::External, _)) if self.was_locked => "lost",
            Some((Source::External, _)) => "waiting",
            Some((Source::Internal, _)) => "internal",
            Some((Source::Other, _)) => "other",
            None => "unconfigured",
        }
    }

    fn result(&self) -> Value {
        json!({
            "profile":self.profile,
            "status":self.status,
            "reference_state":self.reference_state(),
            "pending":self.queued.is_some() || self.job.as_ref().is_some_and(|job| job.writing),
            "error":self.error,
        })
    }

    fn set_profile(&mut self, profile: Option<Profile>) -> Result<(), String> {
        if self.queued.is_some() || self.job.as_ref().is_some_and(|job| job.writing) {
            return Err(text("A hardware clock change is pending").to_owned());
        }
        if let Some(profile) = &profile {
            profile.validate()?;
        }
        self.profile = profile;
        self.job = None;
        self.status = None;
        self.error = None;
        self.next_poll = None;
        self.was_locked = false;
        Ok(())
    }

    fn change(&mut self, change: Change) -> Result<(), String> {
        let profile = self.profile.as_ref().ok_or_else(|| text("Connect a hardware clock profile first").to_owned())?;
        if self.queued.is_some() || self.job.as_ref().is_some_and(|job| job.writing) {
            return Err(text("A hardware clock change is pending").to_owned());
        }
        match change {
            Change::Reference(_) if profile.reference.is_none() => return Err(text("This profile does not configure a clock reference").to_owned()),
            Change::WordClock { .. } if profile.word_clock.is_none() => {
                return Err(text("This profile does not configure a Word Clock output").to_owned());
            }
            _ => {}
        }
        self.queued = Some(change);
        self.next_poll = None;
        Ok(())
    }
}

pub(crate) fn command(app: &mut SoundApp, p: &Value) -> Result<Value, String> {
    let source = p.get("source").map(|v| serde_json::from_value::<Source>(v.clone()).map_err(|e| e.to_string())).transpose()?;
    let word = p.get("word_clock").map(|v| v.as_bool().ok_or("word_clock must be true or false")).transpose()?;
    if (p.get("profile").is_some() && (source.is_some() || word.is_some())) || (source.is_some() && word.is_some()) {
        return Err(text("Apply one hardware clock change at a time").to_owned());
    }
    if let Some(profile) = p.get("profile") {
        app.sample_clock.set_profile(serde_json::from_value(profile.clone()).map_err(|e| e.to_string())?)?;
    }
    if source.is_some() || word.is_some() {
        if app.engine.transport.recording {
            return Err(text("Stop recording before changing the hardware clock").to_owned());
        }
        let rate = app.engine.session().sample_rate.hz();
        let change = source.map(Change::Reference).or_else(|| word.map(|enabled| Change::WordClock { enabled, session_rate: rate }));
        if let Some(change) = change {
            app.sample_clock.change(change)?;
        }
    }
    Ok(app.sample_clock.result())
}

pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    let state = &mut app.sample_clock;
    if state.profile.is_none() {
        return;
    }
    if let Some(job) = &state.job {
        match job.receiver.try_recv() {
            Ok(result) => {
                state.job = None;
                state.observe(result);
                state.next_poll = Some(Instant::now() + POLL);
            }
            Err(TryRecvError::Disconnected) => {
                state.job = None;
                state.observe(Err(text("Clock control disconnected").to_owned()));
                state.next_poll = Some(Instant::now() + POLL);
            }
            Err(TryRecvError::Empty) => return,
        }
    }
    if state.queued.is_none()
        && let Some(due) = state.next_poll
        && let Some(remains) = due.checked_duration_since(Instant::now())
    {
        ctx.request_repaint_after(remains);
        return;
    }
    let change = state.queued.take();
    if change.is_some() && app.engine.transport.recording {
        state.error = Some(text("Stop recording before changing the hardware clock").into());
        ctx.request_repaint_after(POLL);
        return;
    }
    if let Some(Change::WordClock { enabled: true, session_rate }) = change
        && app.engine.session().sample_rate.hz() != session_rate
    {
        state.error = Some(text("Project rate changed before the clock request was applied").into());
        ctx.request_repaint_after(POLL);
        return;
    }
    let Some(profile) = state.profile.clone() else { return };
    let (sender, receiver) = mpsc::channel();
    let repaint = ctx.clone();
    match std::thread::Builder::new().name("sample-clock-device".into()).spawn(move || {
        let result = sample_clock_device::device_status(&profile, change);
        let _ = sender.send(result);
        repaint.request_repaint();
    }) {
        Ok(_) => state.job = Some(Job { receiver, writing: change.is_some() }),
        Err(error) => {
            state.observe(Err(error.to_string()));
            state.next_poll = Some(Instant::now() + POLL);
            ctx.request_repaint_after(POLL);
        }
    }
}

fn field(ui: &mut egui::Ui, name: &str, value: &mut u32) {
    let label = ui.label(text(name));
    ui.add(egui::DragValue::new(value)).labelled_by(label.id);
}

pub(crate) fn controls(app: &mut SoundApp, ui: &mut egui::Ui) {
    ui.collapsing(text("Hardware Sample Clock"), |ui| {
        let mut action = None;
        let state = &mut app.sample_clock;
        let draft = &mut state.draft;
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(text("ALSA control device"));
            ui.text_edit_singleline(&mut draft.card).labelled_by(label.id);
        });
        ui.checkbox(&mut draft.has_reference, text("Configure clock reference"));
        if draft.has_reference {
            ui.horizontal_wrapped(|ui| {
                field(ui, "Clock source control ID", &mut draft.source_control);
                field(ui, "Internal enum value", &mut draft.internal);
                field(ui, "External enum value", &mut draft.external);
            });
            ui.horizontal_wrapped(|ui| {
                field(ui, "Reference lock control ID", &mut draft.lock);
                field(ui, "Measured rate control ID (optional)", &mut draft.measured);
            });
        }
        ui.checkbox(&mut draft.has_word, text("Configure Word Clock output"));
        if draft.has_word {
            ui.horizontal_wrapped(|ui| {
                field(ui, "Word Clock switch control ID", &mut draft.enabled_control);
                field(ui, "Word Clock rate control ID", &mut draft.rate);
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(text("Connect clock controls")).clicked() {
                action = Some(json!({"profile":draft.profile()}));
            }
            if ui.add_enabled(state.profile.is_some(), egui::Button::new(text("Disconnect clock controls"))).clicked() {
                action = Some(json!({"profile":null}));
            }
        });
        if let Some(profile) = &state.profile {
            ui.label(&profile.card);
            let busy = state.queued.is_some() || state.job.as_ref().is_some_and(|job| job.writing) || app.engine.transport.recording;
            if profile.reference.is_some() {
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new(text("Use Internal Clock"))).clicked() {
                        action = Some(json!({"source":"internal"}));
                    }
                    if ui.add_enabled(!busy, egui::Button::new(text("Use External Clock"))).clicked() {
                        action = Some(json!({"source":"external"}));
                    }
                });
                let state_label = match state.reference_state() {
                    "locked" => text("External sample clock locked"),
                    "lost" => text("External sample clock lost"),
                    "waiting" => text("Waiting for external sample clock"),
                    "internal" => text("Internal sample clock selected"),
                    "other" => text("Another clock reference is selected"),
                    _ => text("Clock reference unavailable"),
                };
                let response = ui.label(state_label);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, state_label));
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
                if let Some(rate) = state.status.as_ref().and_then(|status| status.reference.as_ref()).and_then(|reference| reference.measured_rate) {
                    ui.label(crate::localized_format!("Measured clock: {} Hz", rate));
                }
            }
            if profile.word_clock.is_some() {
                const LABEL: &str = "Enable Word Clock Output";
                let mut enabled = state.status.as_ref().and_then(|status| status.word_clock.as_ref()).is_some_and(|word| word.enabled);
                if ui.add_enabled(!busy && state.status.is_some(), egui::Checkbox::new(&mut enabled, text(LABEL))).changed() {
                    action = Some(json!({"word_clock":enabled}));
                }
                if let Some(word) = state.status.as_ref().and_then(|status| status.word_clock.as_ref()).filter(|word| word.enabled) {
                    ui.label(crate::localized_format!("Word Clock output: {} Hz", word.rate));
                    if word.rate != app.engine.session().sample_rate.hz()
                        && ui.add_enabled(!busy, egui::Button::new(text("Match Word Clock to Project Rate"))).clicked()
                    {
                        action = Some(json!({"word_clock":true}));
                    }
                }
            }
            if let Some(error) = &state.error {
                ui.label(error);
            }
        }
        if let Some(params) = action
            && let Err(error) = app.run(COMMAND, params)
        {
            app.ui.status = error;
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
    mod fixture {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../playback/tests/fixtures/alsa_clock_fixture.rs"));
    }
    use std::path::Path;

    fn pump(h: &mut Harness<'_, SoundApp>, mut ready: impl FnMut(&State) -> bool) {
        let until = Instant::now() + Duration::from_secs(4);
        while !ready(&h.state().sample_clock) {
            assert!(Instant::now() < until, "{}", h.state().sample_clock.result());
            h.run_steps(2);
            std::thread::sleep(Duration::from_millis(6));
        }
    }

    #[test]
    fn hardware_clock_controls_follow_actual_alsa_lock_loss_and_use_the_project_rate() {
        let Some(root) = std::env::var_os(fixture::ROOT) else {
            let playback_manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../playback");
            let scratch = fixture::runner(&playback_manifest);
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "sample_clock::tests::hardware_clock_controls_follow_actual_alsa_lock_loss_and_use_the_project_rate",
                    "--nocapture",
                ])
                .env(fixture::ROOT, &scratch.0)
                .env("ALSA_CONFIG_PATH", scratch.0.join("fixture.conf"))
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&child.stdout);
            assert!(child.status.success() && stdout.contains("1 passed"), "{}\n{}", stdout, String::from_utf8_lossy(&child.stderr));
            return;
        };
        let root = Path::new(&root);
        let mut engine = soundcraft_engine::Engine::default();
        engine.session_mut().sample_rate = soundcraft_time::SampleRate::new(96_000).unwrap();
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(
            |ui, app| {
                step(app, ui.ctx());
                controls(app, ui);
            },
            app,
        );
        h.run_steps(2);
        h.get_by_label("Hardware Sample Clock").click();
        h.run_steps(2);
        h.state_mut()
            .run(
                COMMAND,
                json!({"profile":{
                    "card":"dexclock",
                    "reference":{"source":1,"internal":0,"external":1,"locked":2,"measured_rate":3},
                    "word_clock":{"enabled":4,"rate":5}
                }}),
            )
            .unwrap();
        pump(&mut h, |state| state.reference_state() == "internal");
        h.get_by_label("Use External Clock").click();
        h.run_steps(2);
        pump(&mut h, |state| state.reference_state() == "waiting");
        fixture::independent_source(root, 48_000);
        pump(&mut h, |state| state.reference_state() == "locked");
        let locked = h.get_by_role_and_label(egui::Role::Status, "External sample clock locked");
        assert_eq!(locked.accesskit_node().live(), egui::accesskit::Live::Polite);
        assert!(h.query_by_label("Measured clock: 48000 Hz").is_some());
        fixture::independent_source(root, 0);
        pump(&mut h, |state| state.reference_state() == "lost");
        assert!(h.query_by_role_and_label(egui::Role::Status, "External sample clock lost").is_some());
        h.get_by_label("Use Internal Clock").click();
        h.run_steps(2);
        pump(&mut h, |state| state.reference_state() == "internal");
        assert_eq!(h.state().engine.session().sample_rate.hz(), 96_000);

        let enabled = |state: &State| state.status.as_ref().and_then(|status| status.word_clock.as_ref()).is_some_and(|word| word.enabled);
        h.get_by_label("Enable Word Clock Output").click();
        h.run_steps(2);
        pump(&mut h, enabled);
        let capture = || std::fs::read(root.join("word-out.pcm")).unwrap();
        assert_eq!(fixture::observe_rate(&capture()), Some(96_000));
        h.get_by_label("Enable Word Clock Output").click();
        h.run_steps(2);
        pump(&mut h, |state| !enabled(state) && state.status.is_some());
        assert_eq!(fixture::observe_rate(&capture()), None);
    }
}
