use super::{Color32, Rect, SoundApp, TrackId, Ui, json, pos2, vec2};
use crate::preferences::PluginMenuOrganization;

mod organization;

#[derive(Clone, Copy)]
struct DspTarget {
    track: TrackId,
    slot: usize,
}

impl DspTarget {
    fn for_insert(app: &SoundApp, track: TrackId, slot: usize) -> Option<Self> {
        let use_dsp = app.engine.session().track(track).is_some_and(|track| {
            matches!(track.kind, soundcraft_model::TrackKind::Audio | soundcraft_model::TrackKind::Aux | soundcraft_model::TrackKind::Folder)
        });
        (use_dsp && app.player.as_ref().is_some_and(soundcraft_playback::Player::tracking_dsp_available)).then_some(Self { track, slot })
    }

    fn supports(self, app: &SoundApp, plugin: &str) -> bool {
        app.player.as_ref().is_some_and(|p| p.tracking_dsp_supports_insert(app.engine.session(), self.track, self.slot, plugin))
    }
}

fn dsp_filter(ui: &mut Ui, search_id: egui::Id, target: Option<DspTarget>) -> bool {
    let id = search_id.with("dsp-only");
    let pass = ui.ctx().cumulative_pass_nr();
    let mut dsp_only = ui.data(|data| data.get_temp::<(u64, bool)>(id)).is_some_and(|(last, checked)| last.saturating_add(1) >= pass && checked);
    // If the selected backend goes away while filtering, do not silently replace a DSP-only
    // list with host results under the cursor. The checkbox remains available to undo the filter.
    if target.is_none() && !dsp_only {
        ui.data_mut(|data| data.remove_temp::<(u64, bool)>(id));
        return false;
    }
    ui.checkbox(&mut dsp_only, crate::localization::text("DSP-capable only"))
        .on_hover_text(crate::localization::text("Show effects that can run on the selected DSP backend."));
    ui.data_mut(|data| data.insert_temp(id, (pass, dsp_only)));
    dsp_only
}

/// An insert's menu: a search field that takes typing at once, then (until something is typed)
/// Bypass and removal and the plugins by category and format.
pub fn plugin_menu(app: &mut SoundApp, ui: &mut Ui, id: TrackId, slot: usize, occupied: bool) {
    let session = app.engine.session();
    let track = session.track(id);
    let cache = track.and_then(|track| soundcraft_model::freeze::cache(session, track)).filter(|cache| session.pool.contains(cache.source));
    if cache.is_some_and(|cache| cache.covers(slot)) {
        if ui.button(crate::localization::text("Unfreeze")).clicked() {
            run_pick(app, ui, "track.freeze", json!({"track": id.0, "value": false}));
        }
        return;
    }
    let can_freeze = track.is_some_and(|track| {
        occupied
            && !track.inactive
            && !track.clips().is_empty()
            && matches!(track.kind, soundcraft_model::TrackKind::Audio | soundcraft_model::TrackKind::Instrument)
    });
    let target = DspTarget::for_insert(app, id, slot);
    let search_id = egui::Id::unique(("plugin-search", id.0, slot));
    let search = MenuSearch::show(ui, search_id, crate::localization::text("Search plugins…"));
    let dsp_only = dsp_filter(ui, search_id, target);
    if search.typing() || dsp_only {
        if let Some(plugin) = plugin_search(app, ui, &search, false, target, dsp_only) {
            if dsp_only && !target.is_some_and(|target| target.supports(app, &plugin)) {
                app.ui.status = crate::localization::text("This effect is no longer available on the selected DSP backend.").into();
            } else {
                pick_insert(app, ui, id, slot, &plugin);
            }
        }
        return;
    }
    if hardware_insert_menu(app, ui, id, slot) {
        return;
    }
    if can_freeze && ui.button(crate::localization::text("Freeze Through This Insert")).clicked() {
        run_pick(app, ui, "track.freeze", json!({"track": id.0, "through_slot": slot}));
        return;
    }
    if can_freeze && ui.button(crate::localization::text("Commit Through This Insert")).clicked() {
        run_pick(app, ui, "track.commit", json!({"track": id.0, "through_slot": slot}));
        return;
    }
    if occupied {
        let current = app.engine.session().track(id).and_then(|track| track.mixer.inserts.get(slot)).and_then(Option::as_ref);
        if let Some(insert) = current {
            let plugin = insert.plugin.clone();
            let info = plugin_info(&insert.plugin);
            if !insert.preset.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(crate::localization::text("Current Preset"));
                    ui.strong(&insert.preset);
                });
            }
            if let Some(info) = info {
                crate::panels::recall_insert_preset_menu(app, ui, id, slot, info);
            }
            crate::panels::plugin_aux_menu(app, ui, id, Some(slot), &plugin);
        }
        if let Some(active) =
            app.engine.session().track(id).and_then(|track| track.mixer.inserts.get(slot)).and_then(Option::as_ref).map(|insert| insert.active)
        {
            let label = crate::localization::text(if active { "Make Insert Inactive" } else { "Make Insert Active" });
            if ui.button(label).clicked() {
                run_pick(app, ui, "mix.insert_active", json!({"track": id, "slot": slot, "value": !active}));
                return;
            }
        }
        if ui.button(crate::localization::text("Bypass")).clicked() {
            run_pick(app, ui, "mix.insert_bypass", json!({"track": id.0, "slot": slot}));
        }
        if ui.button(crate::localization::text("no insert")).clicked() {
            run_pick(app, ui, "mix.insert_remove", json!({"track": id.0, "slot": slot}));
        }
        ui.separator();
    }
    if ui.button(crate::localization::text("Recall Inserts from Track Preset…")).clicked() {
        app.dialogs.open_recall_preset_inserts(id);
        ui.close();
        return;
    }
    if let Some(plugin) = default_effect_menu(app, ui, id, target) {
        pick_insert(app, ui, id, slot, plugin);
        return;
    }
    if let Some(plugin) = favorites_menu(app, ui, false, target) {
        pick_insert(app, ui, id, slot, &plugin);
        return;
    }
    if app.ui.plugin_menu_organization != PluginMenuOrganization::Format {
        if let Some(plugin) = organization::insert_catalog_menu(app, ui, target) {
            pick_insert(app, ui, id, slot, &plugin);
        }
        return;
    }
    let mut cats: Vec<soundcraft_dsp::Category> = Vec::new();
    for p in soundcraft_dsp::plugins() {
        if !p.is_instrument && !cats.contains(&p.category) {
            cats.push(p.category);
        }
    }
    for c in cats {
        ui.menu_button(format!("{c:?}"), |ui| {
            for p in soundcraft_dsp::plugins().iter().filter(|p| p.category == c && !p.is_instrument) {
                if plugin_choice(app, ui, p.id, p.name, false, target) {
                    pick_insert(app, ui, id, slot, p.id);
                }
            }
        });
    }
    if let Some(plugin) = hosted_menus(app, ui, false, target) {
        pick_insert(app, ui, id, slot, &plugin);
    }
}

