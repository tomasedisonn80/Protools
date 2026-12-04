//! Tiling for the Edit and detached Mix viewports.

use egui::{Context, Rect, Vec2, ViewportCommand, ViewportId, ViewportInfo, pos2, vec2};

#[derive(Clone, Copy)]
pub(crate) enum TileDirection {
    Horizontal,
    Vertical,
}

pub(crate) fn mix_viewport() -> ViewportId {
    ViewportId::from_hash_of("soundcraft.mix")
}

pub(crate) fn apply(ctx: &Context, direction: TileDirection) -> bool {
    if ctx.embed_viewports() {
        return false;
    }
    let ids = [ViewportId::ROOT, mix_viewport()];
    let Some((sizes, bounds)) = ctx.input(|input| {
        let edit = input.raw.viewports.get(&ids[0])?;
        let mix = input.raw.viewports.get(&ids[1])?;
        let sizes = [frame_margin(edit), frame_margin(mix)];
        Some((sizes, edit.outer_rect?.union(mix.outer_rect?)))
    }) else {
        return false;
    };
    let windows = tiles(bounds, sizes, direction);
    for ((id, outer), margin) in ids.into_iter().zip(windows).zip(sizes) {
        ctx.send_viewport_cmd_to(id, ViewportCommand::Fullscreen(false));
        ctx.send_viewport_cmd_to(id, ViewportCommand::Maximized(false));
        ctx.send_viewport_cmd_to(id, ViewportCommand::OuterPosition(outer.min));
        ctx.send_viewport_cmd_to(id, ViewportCommand::InnerSize(outer.size() - margin));
    }
    true
}

fn frame_margin(info: &ViewportInfo) -> Vec2 {
    info.outer_rect.zip(info.inner_rect).map_or(Vec2::ZERO, |(outer, inner)| (outer.size() - inner.size()).max(Vec2::ZERO))
}

fn tiles(area: Rect, frames: [Vec2; 2], direction: TileDirection) -> [Rect; 2] {
    const EDIT_MIN: Vec2 = vec2(960.0, 600.0);
    const MIX_MIN: Vec2 = vec2(480.0, 320.0);
    let edit = EDIT_MIN + frames[0];
    let mix = MIX_MIN + frames[1];
    let start = area.min;
    match direction {
        TileDirection::Horizontal => {
            let w = area.width().max(edit.x + mix.x);
            let h = area.height().max(edit.y.max(mix.y));
            let split = (w * 0.5).clamp(edit.x, (w - mix.x).max(edit.x));
            [Rect::from_min_size(start, vec2(split, h)), Rect::from_min_size(pos2(start.x + split, start.y), vec2(w - split, h))]
        }
        TileDirection::Vertical => {
            let h = area.height().max(edit.y + mix.y);
            let w = area.width().max(edit.x.max(mix.x));
            let split = (h * 0.5).clamp(edit.y, (h - mix.y).max(edit.y));
            [Rect::from_min_size(start, vec2(w, split)), Rect::from_min_size(pos2(start.x, start.y + split), vec2(w, h - split))]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regular_viewports_follow_the_tiling_axis_with_room_for_both_window_frames() {
        let area = Rect::from_min_size(pos2(-470.0, 30.0), vec2(1600.0, 1000.0));
        let frames = [vec2(12.0, 38.0), vec2(8.0, 28.0)];
        let [left, right] = tiles(area, frames, TileDirection::Horizontal);
        let [upper, lower] = tiles(area, frames, TileDirection::Vertical);

        assert_eq!(left.right(), right.left());
        assert_eq!(upper.bottom(), lower.top());
        assert_eq!(left.top(), right.top());
        assert_eq!(upper.left(), lower.left());
        assert_eq!(left.union(right), area);
        assert_eq!(upper.union(lower), area);
        assert!(left.size().x - frames[0].x >= 960.0 && right.size().x - frames[1].x >= 480.0);
        assert!(upper.size().y - frames[0].y >= 600.0 && lower.size().y - frames[1].y >= 320.0);
    }
}
