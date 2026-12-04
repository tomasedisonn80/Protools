use crate::{SoundApp, localization::text, widgets::named_text_field};
use serde_json::json;
use soundcraft_model::delivery_groups;

#[derive(Clone)]
struct Draft {
    group: Option<u16>,
    name: String,
    layout: &'static str,
}

impl Default for Draft {
    fn default() -> Self {
        Self { group: None, name: String::new(), layout: "5.1" }
    }
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui) {
    egui::CollapsingHeader::new(text("Delivery Groups")).show(ui, |ui| {
        let session = app.engine.session();
        let groups = delivery_groups::groups(&session.edit).into_iter().map(|group| (group.id, group.name.to_owned())).collect::<Vec<_>>();
        let tracks = session
            .tracks
            .iter()
            .filter(|track| delivery_groups::supports(track.kind))
            .map(|track| (track.id, track.name.clone(), delivery_groups::membership(&session.edit, track.id)))
            .collect::<Vec<_>>();
        let key = ui.scope_id().with("delivery groups");
        let mut draft = ui.data(|data| data.get_temp::<Draft>(key)).unwrap_or_default();
        let selected = groups.iter().find(|(id, _)| Some(*id) == draft.group);
        if selected.is_none() && draft.group.take().is_some() {
            draft.name.clear();
        }
        let label = ui.label(text("Delivery Group"));
        egui::ComboBox::from_id_salt(key)
            .selected_text(selected.map_or(text("New Group"), |(_, name)| name.as_str()))
            .show_ui(ui, |ui| {
                if ui.selectable_value(&mut draft.group, None, text("New Group")).changed() {
                    draft.name.clear();
                }
                for (id, name) in &groups {
                    if ui.selectable_value(&mut draft.group, Some(*id), name).changed() {
                        draft.name.clone_from(name);
                    }
                }
            })
            .response
            .labelled_by(label.id);
        ui.horizontal(|ui| {
            named_text_field(ui.text_edit_singleline(&mut draft.name), text("Group Name"));
            if let Some(group) = draft.group {
                if ui.button(text("Rename")).clicked() {
                    let _ = app.run("mix.delivery_group", json!({"action":"rename","group":group,"name":draft.name}));
                }
                if ui.button(text("Delete")).clicked() && app.run("mix.delivery_group", json!({"action":"remove","group":group})).is_ok() {
                    draft = Draft::default();
                }
            } else if ui.button(text("Create")).clicked()
                && let Ok(report) = app.run("mix.delivery_group", json!({"action":"create","name":draft.name}))
            {
                draft.group = report["id"].as_u64().and_then(|id| u16::try_from(id).ok());
            }
        });
        if let Some(group) = draft.group {
            let assigned = tracks.iter().any(|(_, _, member)| *member == Some(group));
            egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                for (track, name, assigned) in tracks {
                    let mut included = assigned == Some(group);
                    if ui.checkbox(&mut included, name).changed() {
                        let target = included.then_some(group);
                        let _ = app.run("mix.delivery_group", json!({"action":"assign","track":track,"group":target}));
                    }
                }
            });
            let ready = assigned && app.services.pick_save.is_some() && !app.engine.session().edit.selection.is_empty();
            ui.horizontal(|ui| {
                let label = ui.label(text("Render Layout"));
                egui::ComboBox::from_id_salt(key.with("layout"))
                    .selected_text(text(if draft.layout == "stereo" { "Stereo" } else { draft.layout }))
                    .show_ui(ui, |ui| {
                        for (format, label) in [("stereo", "Stereo"), ("5.1", "5.1"), ("7.1.4", "7.1.4")] {
                            ui.selectable_value(&mut draft.layout, format, text(label));
                        }
                    })
                    .response
                    .labelled_by(label.id);
                if ui.add_enabled(ready, egui::Button::new(text("Render Delivery Group"))).clicked()
                    && let Some(path) =
                        app.services.pick_save.as_ref().and_then(|save| save("Render Delivery Group", std::path::Path::new("Delivery Group.wav")))
                {
                    let _ = app.run("file.render_adm_group", json!({"path":path,"group":group,"format":draft.layout}));
                }
            });
        }
        ui.data_mut(|data| data.insert_temp(key, draft));
    });
}