fn default_effect_menu(app: &SoundApp, ui: &mut Ui, id: TrackId, target: Option<DspTarget>) -> Option<&'static str> {
    use soundcraft_dsp::Category;

    if !app.engine.session().track(id).is_some_and(|track| track.kind.is_audio_path()) {
        return None;
    }
    let entries =
        [("Default EQ", app.ui.default_eq.as_deref(), Category::Eq), ("Default Dynamics", app.ui.default_dynamics.as_deref(), Category::Dynamics)];
    entries.into_iter().find_map(|(label, plugin, category)| {
        let effect = crate::preferences::default_effect(plugin, category)?;
        let text = crate::localization::text;
        let label = format!("{} · {}", text(label), text(effect.name));
        effect_row(ui, false, &label, target.map(|target| target.supports(app, effect.id))).then_some(effect.id)
    })
}

/// The instrument picker of an instrument track: a search field that takes typing at once, then
/// (until something is typed) its instrument's editor and the built-in, CLAP, VST3 and Audio Units
/// instruments.
pub fn instrument_menu(app: &mut SoundApp, ui: &mut Ui, id: TrackId) {
    let slot = soundcraft_mix::INSTRUMENT_SLOT;
    let search = MenuSearch::show(ui, egui::Id::unique(("instrument-search", id.0)), crate::localization::text("Search instruments…"));
    if search.typing() {
        if let Some(plugin) = plugin_search(app, ui, &search, true, None, false) {
            run_pick(app, ui, "mix.instrument", json!({"track": id.0, "plugin": plugin}));
        }
        return;
    }
    let current = app.engine.session().track(id).and_then(|t| t.instrument.clone());
    if let Some(info) = current.as_ref().and_then(|i| plugin_info(&i.plugin)) {
        ui.label(egui::RichText::new(info.name).strong());
        if current.as_ref().is_some_and(|i| !soundcraft_mix::is_third_party(&i.plugin))
            && ui.button(crate::localization::text("Edit Parameters…")).clicked()
        {
            if !app.ui.plugin_windows.contains(&(id, slot)) {
                app.ui.plugin_windows.push((id, slot));
            }
            ui.close();
        }
        if soundcraft_clap_host::supports_sample_input(info.id) && ui.button(crate::localization::text("Sample Input…")).clicked() {
            if !app.ui.plugin_windows.contains(&(id, slot)) {
                app.ui.plugin_windows.push((id, slot));
            }
            ui.close();
        }
        if let Some(p) = &app.player
            && p.has_editor(id, slot)
        {
            if p.editor_open(id, slot) {
                if ui.button(crate::localization::text("Close Plugin Editor")).clicked() {
                    p.close_editor(id, slot);
                    ui.close();
                }
            } else if ui.button(crate::localization::text("Open Plugin Editor")).clicked() {
                if let Err(e) = p.open_editor(id, slot) {
                    app.ui.status = format!("{}: {}", info.name, crate::localization::error_text(&e.to_string()));
                }
                ui.close();
            }
        }
        ui.separator();
    }
    if let Some(instrument) = &current {
        midi_transposer_menu(app, ui, id);
        crate::panels::plugin_aux_menu(app, ui, id, None, &instrument.plugin);
        ui.separator();
    }
    let mut picked = favorites_menu(app, ui, true, None);
    ui.menu_button(crate::localization::text("Built-in"), |ui| {
        for p in soundcraft_dsp::plugins().iter().filter(|p| p.is_instrument) {
            if plugin_choice(app, ui, p.id, p.name, false, None) {
                picked = Some(p.id.to_string());
            }
        }
    });
    if let Some(p) = hosted_menus(app, ui, true, None) {
        picked = Some(p);
    }
    if let Some(plugin) = picked {
        run_pick(app, ui, "mix.instrument", json!({"track": id.0, "plugin": plugin}));
    }
}

