//! Main-thread companion editor for an explicitly opened clip.
use crate::{SoundApp, localization};
use egui::Ui;
use serde_json::{Value, json};
use soundcraft_clap_host::{AraArchive, AraClip, AraEditor, ClapDescriptor};
use soundcraft_dsp::SampleSource;
use soundcraft_engine::ara_clip::{self, Archive, Placement};
use soundcraft_model::{ClipId, SourceAudio, b64};
use std::sync::Arc;
use std::time::Duration;

pub(crate) const COMMAND: &str = "clip.ara_editor";
const LABEL: &str = "Integrated Audio Editor";

struct SharedAudio(Arc<SourceAudio>);

impl SampleSource for SharedAudio {
    fn sample_rate(&self) -> f32 {
        self.0.buffer.sample_rate as f32
    }

    fn num_channels(&self) -> usize {
        usize::from(self.0.buffer.num_channels())
    }

    fn channel(&self, channel: usize) -> Option<&[f32]> {
        self.0.channel(channel)
    }

    fn frames(&self) -> usize {
        self.0.frames()
    }
}

pub(crate) struct Active {
    clip: ClipId,
    plugin: String,
    placement: Placement,
    audio: Arc<SourceAudio>,
    editor: AraEditor,
    baseline: Option<AraArchive>,
    preview: Option<u64>,
}

pub(crate) fn show_menu(app: &mut SoundApp, ui: &mut Ui, clip: ClipId) {
    if !app.engine.session().find_clip(clip).is_some_and(|(_, clip)| clip.is_audio()) {
        return;
    }
    ui.menu_button(localization::text(LABEL), |ui| {
        let mut any = false;
        for plugin in editors(soundcraft_clap_host::scan()) {
            any = true;
            if ui.button(&plugin.name).clicked() {
                let _ = app.run(COMMAND, json!({"clip": clip, "plugin": plugin.id}));
                ui.close();
            }
        }
        if app.ara_editor.as_ref().is_some_and(|editor| editor.clip == clip) && ui.button(localization::text("Audition Integrated Edit")).clicked() {
            let _ = app.run(COMMAND, json!({"action":"audition"}));
            ui.close();
        }
        if !any {
            ui.label(localization::text("No ARA-capable CLAP editors are installed"));
        }
    });
}

fn editors(plugins: Vec<ClapDescriptor>) -> impl Iterator<Item = ClapDescriptor> {
    plugins.into_iter().filter(|p| p.features.iter().any(|f| matches!(f.as_str(), "ara:supported" | "ara:required")))
}

fn open(app: &mut SoundApp, p: &Value) -> Result<Value, String> {
    let clip = if let Some(clip) = p.get("clip") {
        serde_json::from_value(clip.clone()).map_err(|_| "Pass a valid audio clip ID")?
    } else {
        let selection = &app.engine.session().edit.selected_clips;
        if selection.len() != 1 {
            return Err("Select one audio clip to open in the integrated editor".into());
        }
        selection.iter().copied().next().ok_or("Select one audio clip to open in the integrated editor")?
    };
    let input = ara_clip::input(app.engine.session(), clip)?;
    let archive = ara_clip::saved(app.engine.session(), clip);
    let installed =
        editors(soundcraft_clap_host::scan_allowed(|binary| soundcraft_engine::file_access::check_read(binary).is_ok())).collect::<Vec<_>>();
    let plugin = p.get("plugin").map(|value| value.as_str().ok_or("Pass an installed CLAP editor ID")).transpose()?.or_else(|| {
        archive.as_ref().map(|archive| archive.plugin.as_str()).or(match installed.as_slice() {
            [only] => Some(only.id.as_str()),
            _ => None,
        })
    });
    let plugin = plugin.ok_or("Choose an installed ARA-capable CLAP editor")?;
    let plugin = installed.iter().find(|d| d.id == plugin).ok_or("The selected ARA-capable CLAP editor is not installed")?;
    if archive.as_ref().is_some_and(|archive| archive.plugin != plugin.id) {
        return Err("This clip is already linked to a different integrated editor".into());
    }
    if let Some(active) = app.ara_editor.as_mut()
        && active.clip == clip
        && active.plugin == plugin.id
        && Arc::ptr_eq(&active.audio, &input.audio)
    {
        if active.placement != input.placement {
            active.editor.set_placement(input.placement.ara()).map_err(|error| error.to_string())?;
            active.placement = input.placement;
        }
        active.editor.open_window(&plugin.name).map_err(|error| error.to_string())?;
        return Ok(status(app));
    }

    if app.ara_editor.is_some() {
        capture(app)?;
    }
    // Only explicitly chosen installed plug-ins may be opened. Session data never supplies
    // a library path and opening a session alone does not instantiate a companion editor.
    let native_bundle = soundcraft_clap_host::scan::bundle_executable(&plugin.path).ok_or("The integrated editor bundle is unavailable")?;
    soundcraft_engine::file_access::check_read(native_bundle)?;
    let mut editor = AraEditor::open(
        &plugin.path,
        &plugin.plugin_id,
        AraClip {
            name: input.name,
            source_id: ara_clip::source_identity(input.placement.source),
            modification_id: ara_clip::modification_identity(clip),
            audio: Arc::new(SharedAudio(input.audio.clone())),
            placement: input.placement.ara(),
        },
    )
    .map_err(|error| error.to_string())?;
    if let Some(archive) = archive {
        let native = archive.native(clip).ok_or("The saved integrated editor data could not be decoded")?;
        editor.restore(&native).map_err(|error| error.to_string())?;
    }
    let baseline = editor.save().ok();
    editor.open_window(&plugin.name).map_err(|error| error.to_string())?;
    close(app);
    app.ara_editor =
        Some(Active { clip, plugin: plugin.id.clone(), placement: input.placement, audio: input.audio, editor, baseline, preview: None });
    Ok(status(app))
}

