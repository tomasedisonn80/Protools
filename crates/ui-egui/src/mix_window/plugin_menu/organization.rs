use super::{DspTarget, PluginMenuOrganization, SoundApp, Ui, hosted_label, plugin_choice};
use crate::localization::text;
use soundcraft_dsp::Category;
use std::collections::BTreeMap;

struct Effect {
    id: String,
    name: String,
    vendor: String,
    format: Option<&'static str>,
    category: Category,
}

fn installed_effects() -> Vec<Effect> {
    let mut effects: Vec<_> = soundcraft_dsp::plugins()
        .iter()
        .filter(|plugin| !plugin.is_instrument)
        .map(|plugin| Effect {
            id: plugin.id.to_owned(),
            name: plugin.name.to_owned(),
            vendor: "SoundCraft".to_owned(),
            format: None,
            category: plugin.category,
        })
        .collect();
    macro_rules! add_host {
        ($host:ident, $format:literal) => {
            effects.extend($host::scan().into_iter().filter(|plugin| !plugin.is_instrument).map(|plugin| Effect {
                id: plugin.id,
                name: plugin.name,
                vendor: plugin.vendor,
                format: Some($format),
                category: plugin.category,
            }));
        };
    }
    add_host!(soundcraft_clap_host, "CLAP");
    add_host!(soundcraft_vst3_host, "VST3");
    add_host!(soundcraft_au_host, "AU");
    effects.sort_by_cached_key(|effect| (effect.name.to_lowercase(), effect.vendor.to_lowercase(), effect.id.clone()));
    effects
}

fn category_label(category: Category) -> &'static str {
    use Category::*;
    text(match category {
        Eq => "EQ",
        Dynamics => "Dynamics",
        PitchShift => "Pitch Shift",
        Reverb => "Reverb",
        Delay => "Delay",
        Modulation => "Modulation",
        Harmonic => "Harmonic",
        Dither => "Dither",
        Instrument => "Instrument",
        Other => "Other",
    })
}

fn groups<'a>(effects: &'a [Effect], key: impl Fn(&'a Effect) -> &'a str) -> BTreeMap<&'a str, Vec<&'a Effect>> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for effect in effects {
        groups.entry(key(effect)).or_default().push(effect);
    }
    groups
}

pub(super) fn insert_catalog_menu(app: &mut SoundApp, ui: &mut Ui, target: Option<DspTarget>) -> Option<String> {
    use PluginMenuOrganization::*;
    let effects = installed_effects();
    let by_category = || groups(&effects, |effect| category_label(effect.category));
    let by_vendor = || groups(&effects, |effect| if effect.vendor.trim().is_empty() { text("Unknown vendor") } else { effect.vendor.trim() });
    match app.ui.plugin_menu_organization {
        Format => None,
        Category => effect_groups(app, ui, by_category(), true, target),
        Manufacturer => effect_groups(app, ui, by_vendor(), false, target),
        CategoryAndManufacturer => {
            let category = ui.menu_button(text("By Category"), |ui| effect_groups(app, ui, by_category(), true, target)).inner.flatten();
            let vendor = ui.menu_button(text("By Manufacturer"), |ui| effect_groups(app, ui, by_vendor(), false, target)).inner.flatten();
            category.or(vendor)
        }
    }
}

fn effect_groups(
    app: &mut SoundApp,
    ui: &mut Ui,
    groups: BTreeMap<&str, Vec<&Effect>>,
    label_vendor: bool,
    target: Option<DspTarget>,
) -> Option<String> {
    let max_h = (ui.ctx().content_rect().height() - 80.0).max(160.0);
    egui::ScrollArea::vertical()
        .id_salt("effect groups")
        .max_height(max_h)
        .show(ui, |ui| {
            groups.into_iter().find_map(|(group, entries)| {
                ui.menu_button(group, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("effects")
                        .max_height(max_h)
                        .show(ui, |ui| {
                            entries.into_iter().find_map(|effect| {
                                let vendor = if label_vendor { &effect.vendor } else { "" };
                                let label =
                                    effect.format.map_or_else(|| text(&effect.name).to_owned(), |format| hosted_label(&effect.name, vendor, format));
                                plugin_choice(app, ui, &effect.id, &label, false, target).then(|| effect.id.clone())
                            })
                        })
                        .inner
                })
                .inner
                .flatten()
            })
        })
        .inner
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{PluginMenuOrganization, SoundApp};
    use crate::mix_window::plugin_menu;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn regrouping_insert_menus_keeps_a_built_in_and_hosted_plugin_identity() {
        use PluginMenuOrganization::*;
        let _palette = crate::theme::lock_test_palette();
        crate::clap_test_fixture::fixture_dir();
        let cases: &[(PluginMenuOrganization, &[&str], &str, &str)] = &[
            (Format, &["CLAP", "SoundCraft tests"], "Fixture Gain", "clap:org.soundcraft.test.gain"),
            (Category, &["Other"], "Fixture Gain — SoundCraft tests (CLAP)", "clap:org.soundcraft.test.gain"),
            (Manufacturer, &["SoundCraft tests"], "Fixture Gain (CLAP)", "clap:org.soundcraft.test.gain"),
            (CategoryAndManufacturer, &["By Manufacturer", "SoundCraft tests"], "Fixture Gain (CLAP)", "clap:org.soundcraft.test.gain"),
            (CategoryAndManufacturer, &["By Category", "EQ"], "EQ 1-Band", "eq_1band"),
        ];
        for &(mode, groups, label, plugin) in cases {
            let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
            let track = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Grouping test"));
            app.ui.plugin_menu_organization = mode;
            let mut h =
                Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1_400.0, 1_000.0)).build_ui_state(
                    move |ui, app: &mut SoundApp| {
                        app.logic(ui.ctx());
                        ui.menu_button("Insert controls", |ui| plugin_menu(app, ui, track, 0, false));
                    },
                    app,
                );
            h.run_steps(4);
            for group in std::iter::once(&"Insert controls").chain(groups) {
                h.get_by_label(group).click();
                h.run_steps(3);
            }
            h.get_by_label(label).click();
            h.run_steps(2);
            assert_eq!(h.state().engine.session().track(track).unwrap().mixer.inserts[0].as_ref().unwrap().plugin, plugin);
        }
    }
}