fn midi_transposer_menu(app: &mut SoundApp, ui: &mut Ui, track: TrackId) {
    let installed = soundcraft_mix::midi_transposer(app.engine.session(), track);
    let Some(setting) = installed else {
        if ui.button(crate::localization::text("Add MIDI Transposer")).clicked() {
            let _ = app.run("mix.midi_transposer", json!({"track": track, "semitones": 12}));
        }
        return;
    };
    ui.menu_button(crate::localization::text("MIDI Transposer"), |ui| {
        ui.horizontal(|ui| {
            let label = ui.label(crate::localization::text("Semitones"));
            let mut semitones = setting.semitones;
            if ui.add(egui::DragValue::new(&mut semitones).range(-127..=127).update_while_editing(false)).labelled_by(label.id).changed() {
                let _ = app.run("mix.midi_transposer", json!({"track": track, "semitones": semitones}));
            }
        });
        let mut bypass = setting.bypass;
        if ui.checkbox(&mut bypass, crate::localization::text("Bypass MIDI Transposer")).changed() {
            let _ = app.run("mix.midi_transposer", json!({"track": track, "bypass": bypass}));
        }
        if ui.button(crate::localization::text("Remove MIDI Transposer")).clicked() {
            let _ = app.run("mix.midi_transposer", json!({"track": track, "remove": true}));
            ui.close();
        }
    });
}

/// Inserts the plugin picked in an insert's menu and, as DAWs do, opens it once the audio engine has
/// it (`SoundApp::open_inserted`).
fn pick_insert(app: &mut SoundApp, ui: &Ui, id: TrackId, slot: usize, plugin: &str) {
    match app.run("mix.insert", json!({"track": id.0, "slot": slot, "plugin": plugin})) {
        Ok(_) => app.pending_open = Some((id, slot)),
        Err(e) => app.ui.status = e,
    }
    ui.close();
}

fn hardware_insert_menu(app: &mut SoundApp, ui: &mut Ui, id: TrackId, slot: usize) -> bool {
    use soundcraft_model::hardware_insert;
    let Some(track) = app.engine.session().track(id).filter(|track| !track.frozen) else { return false };
    if hardware_insert::width(track).is_none() {
        return false;
    }
    let insert = track.mixer.inserts.get(slot).and_then(Option::as_ref);
    let stored = insert.and_then(hardware_insert::Ports::of).map(|ports| [ports.send + 1, ports.input + 1, ports.latency]);
    let defaults = stored.unwrap_or([3, 1, 0]);
    let draft_key = egui::Id::unique(("hardware-insert", app.doc_epoch, id.0, slot, defaults));
    let request = ui
        .menu_button(crate::localization::text("Hardware Insert…"), |ui| {
            let mut draft = ui.ctx().data_mut(|data| data.get_temp::<[usize; 3]>(draft_key)).unwrap_or(defaults);
            let label = ui.label(crate::localization::text("First Send Channel"));
            ui.add(egui::DragValue::new(&mut draft[0]).range(1..=hardware_insert::MAX_PORT)).labelled_by(label.id);
            let label = ui.label(crate::localization::text("First Return Channel"));
            ui.add(egui::DragValue::new(&mut draft[1]).range(1..=hardware_insert::MAX_PORT)).labelled_by(label.id);
            let label = ui.label(crate::localization::text("Round-trip Latency (Samples)"));
            ui.add(egui::DragValue::new(&mut draft[2]).range(0..=soundcraft_model::MAX_DELAY_COMPENSATION_SAMPLES as usize)).labelled_by(label.id);
            ui.ctx().data_mut(|data| data.insert_temp(draft_key, draft));
            ui.button(crate::localization::text("Assign Hardware Insert")).clicked().then_some(draft)
        })
        .inner
        .flatten();
    if let Some([send, input, latency]) = request {
        let result = app.run("mix.hardware_insert", json!({"track":id,"slot":slot,"send":send,"return":input,"latency":latency}));
        if let Err(error) = result {
            app.ui.status = error;
        } else {
            ui.ctx().data_mut(|data| data.remove::<[usize; 3]>(draft_key));
            ui.close();
        }
        return true;
    }
    false
}

