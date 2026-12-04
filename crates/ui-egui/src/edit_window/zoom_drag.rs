use crate::SoundApp;
use egui::{Context, Key, PointerButton, Pos2, Rect};
use serde_json::json;
use soundcraft_model::ZoomState;
use soundcraft_time::Samples;

#[derive(Debug, Clone)]
pub(super) struct ZoomDrag {
    origin: Pos2,
    anchor: Samples,
    horizontal: bool,
    before: ZoomState,
}

pub(super) fn start(app: &mut SoundApp, origin: Pos2, pointer: Pos2, timeline: Rect) {
    let session = app.engine.session();
    let motion = pointer - origin;
    let drag = ZoomDrag {
        origin,
        anchor: super::sample_at(session, timeline, origin.x),
        horizontal: motion.x.abs() >= motion.y.abs(),
        before: session.edit.zoom.clone(),
    };
    drag.apply(app, pointer, timeline.left());
    app.edit_layout.zoom_drag = Some(drag);
}

pub(super) fn update(app: &mut SoundApp, ctx: &Context) {
    let Some(drag) = app.edit_layout.zoom_drag.take() else { return };
    if ctx.input(|i| !i.focused || i.key_pressed(Key::Escape)) {
        *app.engine.zoom_mut() = drag.before;
        return;
    }
    let pressed = ctx.input(|i| i.pointer.primary_down());
    let pointer = if pressed { ctx.pointer_latest_pos() } else { super::drag::release_pos(ctx, PointerButton::Primary) };
    if let Some(pointer) = pointer {
        drag.apply(app, pointer, app.edit_layout.timeline[0]);
    }
    if pressed {
        app.edit_layout.zoom_drag = Some(drag);
    } else {
        app.edit_layout.zoom_once = false;
    }
}

impl ZoomDrag {
    fn apply(&self, app: &mut SoundApp, pointer: Pos2, left: f32) {
        let motion = pointer - self.origin;
        // Each 120 points of travel doubles or halves the scale, from the original frame.
        if self.horizontal {
            let spp = self.before.samples_per_px * 2.0_f64.powf(-f64::from(motion.x) / 120.0);
            let _ = app.run("view.zoom_set", json!({"samples_per_px": spp, "anchor": self.anchor, "x": self.origin.x - left}));
        } else {
            let waveform = self.before.waveform_zoom * 2.0_f32.powf(-motion.y / 120.0);
            let _ = app.run("view.waveform_zoom", json!({"value": waveform}));
        }
    }
}
