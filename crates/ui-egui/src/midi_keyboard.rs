use crate::{SoundApp, localization::text};
use egui::{Context, Event, Id, Key, Modifiers, Ui};
use soundcraft_playback::midi::MidiInputs;
use std::collections::BTreeMap;

pub(crate) struct ComputerKeyboard {
    focus: Option<Id>,
    octave: i8,
    velocity: u8,
    /// A key releases the pitch it started, even when the octave has since changed.
    held: BTreeMap<Key, u8>,
}

impl Default for ComputerKeyboard {
    fn default() -> Self {
        Self { focus: None, octave: 3, velocity: 100, held: BTreeMap::new() }
    }
}

impl ComputerKeyboard {
    pub(crate) fn release(&mut self, inputs: Option<&MidiInputs>) {
        let held = std::mem::take(&mut self.held);
        if let Some(inputs) = inputs {
            for pitch in held.into_values() {
                inputs.computer_key(pitch, 0);
            }
        }
    }
}

const KEYS: [Key; 17] =
    [Key::A, Key::W, Key::S, Key::E, Key::D, Key::F, Key::T, Key::G, Key::Y, Key::H, Key::U, Key::J, Key::K, Key::O, Key::L, Key::P, Key::Semicolon];

pub(crate) fn plays(key: Key, modifiers: Modifiers) -> bool {
    modifiers.is_none() && KEYS.contains(&key)
}

pub(crate) fn focused(app: &SoundApp, ctx: &Context) -> bool {
    app.ui.show_midi_keyboard
        && app.computer_keyboard.focus.is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)))
        && ctx.input(|input| {
            input.focused
                && input.viewport().visible().unwrap_or(true)
                && !input.events.iter().any(|event| matches!(event, Event::WindowFocused(false)))
        })
        && !crate::framework::overlay_open(app, ctx)
}

/// Retire the play surface when another widget or window takes focus.
pub(crate) fn release_unfocused(app: &mut SoundApp, ctx: &Context) {
    if !focused(app, ctx) {
        app.computer_keyboard.release(app.midi_inputs.as_ref());
        if let Some(id) = app.computer_keyboard.focus {
            ctx.memory_mut(|memory| memory.surrender_focus(id));
        }
    }
}

pub(crate) fn controls(app: &mut SoundApp, ui: &mut Ui) {
    if let Some(inputs) = &mut app.midi_inputs {
        inputs.open_computer_keyboard();
    }
    let keyboard = &mut app.computer_keyboard;
    ui.horizontal_wrapped(|ui| {
        let play = ui.button(text("Play Computer Keys"));
        keyboard.focus = Some(play.id);
        if play.clicked() {
            play.request_focus();
        }
        let velocity = ui.label(text("Keyboard velocity"));
        ui.add(egui::DragValue::new(&mut keyboard.velocity).range(1..=127)).labelled_by(velocity.id);
        let octave = ui.label(text("Keyboard octave"));
        ui.add(egui::DragValue::new(&mut keyboard.octave).range(-2..=8)).labelled_by(octave.id);
    });
    ui.label(text("Play the white keys with A S D F G H J K L ; and the black keys with W E T Y U O P."));
}

pub(crate) fn handle(app: &mut SoundApp, ctx: &Context) {
    if !focused(app, ctx) {
        return;
    }
    let Some(inputs) = &app.midi_inputs else { return };
    let keyboard = &mut app.computer_keyboard;
    ctx.input(|input| {
        for event in &input.events {
            let Event::Key { key, physical_key, pressed, repeat, modifiers } = *event else { continue };
            let key = physical_key.unwrap_or(key);
            if !pressed {
                if let Some(pitch) = keyboard.held.remove(&key) {
                    inputs.computer_key(pitch, 0);
                }
            } else if key == Key::Escape && modifiers.is_none() {
                keyboard.release(Some(inputs));
                break;
            } else if !repeat
                && modifiers.is_none()
                && !keyboard.held.contains_key(&key)
                && let Some(offset) = KEYS.iter().position(|candidate| *candidate == key)
                && let Ok(pitch @ 0..=127) = u8::try_from((i16::from(keyboard.octave) + 2) * 12 + offset as i16)
                && inputs.computer_key(pitch, keyboard.velocity)
            {
                keyboard.held.insert(key, pitch);
            }
        }
    });
}