/// Runs a menu's pick, shows its error in the status line and closes the menu.
fn run_pick(app: &mut SoundApp, ui: &Ui, cmd: &str, params: serde_json::Value) {
    if let Err(e) = app.run(cmd, params) {
        app.ui.status = e;
    }
    ui.close();
}

/// The plugins whose name or vendor holds the search text: the built-in ones, then Audio Units
/// (listing them creates no instances) and whichever of CLAP and VST3 have been scanned, with a
/// button to scan each of the others. Returns the id picked.
fn plugin_search(
    app: &mut SoundApp,
    ui: &mut Ui,
    search: &MenuSearch,
    instruments: bool,
    target: Option<DspTarget>,
    dsp_only: bool,
) -> Option<String> {
    let mut built_in: Vec<&soundcraft_dsp::PluginInfo> =
        soundcraft_dsp::plugins().iter().copied().filter(|p| p.is_instrument == instruments && search.matches(p.name)).collect();
    built_in.sort_by_cached_key(|p| p.name.to_lowercase());
    let (clap, vst3) = (soundcraft_clap_host::cached(), soundcraft_vst3_host::cached());
    let mut hosted: Vec<(MenuPlugin, &str)> = Vec::new();
    for d in clap.iter().flatten().filter(|d| d.is_instrument == instruments) {
        hosted.push((MenuPlugin { id: d.id.clone(), name: d.name.clone(), vendor: d.vendor.clone() }, "CLAP"));
    }
    for d in vst3.iter().flatten().filter(|d| d.is_instrument == instruments) {
        hosted.push((MenuPlugin { id: d.id.clone(), name: d.name.clone(), vendor: d.vendor.clone() }, "VST3"));
    }
    for d in soundcraft_au_host::scan().into_iter().filter(|d| d.is_instrument == instruments) {
        hosted.push((MenuPlugin { id: d.id, name: d.name, vendor: d.vendor }, "AU"));
    }
    hosted.retain(|(p, _)| search.matches(&p.name) || search.matches(&p.vendor));
    hosted.sort_by_cached_key(|(p, format)| (p.name.to_lowercase(), *format));
    if dsp_only {
        built_in.retain(|p| target.is_some_and(|target| target.supports(app, p.id)));
        hosted.retain(|(p, _)| target.is_some_and(|target| target.supports(app, &p.id)));
    }
    let n = built_in.len() + hosted.len();
    let picked = search.rows_with_navigation(ui, n, 320.0, dsp_only, |ui, i, highlighted| match built_in.get(i) {
        Some(p) => plugin_choice(app, ui, p.id, p.name, highlighted, target),
        None => {
            let (p, format) = &hosted[i - built_in.len()];
            plugin_choice(app, ui, &p.id, &hosted_label(&p.name, &p.vendor, format), highlighted, target)
        }
    });
    if n == 0 {
        ui.weak(crate::localization::text("No matches"));
    }
    if clap.is_none() || vst3.is_none() {
        ui.separator();
        ui.horizontal(|ui| {
            if clap.is_none() && ui.small_button(crate::localization::text("Scan CLAP")).clicked() {
                soundcraft_clap_host::scan();
            }
            if vst3.is_none() && ui.small_button(crate::localization::text("Scan VST3")).clicked() {
                soundcraft_vst3_host::scan();
            }
        });
    }
    picked.map(|i| built_in.get(i).map_or_else(|| hosted[i - built_in.len()].0.id.clone(), |p| p.id.to_string()))
}

/// A picker menu's search field. It has the keyboard as soon as the menu opens and starts empty
/// each time; Up/Down move the highlight through the matches and Enter picks it.
pub(super) struct MenuSearch {
    id: egui::Id,
    query: String,
    highlight: usize,
    keys: [bool; 3],
}