fn status(app: &SoundApp) -> Value {
    let Some(active) = app.ara_editor.as_ref() else { return json!({"open": false}) };
    json!({"open": active.editor.window_is_open(), "clip": active.clip, "plugin": active.plugin, "placement": active.placement})
}

pub(crate) fn command(app: &mut SoundApp, p: &Value) -> Result<Value, String> {
    let action = p.get("action").map_or(Some("open"), Value::as_str);
    let result = match action {
        Some("open") => open(app, p),
        Some("status") => Ok(status(app)),
        Some("capture") => capture(app).map(|()| status(app)),
        Some("audition") => audition(app),
        Some("close") => capture(app).map(|()| {
            close(app);
            status(app)
        }),
        _ => Err("Use open, status, audition, capture, or close for the integrated editor".into()),
    };
    if let Err(error) = &result {
        app.ui.status = localization::error_text(error);
    }
    result
}

pub(crate) fn close(app: &mut SoundApp) {
    if let Some(active) = app.ara_editor.take()
        && let Some(preview) = active.preview
        && let Some(player) = app.player.as_ref()
    {
        player.stop_owned_file_preview(preview);
    }
}

fn audition(app: &mut SoundApp) -> Result<Value, String> {
    sync(app)?;
    let active = app.ara_editor.as_mut().ok_or("Open an integrated editor before auditioning")?;
    let player = app.player.as_ref().filter(|player| !player.silent).ok_or("An audio output is required to audition the integrated edit")?;
    let length = usize::try_from(active.placement.length).map_err(|_| "The integrated edit has an invalid duration")?;
    active.editor.idle();
    let session = app.engine.session();
    let rendered = active
        .editor
        .render_preview(active.placement.timeline_start, length, |sample| soundcraft_mix::transport_at(session, sample, true, false))
        .map_err(|error| error.to_string())?;
    let buffer = craft_audio::AudioBuffer { sample_rate: active.placement.sample_rate, channels: rendered };
    let frames = soundcraft_playback::Player::prepare_file_preview(&buffer, player.device_rate);
    active.preview = player.play_owned_file_preview(frames, 0);
    if active.preview.is_none() {
        return Err("The integrated edit could not be auditioned".into());
    }
    Ok(json!({"clip": active.clip, "frames": length}))
}

fn sync(app: &mut SoundApp) -> Result<(), String> {
    let Some(active) = app.ara_editor.as_mut() else { return Ok(()) };
    let input = ara_clip::input(app.engine.session(), active.clip)?;
    if active.placement.source != input.placement.source || !Arc::ptr_eq(&active.audio, &input.audio) {
        // A relink with the same SourceId is still a different source. Do not save
        // an old editor document against the replacement.
        return Err("The linked audio source changed. Reopen the integrated editor to continue".into());
    }
    if active.placement != input.placement {
        active.editor.set_placement(input.placement.ara()).map_err(|error| error.to_string())?;
        active.placement = input.placement;
    }
    Ok(())
}

pub(crate) fn before_save(app: &mut SoundApp, command: &str) -> Result<(), String> {
    if !command.starts_with("session.save") {
        return Ok(());
    }
    capture(app).map_err(|error| {
        app.ui.status = localization::error_text(&error);
        app.ui.status.clone()
    })
}

pub(crate) fn capture(app: &mut SoundApp) -> Result<(), String> {
    if let Err(error) = sync(app) {
        close(app);
        app.ui.status = localization::error_text(&error);
        return Ok(());
    }
    let Some(active) = app.ara_editor.as_mut() else { return Ok(()) };
    active.editor.idle();
    let state = active.editor.save().map_err(|error| error.to_string())?;
    if active.baseline.as_ref() != Some(&state) {
        let archive = Archive {
            plugin: active.plugin.clone(),
            source: active.placement.source,
            factory_id: state.factory_id.clone(),
            archive_id: state.archive_id.clone(),
            data: b64::encode(&state.bytes),
        };
        app.engine.execute("clip.ara_store", &json!({"clip": active.clip, "archive": archive})).map_err(|error| error.to_string())?;
        active.baseline = Some(state);
    }
    Ok(())
}

pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    if let Err(error) = sync(app) {
        close(app);
        app.ui.status = localization::error_text(&error);
        return;
    }
    let Some(active) = app.ara_editor.as_ref() else { return };
    active.editor.idle();
    let open = active.editor.window_is_open();
    if active.editor.take_model_changed()
        && let Err(error) = capture(app)
    {
        app.ui.status = localization::error_text(&error);
    }
    if !open {
        if let Err(error) = capture(app) {
            app.ui.status = localization::error_text(&error);
            return;
        }
        close(app);
    } else {
        ctx.request_repaint_after(Duration::from_millis(30));
    }
}
