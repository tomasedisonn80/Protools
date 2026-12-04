use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};

// Original generated patch names and banks. The two patches intentionally reuse program 17.
const MIDI_NAMES: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE MIDINameDocument PUBLIC "-//MIDI Manufacturers Association//DTD MIDI Name Document 1.0//EN" "http://www.midi.org/dtds/MIDINameDocument10.dtd">
<MIDINameDocument>
  <Author>SoundCraft test fixture</Author>
  <MasterDeviceNames>
    <Manufacturer>Green Room</Manufacturer><Model>Copper Twin</Model>
    <ChannelNameSet Name="Main">
      <PatchBank Name="Stage Bank">
        <MIDICommands><ControlChange Control="0" Value="1"/><ControlChange Control="32" Value="0"/></MIDICommands>
        <PatchNameList><Patch Number="18" Name="Grounded Bass" ProgramChange="17"/></PatchNameList>
      </PatchBank>
      <PatchBank Name="Balcony Bank">
        <MIDICommands><ControlChange Control="0" Value="2"/><ControlChange Control="32" Value="7"/></MIDICommands>
        <UsePatchNameList Name="Balcony Patches"/>
      </PatchBank>
    </ChannelNameSet>
    <PatchNameList Name="Balcony Patches"><Patch Number="18" Name="Glass Bells" ProgramChange="17"/></PatchNameList>
  </MasterDeviceNames>
</MIDINameDocument>
"#;

fn choose_bank(harness: &mut Harness<'_, SoundApp>, bank: &str, name: &str) {
    invoke_menu(harness.state_mut(), "track.midi_patch_names", "Track > MIDI Patch Names...");
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::ComboBox, "MIDI Bank").click();
    harness.run_steps(3);
    harness.get_by_label(bank).click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::ComboBox, "MIDI Program").click();
    harness.run_steps(3);
    harness.get_by_label(name).click();
    harness.run_steps(3);
    harness.get_by_label("Apply").click();
    harness.run_steps(3);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_reopened_midi_definition_keeps_two_distinct_named_banks_with_the_same_program() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-MIDI-Patch-Names").unwrap();
    let original = folder.join("Copper Twin.midnam");
    let project = folder.join("Named patches.scraft");
    std::fs::write(&original, MIDI_NAMES).unwrap();
    let picked = original.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, extensions| {
            assert_eq!(purpose, "setup.import_midi_patch_names");
            assert_eq!(extensions, ["midnam"]);
            Some(picked.clone())
        })),
        ..Default::default()
    };
    let mut app = SoundApp::new(Engine::default(), None, services);
    let track = app.run("track.new", json!({"name":"Named patches", "kind":"midi"})).unwrap()["tracks"][0].clone();
    invoke_menu(&mut app, "setup.import_midi_patch_names", "Setup > MIDI > Import MIDI Patch Names...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(3);
    assert_eq!(std::fs::read(&original).unwrap(), MIDI_NAMES);
    std::fs::remove_file(original).unwrap();
    let app = h.state_mut();
    app.run("session.save_as", json!({"path":project})).unwrap();
    app.run("session.open", json!({"path":project})).unwrap();
    app.run("edit.select", json!({"tracks":[track]})).unwrap();
    let definitions = app.run("setup.midi_patch_definitions", json!({})).unwrap();
    let device = &definitions["definitions"][0];
    assert_eq!(device["model"], "Copper Twin");
    assert_eq!(device["banks"][0]["patches"][0]["program"], device["banks"][1]["patches"][0]["program"]);

    for (bank, name, address) in [("Stage Bank", "Grounded Bass", [1, 0]), ("Balcony Bank", "Glass Bells", [2, 7])] {
        choose_bank(&mut h, bank, name);
        let saved = h.state_mut().run("track.midi_patch_names", json!({"track":track})).unwrap();
        assert_eq!(saved["patch"], json!({"definition":device["id"], "bank":address, "program":17}));
    }
    std::fs::remove_dir_all(folder).unwrap();
}