impl MenuSearch {
    pub(super) fn show(ui: &mut Ui, id: egui::Id, hint: &str) -> Self {
        let pass = ui.ctx().cumulative_pass_nr();
        // Kept only while the menu stays open: one not shown last pass has just opened.
        let kept = ui.data(|d| d.get_temp::<(String, usize, u64)>(id)).filter(|s| s.2 + 1 >= pass);
        let opened = kept.is_none();
        let (mut text, mut highlight, _) = kept.unwrap_or_default();
        let field = ui.add(egui::TextEdit::singleline(&mut text).id(id.with("field")).hint_text(hint).return_key(None));
        if opened {
            field.request_focus();
        }
        if field.changed() {
            highlight = 0;
        }
        // egui's focus, as typing uses: `has_focus` also wants the window focused, which scripted input lacks.
        let focused = ui.memory(|m| m.has_focus(field.id));
        let keys = [egui::Key::ArrowUp, egui::Key::ArrowDown, egui::Key::Enter].map(|k| focused && ui.input(|i| i.key_pressed(k)));
        ui.data_mut(|d| d.insert_temp(id, (text.clone(), highlight, pass)));
        Self { id, query: text.trim().to_lowercase(), highlight, keys }
    }

    pub(super) fn typing(&self) -> bool {
        !self.query.is_empty()
    }

    pub(super) fn matches(&self, text: &str) -> bool {
        text.to_lowercase().contains(&self.query)
    }

    /// `n` matches in a scrolling list, each drawn by `row` (told whether it is highlighted);
    /// returns the one clicked, or the highlighted one on Enter.
    pub(super) fn rows(&self, ui: &mut Ui, n: usize, max_height: f32, row: impl FnMut(&mut Ui, usize, bool) -> bool) -> Option<usize> {
        self.rows_with_navigation(ui, n, max_height, false, row)
    }

    fn rows_with_navigation(
        &self,
        ui: &mut Ui,
        n: usize,
        max_height: f32,
        navigate_empty: bool,
        row: impl FnMut(&mut Ui, usize, bool) -> bool,
    ) -> Option<usize> {
        let row_h = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt(self.id.with("rows"))
            .max_height(max_height)
            .show_rows(ui, row_h, n, |ui, range| self.navigate_rows(ui, range, n, navigate_empty || self.typing(), row))
            .inner
    }

    /// The rows of `range` out of `n` matches, drawn into a list that scrolls and virtualises
    /// itself (a shared dropdown menu's list); `rows` is the same list in a scroll area of its own.
    pub(super) fn list_rows(
        &self,
        ui: &mut Ui,
        range: std::ops::Range<usize>,
        n: usize,
        row: impl FnMut(&mut Ui, usize, bool) -> bool,
    ) -> Option<usize> {
        self.navigate_rows(ui, range, n, self.typing(), row)
    }

    fn navigate_rows(
        &self,
        ui: &mut Ui,
        range: std::ops::Range<usize>,
        n: usize,
        typing: bool,
        mut row: impl FnMut(&mut Ui, usize, bool) -> bool,
    ) -> Option<usize> {
        let [up, down, enter] = self.keys;
        let highlight = match (up, down) {
            (_, true) => self.highlight + 1,
            (true, _) => self.highlight.saturating_sub(1),
            _ => self.highlight,
        }
        .min(n.saturating_sub(1));
        ui.data_mut(|d| d.get_temp_mut_or_default::<(String, usize, u64)>(self.id).1 = highlight);
        let mut picked = (typing && enter && n > 0).then_some(highlight);
        let row_h = ui.spacing().interact_size.y;
        let step = row_h + ui.spacing().item_spacing.y;
        if typing && (up || down) {
            let top = ui.max_rect().top() + (highlight as f32 - range.start as f32) * step;
            ui.scroll_to_rect(Rect::from_min_size(pos2(ui.max_rect().left(), top), vec2(1.0, row_h)), None);
        }
        for i in range {
            if row(ui, i, typing && i == highlight) {
                picked = Some(i);
            }
        }
        picked
    }
}

pub(super) fn menu_row(ui: &mut Ui, selected: bool, text: &str) -> bool {
    menu_row_named(ui, selected, text, text)
}

/// A menu row whose visible text can carry a secondary detail: the accessible name stays `name`, so
/// selectors and screen readers identify the row by its route, not its format suffix.
pub(super) fn menu_row_named(ui: &mut Ui, selected: bool, text: &str, name: &str) -> bool {
    let text = if selected { egui::RichText::new(text).color(Color32::WHITE) } else { egui::RichText::new(text) };
    let response = ui.add(egui::Button::selectable(selected, text).min_size(vec2(0.0, ui.spacing().interact_size.y)));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, ui.is_enabled(), name));
    response.clicked()
}

fn effect_row(ui: &mut Ui, selected: bool, label: &str, mode: Option<bool>) -> bool {
    use crate::localization::text;
    let Some(dsp) = mode else {
        return menu_row(ui, selected, label);
    };
    let label =
        if dsp { std::borrow::Cow::Owned(crate::localized_format!("{effect} · DSP", effect = label)) } else { std::borrow::Cow::Borrowed(label) };
    let rich = if selected { egui::RichText::new(label.as_ref()).color(Color32::WHITE) } else { egui::RichText::new(label.as_ref()) };
    let (mode, detail) = if dsp {
        ("Host and DSP", "Available on the host and the selected DSP backend")
    } else {
        ("Host only", "Available on the host only for this insert")
    };
    let response = ui.add(egui::Button::selectable(selected, rich).min_size(vec2(0.0, ui.spacing().interact_size.y))).on_hover_text(text(detail));
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label.as_ref());
        info.current_text_value = Some(text(mode).into());
        info
    });
    response.clicked()
}

