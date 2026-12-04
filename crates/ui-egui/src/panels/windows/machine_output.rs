use crate::SoundApp;
use crate::localization::text;
use serde_json::json;
use soundcraft_engine::cmd::{midi_machine_control_online, midi_machine_control_output};

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui) {
    let (original, mut device) = midi_machine_control_output(app.engine.session());
    let mut online = midi_machine_control_online(app.engine.session());
    if ui.checkbox(&mut online, text("MIDI Machine Control output online")).changed() {
        let _ = app.run("setup.external_machine_endpoints", json!({"mmc":online}));
    }
    let ports = super::midi_output_destinations(ui);
    let mut destination = original.clone();
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::new("mmc_out_port", text("Machine Control Destination")).selected_text(original.as_deref().unwrap_or(text("None"))).show_ui(
            ui,
            |ui| {
                changed |= ui.selectable_value(&mut destination, None, text("None")).changed();
                for port in ports.iter() {
                    changed |= ui.selectable_value(&mut destination, Some(port.clone()), port).changed();
                }
            },
        );
        let label = ui.label(text("Machine Control Destination Device ID"));
        let field = ui.add(egui::DragValue::new(&mut device).range(0..=126)).labelled_by(label.id);
        changed |= field.changed();
    });
    if changed {
        let _ = app.run("setup.midi_machine_control_output", json!({"destination": destination, "device_id": device}));
    }
    ui.horizontal(|ui| {
        for (label, action) in [("Send MMC Play", "play"), ("Send MMC Stop", "stop")] {
            if ui.add_enabled(online && destination.is_some(), egui::Button::new(text(label))).clicked() {
                let _ = app.run("transport.mmc_send", json!({"action": action}));
            }
        }
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_playback::midi::MidiInputs;
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn an_offline_mmc_endpoint_does_not_dispatch_queued_messages() {
        let packets = Rc::new(RefCell::new(Vec::new()));
        let captured = Rc::clone(&packets);
        let mut app = SoundApp::new(
            crate::Engine::default(),
            None,
            crate::Services {
                mmc_output_fixture: Some(Box::new(move |_, bytes| {
                    captured.borrow_mut().push(*bytes);
                    Ok(())
                })),
                ..Default::default()
            },
        );
        app.run("setup.midi_machine_control_output", json!({"destination":"Fixture bus","device_id":19})).unwrap();
        app.run("setup.external_machine_endpoints", json!({"serial":false})).unwrap();
        app.run("transport.mmc_send", json!({"action":"play"})).unwrap();
        app.handle_transport(0.0);
        assert_eq!(*packets.borrow(), [[0xF0, 0x7F, 19, 0x06, 2, 0xF7]]);

        app.run("setup.external_machine_endpoints", json!({"mmc":false,"serial":true})).unwrap();
        app.engine.transport_requests.push(soundcraft_engine::TransportRequest::MidiMachineControl {
            destination: "Fixture bus".into(),
            device: 19,
            play: false,
        });
        app.handle_transport(0.0);
        assert_eq!(packets.borrow().len(), 1);
        assert!(!app.is_playing());
    }

    #[test]
    fn addressed_mmc_play_and_stop_reach_one_virtual_device_without_moving_the_local_transport() {
        let packets = Rc::new(RefCell::new(Vec::new()));
        let captured = Rc::clone(&packets);
        let services = crate::Services {
            mmc_output_fixture: Some(Box::new(move |port, bytes| {
                captured.borrow_mut().push((port.to_owned(), *bytes));
                Ok(())
            })),
            ..Default::default()
        };
        let mut app = SoundApp::new(crate::Engine::default(), None, services);
        assert!(app.run("transport.mmc_send", json!({"action":"play"})).is_err());
        assert!(app.run("setup.midi_machine_control_output", json!({"destination":"Virtual deck bus","device_id":127})).is_err());
        app.run("setup.midi_machine_control_output", json!({"destination":"Virtual deck bus","device_id":23})).unwrap();
        let project = app.engine.session_arc();

        let mut h =
            Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(|ui, app: &mut SoundApp| show(app, ui), app);
        h.run_steps(2);
        let receiver = |device| {
            let engine = soundcraft_engine::demo::demo_engine();
            let (player, callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
            let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
            let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Virtual deck bus".into()]);
            let port = inputs.feed().ports().assign("Virtual deck bus");
            app.midi_inputs = Some(inputs);
            app.run("setup.midi_machine_control", json!({"source":"Virtual deck bus","device_id":device})).unwrap();
            (app, port, callback)
        };
        let (mut matches, first_port, mut first_callback) = receiver(23);
        let (mut other, second_port, mut second_callback) = receiver(24);
        let mut audio = [0.0; 1_024];
        for (button, opcode, playing) in [("Send MMC Play", 2, true), ("Send MMC Stop", 1, false)] {
            h.get_by_label(button).click();
            h.run_steps(2);
            h.state_mut().handle_transport(0.0);
            let (port, message) = packets.borrow_mut().pop().unwrap();
            assert_eq!(port, "Virtual deck bus");
            assert_eq!(message, [0xF0, 0x7F, 23, 0x06, opcode, 0xF7]);
            for (app, port) in [(&mut matches, first_port), (&mut other, second_port)] {
                app.midi_inputs.as_ref().unwrap().feed().receive(port, &message);
                app.receive_midi_machine_control();
                app.handle_transport(0.0);
            }
            first_callback(&mut audio);
            second_callback(&mut audio);
            assert_eq!(matches.is_playing(), playing);
            assert!(!other.is_playing());
            assert!(!h.state().is_playing());
            assert!(!h.state().engine.transport.recording);
        }
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        assert!(packets.borrow().is_empty());
    }
}