/// The two buttons serve different actions, so favoriting a result leaves the chooser and slot alone.
fn plugin_choice(app: &mut SoundApp, ui: &mut Ui, id: &str, label: &str, highlighted: bool, target: Option<DspTarget>) -> bool {
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            let favorite = app.ui.favorite_plugins.contains(id);
            let picked = effect_row(ui, highlighted, label, target.map(|target| target.supports(app, id)));
            let action = if favorite {
                crate::localized_format!("Remove {} from favorites", label)
            } else {
                crate::localized_format!("Add {} to favorites", label)
            };
            let star = if favorite { "★" } else { "☆" };
            let button = ui.small_button(star).on_hover_text(&action);
            button.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), favorite, &action));
            if button.clicked() {
                if favorite {
                    app.ui.favorite_plugins.remove(id);
                } else {
                    app.ui.favorite_plugins.insert(id.to_owned());
                }
                app.recent_changed = true;
            }
            picked
        })
        .inner
    })
    .inner
}

fn hosted_label(name: &str, vendor: &str, format: &str) -> String {
    if vendor.is_empty() { format!("{name} ({format})") } else { format!("{name} — {vendor} ({format})") }
}

fn favorites_menu(app: &mut SoundApp, ui: &mut Ui, instruments: bool, target: Option<DspTarget>) -> Option<String> {
    ui.menu_button(crate::localization::text("Favorites"), |ui| {
        let favorites = &app.ui.favorite_plugins;
        let mut entries = Vec::new();
        for p in soundcraft_dsp::plugins() {
            if p.is_instrument == instruments && favorites.contains(p.id) {
                entries.push((p.id.to_owned(), p.name.to_owned()));
            }
        }
        // Scans are cached and only needed for formats with saved IDs. Catalog descriptors do not
        // instantiate processors or open editors, including when a favorite is no longer installed.
        macro_rules! append_format {
            ($prefix:literal, $host:ident, $format:literal) => {
                if favorites.iter().any(|id| id.starts_with($prefix)) {
                    for p in $host::scan() {
                        if p.is_instrument == instruments && favorites.contains(&p.id) {
                            entries.push((p.id, hosted_label(&p.name, &p.vendor, $format)));
                        }
                    }
                }
            };
        }
        append_format!("clap:", soundcraft_clap_host, "CLAP");
        append_format!("vst3:", soundcraft_vst3_host, "VST3");
        append_format!("au:", soundcraft_au_host, "AU");

        if entries.is_empty() {
            ui.weak(crate::localization::text("No favorites available"));
        }
        entries.sort_by_cached_key(|(_, label)| label.to_lowercase());
        let max_h = (ui.ctx().content_rect().height() - 80.0).max(160.0);
        egui::ScrollArea::vertical()
            .max_height(max_h)
            .show(ui, |ui| entries.into_iter().find_map(|(id, label)| plugin_choice(app, ui, &id, &label, false, target).then_some(id)))
            .inner
    })
    .inner
    .flatten()
}

/// A hosted plugin as the plugin menus list it.
struct MenuPlugin {
    id: String,
    name: String,
    vendor: String,
}

/// The CLAP, VST3 and (on macOS) Audio Units submenus, of effects or of instruments; returns the
/// id picked. Each format is scanned the first time its submenu opens, then cached by its host.
fn hosted_menus(app: &mut SoundApp, ui: &mut Ui, instruments: bool, target: Option<DspTarget>) -> Option<String> {
    let mut picked = None;
    ui.menu_button(crate::localization::text("CLAP"), |ui| {
        let list = soundcraft_clap_host::scan().into_iter().filter(|d| d.is_instrument == instruments);
        if let Some(p) =
            vendor_menus(app, ui, list.map(|d| MenuPlugin { id: d.id, name: d.name, vendor: d.vendor }).collect(), "No CLAP plugins found", target)
        {
            picked = Some(p);
        }
    });
    ui.menu_button(crate::localization::text("VST3"), |ui| {
        let list = soundcraft_vst3_host::scan().into_iter().filter(|d| d.is_instrument == instruments);
        if let Some(p) =
            vendor_menus(app, ui, list.map(|d| MenuPlugin { id: d.id, name: d.name, vendor: d.vendor }).collect(), "No VST3 plugins found", target)
        {
            picked = Some(p);
        }
    });
    if cfg!(target_os = "macos") {
        ui.menu_button(crate::localization::text("Audio Units"), |ui| {
            let list = soundcraft_au_host::scan().into_iter().filter(|d| d.is_instrument == instruments);
            if let Some(p) =
                vendor_menus(app, ui, list.map(|d| MenuPlugin { id: d.id, name: d.name, vendor: d.vendor }).collect(), "No Audio Units found", target)
            {
                picked = Some(p);
            }
        });
    }
    picked
}

/// One submenu per vendor (as Pro Tools lists plug-ins by manufacturer), each list scrolling
/// within the screen so that every plugin stays reachable however many are installed.
fn vendor_menus(app: &mut SoundApp, ui: &mut Ui, mut list: Vec<MenuPlugin>, none: &str, target: Option<DspTarget>) -> Option<String> {
    if list.is_empty() {
        ui.label(crate::localization::text(none));
        return None;
    }
    list.sort_by_cached_key(|p| (p.vendor.to_lowercase(), p.name.to_lowercase()));
    let mut vendors: Vec<&str> = list.iter().map(|p| p.vendor.as_str()).collect();
    vendors.dedup();
    let max_h = (ui.ctx().content_rect().height() - 80.0).max(160.0);
    let mut picked = None;
    egui::ScrollArea::vertical().id_salt("vendors").max_height(max_h).show(ui, |ui| {
        for v in vendors {
            ui.menu_button(if v.is_empty() { crate::localization::text("Unknown vendor") } else { v }, |ui| {
                egui::ScrollArea::vertical().id_salt("plugins").max_height(max_h).show(ui, |ui| {
                    for p in list.iter().filter(|p| p.vendor == v) {
                        if plugin_choice(app, ui, &p.id, &p.name, false, target) {
                            picked = Some(p.id.clone());
                        }
                    }
                });
            });
        }
    });
    picked
}

/// A built-in plugin's description, else a hosted CLAP (`clap:<id>`), VST3 (`vst3:<class id>`) or
/// Audio Unit (`au:<type>:<subtype>:<manufacturer>`) plugin's.
pub fn plugin_info(id: &str) -> Option<&'static soundcraft_dsp::PluginInfo> {
    soundcraft_dsp::plugin_info(id)
        .or_else(|| soundcraft_clap_host::plugin_info(id))
        .or_else(|| soundcraft_vst3_host::plugin_info(id))
        .or_else(|| soundcraft_au_host::plugin_info(id))
}

#[cfg(test)]
mod active_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn the_insert_menu_deactivates_and_restores_the_same_configured_slot() {
        let _palette = crate::theme::lock_test_palette();
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let track = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Gain source"));
        app.run("mix.insert", json!({"track": track, "slot": 1, "plugin": "gain", "params": {"gain": -8.0}, "preset": "Level"})).unwrap();
        let insert = move |app: &SoundApp| app.engine.session().track(track).unwrap().mixer.inserts[1].as_ref().unwrap().clone();
        let original = insert(&app);
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1150.0, 820.0)).build_ui_state(
            move |ui, app: &mut SoundApp| {
                ui.menu_button("Insert controls", |ui| plugin_menu(app, ui, track, 1, true));
            },
            app,
        );
        h.run_steps(4);
        for (action, active) in [("Make Insert Inactive", false), ("Make Insert Active", true)] {
            h.get_by_label("Insert controls").click();
            h.run_steps(2);
            h.get_by_label(action).click();
            h.run_steps(2);
            assert_eq!(insert(h.state()).active, active);
        }
        assert_eq!(insert(h.state()), original);
    }
}

#[cfg(test)]
mod midi_transposer_tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};
    use soundcraft_time::{Range, TICKS_PER_QUARTER};

    #[test]
    fn instrument_menu_adds_and_bypasses_the_midi_transposer_in_playback() {
        let _palette = crate::theme::lock_test_palette();
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Instrument"));
        let note =
            soundcraft_midi::Note { pitch: 57, velocity: 108, release_velocity: 64, muted: false, channel: 0, start: 0, length: TICKS_PER_QUARTER };
        let cid = session.new_clip_id();
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(
            cid,
            "Generated note",
            0,
            24_000,
            soundcraft_midi::Sequence { notes: vec![note], ..Default::default() },
        ));
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
        app.run("mix.instrument", json!({"track": track, "plugin": "subtractive_synth"})).unwrap();
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(760.0, 460.0))
            .build_ui_state(|ui, app| instrument_menu(app, ui, track), app);
        let render = |app: &SoundApp| soundcraft_mix::render_range(&app.playback_session(), Range::new(0, 32_000), 256);
        let dry = render(h.state());
        assert!(dry[0].iter().any(|sample| sample.abs() > 0.01));
        h.get_by_label("Add MIDI Transposer").click();
        h.run_steps(2);
        let shifted = render(h.state());
        assert_ne!(shifted, dry);
        h.get_by_label("MIDI Transposer").click();
        h.run_steps(2);
        h.get_by_label("Bypass MIDI Transposer").click();
        h.run_steps(2);
        assert_eq!(render(h.state()), dry);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(render(h.state()), shifted);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod dsp_catalog_tests {
    use super::*;
    use crate::Services;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_mix::{
        InstanceSpec,
        tracking_dsp::{Backend, InsertStatus},
    };
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct StereoAdapter {
        queries: Arc<AtomicUsize>,
        preparations: Arc<AtomicUsize>,
    }

    impl Backend for StereoAdapter {
        fn available(&self) -> bool {
            true
        }

        fn supports(&self, spec: &InstanceSpec) -> bool {
            self.queries.fetch_add(1, Ordering::Relaxed);
            spec.id == "gain" && spec.ch == 2
        }

        fn prepare(&mut self, spec: &InstanceSpec, rate: f32, block: usize) -> Option<Box<dyn soundcraft_dsp::Plugin>> {
            self.preparations.fetch_add(1, Ordering::Relaxed);
            let mut gain = soundcraft_dsp::create(&spec.id)?;
            gain.prepare(rate, block, spec.ch);
            Some(gain)
        }
    }

    #[test]
    fn insert_chooser_marks_only_backend_supported_effects_and_loads_the_requested_dsp_version() {
        let _palette = crate::theme::lock_test_palette();
        let mut engine = soundcraft_engine::Engine::default();
        let stereo = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Tracking"));
        let mono = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Mono"));
        let session = engine.session_mut();
        let source = soundcraft_engine::io::add_source(
            session,
            "Generated signal",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.15; 2048]; 2] },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Generated signal", source, 0, 0, 2048);
        session.track_mut(stereo).unwrap().playlist_mut().unwrap().clips.push(clip);
        engine.execute("setup.tracking_dsp", &json!({"enabled":true})).unwrap();
        engine.execute("mix.record_arm", &json!({"track":stereo,"value":true})).unwrap();
        let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
        let preparations = Arc::new(AtomicUsize::new(0));
        let queries = Arc::new(AtomicUsize::new(0));
        player.set_tracking_dsp_backend(
            Some(Box::new(StereoAdapter { queries: Arc::clone(&queries), preparations: Arc::clone(&preparations) })),
            engine.session_arc(),
        );
        assert!(!player.tracking_dsp_supports_insert(engine.session(), mono, 0, "gain"));
        let app = SoundApp::new(engine, Some(player), Services::default());
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1160.0, 780.0))
            .build_ui_state(
                move |ui, app| {
                    ui.menu_button("Open Insert Chooser", |ui| {
                        let occupied = app.engine.session().track(stereo).unwrap().mixer.inserts[0].is_some();
                        plugin_menu(app, ui, stereo, 0, occupied);
                    });
                },
                app,
            );
        h.run_steps(4);
        h.get_by_label("Open Insert Chooser").click();
        h.run_steps(3);
        h.get_by_label("Other").click();
        h.run_steps(3);
        assert_eq!(h.get_by_label("Gain · DSP").value().as_deref(), Some("Host and DSP"));
        assert_eq!(h.get_by_label("Invert").value().as_deref(), Some("Host only"));
        assert!(h.query_by_label("Invert · DSP").is_none());
        assert!(queries.load(Ordering::Relaxed) > 1);
        assert_eq!(preparations.load(Ordering::Relaxed), 0, "the chooser is a metadata query, not an allocation");

        h.get_by_label("Invert").click();
        h.run_steps(3);
        {
            let app = h.state();
            assert_eq!(app.engine.session().track(stereo).unwrap().mixer.inserts[0].as_ref().unwrap().plugin, "invert");
            app.player.as_ref().unwrap().update_session(app.engine.session_arc());
        }
        assert_eq!(preparations.load(Ordering::Relaxed), 0, "the ordinary host-only selection still works");

        h.get_by_label("Open Insert Chooser").click();
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::CheckBox, "DSP-capable only").focus();
        h.step();
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        assert!(h.query_by_label("Invert").is_none());
        h.get_by_label("Gain · DSP").focus();
        h.step();
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        let app = h.state();
        assert_eq!(app.engine.session().track(stereo).unwrap().mixer.inserts[0].as_ref().unwrap().plugin, "gain");
        let player = app.player.as_ref().unwrap();
        player.update_session(app.engine.session_arc());
        player.play(0, None, None);
        let mut output = vec![0.0; 1024];
        callback(&mut output);
        assert_eq!(preparations.load(Ordering::Relaxed), 1);
        assert_eq!(player.meters().tracks[&stereo].tracking_dsp_inserts[0], InsertStatus::Direct);
        assert!(output.iter().any(|sample| sample.abs() > 0.1));
    }
}
