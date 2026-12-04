//! Clip waveforms, drawn per physical pixel, or as a line through the samples at the sample level.

use crate::SoundApp;
use craft_audio::peaks::Peaks;
use egui::{Color32, Mesh, Painter, Rect, Shape, Stroke, pos2, vec2};
use soundcraft_model::{Clip, Session, SourceAudio, TimelineAxis, TimelineScale, TrackId, track_waveform_scale};
use soundcraft_time::Samples;

/// Where to draw: the painter, the session and the timeline rect that maps samples to x.
#[derive(Clone, Copy)]
pub struct Canvas<'a> {
    pub painter: &'a Painter,
    pub s: &'a Session,
    pub tl: Rect,
}

/// Draw a clip's audio across `body`, one band per channel, `channels` of them at most.
pub fn draw(canvas: Canvas<'_>, clip: &Clip, audio: &SourceAudio, channels: usize, body: Rect, wave: Color32) {
    draw_scaled(canvas, clip, audio, channels, body, wave, Display { zoom: canvas.s.edit.zoom.waveform_zoom, detail: &[] });
}

pub(crate) fn track_zoom(s: &Session, track: TrackId) -> f32 {
    s.edit.zoom.waveform_zoom * track_waveform_scale(&s.edit, track) as f32
}

#[derive(Clone, Copy)]
pub(crate) struct Display<'a> {
    pub zoom: f32,
    pub detail: &'a [Peaks],
}

pub(crate) fn draw_scaled(canvas: Canvas<'_>, clip: &Clip, audio: &SourceAudio, channels: usize, body: Rect, wave: Color32, display: Display<'_>) {
    for (ch, band) in bands(body, channel_count(audio, channels)).enumerate() {
        channel(canvas, clip, audio, ch, band, wave, display);
    }
}

pub(crate) fn channel_count(audio: &SourceAudio, track_channels: usize) -> usize {
    track_channels.min(audio.buffer.channels.len()).max(1)
}

pub(crate) fn bands(body: Rect, n: usize) -> impl Iterator<Item = Rect> {
    let h = body.height() / n as f32;
    (0..n).map(move |k| Rect::from_min_size(pos2(body.min.x, body.min.y + h * k as f32), vec2(body.width(), h)))
}

fn channel(canvas: Canvas<'_>, clip: &Clip, audio: &SourceAudio, ch: usize, band: Rect, wave: Color32, display: Display<'_>) {
    let Canvas { painter, s, tl } = canvas;
    let Display { zoom, detail } = display;
    let Some(samples) = audio.channel(ch) else { return };
    let peaks = detail.get(ch).or_else(|| audio.peaks.get(ch));
    Grid::visible(painter, s, tl, band, |painter, g| {
        let (rectified, power, outlines) = (s.edit.flag("waveform.rectified"), s.edit.flag("waveform.power"), s.edit.flag("waveform.outlines"));
        let origin = clip.start.saturating_sub(clip.source_offset()) as f64;
        let bypassed = soundcraft_model::clip_gain::bypassed(&s.edit, clip.id);
        let gain = |pos: f64| {
            let relative = (pos as Samples).saturating_sub(clip.start).clamp(0, clip.length.max(0));
            soundcraft_model::clip_gain::at(clip, relative, bypassed) * zoom
        };
        if g.step <= 1.0 {
            let first = (g.pos_at(g.vis.min.x) - origin).floor().max(0.0) as usize;
            let last = (g.pos_at(g.vis.max.x) - origin).ceil() as usize;
            let from = first.saturating_sub(1);
            let points = samples.get(from..samples.len().min(last.saturating_add(2))).unwrap_or_default().iter().zip(from..).map(|(&v, i)| {
                let pos = origin + i as f64;
                pos2(g.x_at(pos), g.cy - level(v * gain(pos)) * g.half)
            });
            painter.add(Shape::line(points.collect(), Stroke::new(g.weight, wave)));
            return;
        }
        let (start, overlap) = (g.start() - origin, g.overlap());
        let spans = match peaks {
            Some(peaks) if power => peaks.rms_spans(samples, start, g.step, overlap, g.cols).into_iter().map(|r| r.map(|r| (-r, r))).collect(),
            Some(peaks) => peaks.spans(samples, start, g.step, overlap, g.cols),
            None => (0..g.cols).map(|c| coarse_span(samples, start + g.step * c as f64, start + g.step * (c + 1) as f64 + overlap, power)).collect(),
        };
        let base = g.cy + g.half;
        let ys: Vec<Option<(f32, f32)>> = spans
            .into_iter()
            .enumerate()
            .map(|(c, span)| {
                let (lo, hi) = span?;
                let k = gain((g.k0 + c as f64 + 0.5) * g.step);
                Some(if rectified {
                    (base - level(lo.abs().max(hi.abs()) * k) * g.half * 2.0, base)
                } else {
                    (g.cy - level(hi * k) * g.half, g.cy - level(lo * k) * g.half)
                })
            })
            .collect();
        g.paint(painter, &ys, wave, outlines, rectified);
    });
}

/// Draw a take while it records across `body`, one band per channel: `blocks` holds each channel's
/// (min, max) per block of input frames, the blocks `block_len` timeline samples long from
/// timeline position `origin`.
pub fn draw_live(canvas: Canvas<'_>, origin: f64, block_len: f64, blocks: &[Vec<(f32, f32)>], body: Rect, wave: Color32) {
    draw_live_scaled(canvas, origin, block_len, blocks, body, wave, canvas.s.edit.zoom.waveform_zoom);
}

pub(crate) fn draw_live_scaled(canvas: Canvas<'_>, origin: f64, block_len: f64, blocks: &[Vec<(f32, f32)>], body: Rect, wave: Color32, zoom: f32) {
    let Canvas { painter, s, tl } = canvas;
    for (blocks, band) in blocks.iter().zip(bands(body, blocks.len())) {
        Grid::visible(painter, s, tl, band, |painter, g| {
            let ys: Vec<Option<(f32, f32)>> = (0..g.cols)
                .map(|c| {
                    let a = g.start() + c as f64 * g.step - origin;
                    let (i, j) = ((a / block_len).floor().max(0.0) as usize, ((a + g.step + g.overlap()) / block_len).ceil().max(0.0) as usize);
                    let (lo, hi) =
                        blocks.get(i..j.min(blocks.len()))?.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), b| (lo.min(b.0), hi.max(b.1)));
                    (lo <= hi).then(|| (g.cy - level(hi * zoom) * g.half, g.cy - level(lo * zoom) * g.half))
                })
                .collect();
            g.paint(painter, &ys, wave, false, false);
        });
    }
}

/// A bounded preview of a visible span while its exact overview is being built.
pub(crate) fn coarse_span(samples: &[f32], start: f64, end: f64, power: bool) -> Option<(f32, f32)> {
    const PROBES: usize = 8;
    let last = samples.len().checked_sub(1)? as f64;
    if end < 0.0 || start > last {
        return None;
    }
    let (from, to) = (start.max(0.0).floor() as usize, end.min(last).ceil() as usize);
    let count = (to - from + 1).min(PROBES);
    let (mut low, mut high, mut squares) = (f32::INFINITY, f32::NEG_INFINITY, 0.0_f64);
    for probe in 0..count {
        let i = from + (to - from) * probe / count.saturating_sub(1).max(1);
        let sample = samples[i];
        if sample.is_finite() {
            low = low.min(sample);
            high = high.max(sample);
            squares += f64::from(sample) * f64::from(sample);
        }
    }
    if power {
        let rms = (squares / count as f64).sqrt() as f32;
        Some((-rms, rms))
    } else if low <= high {
        Some((low, high))
    } else {
        Some((0.0, 0.0))
    }
}

pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    use std::sync::mpsc::{TryRecvError, sync_channel};

    if let Some(receiver) = &app.waveform_worker {
        match receiver.try_recv() {
            Ok(Some(detail)) => app.engine.install_session_waveform(detail),
            Err(TryRecvError::Empty) => return,
            Ok(None) | Err(TryRecvError::Disconnected) => {}
        }
        app.waveform_worker = None;
    }
    if let Some(job) = app.engine.next_session_waveform() {
        let (tx, rx) = sync_channel(1);
        let repaint = ctx.clone();
        let fallback = job.clone();
        match std::thread::Builder::new().name("session-waveform".into()).spawn(move || {
            let _ = tx.send(job.build());
            repaint.request_repaint();
        }) {
            Ok(_) => app.waveform_worker = Some(rx),
            Err(error) => {
                log::warn!("Could not start the session waveform worker: {error}");
                if let Some(detail) = fallback.build() {
                    app.engine.install_session_waveform(detail);
                }
                ctx.request_repaint();
            }
        }
    }
}

fn level(v: f32) -> f32 {
    if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 }
}

/// One column per physical pixel across the visible part of a channel's band, each summing up a
/// one-point window of timeline samples anchored to absolute positions, so scrolling doesn't
/// change what a column shows.
struct Grid {
    vis: Rect,
    tl_x: f32,
    scroll: f64,
    /// Timeline samples per point, and per column.
    spp: f64,
    step: f64,
    px: f32,
    /// A one-point line, in whole physical pixels.
    weight: f32,
    cy: f32,
    half: f32,
    /// The first column's physical pixel and absolute window index, and the column count.
    p0: f32,
    k0: f64,
    cols: usize,
}

impl Grid {
    /// Musical projection is affine between tempo changes. Keep the existing waveform sampling
    /// for each visible interval, clipped at the exact timeline position of every tempo change.
    fn visible(painter: &Painter, s: &Session, tl: Rect, band: Rect, mut draw: impl FnMut(&Painter, Grid)) {
        let zoom = s.edit.zoom;
        let spp = zoom.samples_per_px.max(0.01);
        if TimelineScale::for_session(s) == TimelineScale::Samples {
            if let Some(grid) = Self::new(painter, band, tl.min.x, zoom.scroll as f64, spp) {
                draw(painter, grid);
            }
            return;
        }

        use crate::edit_window::{sample_at, x_of};
        let vis = painter.clip_rect().intersect(band);
        if !vis.is_positive() {
            return;
        }
        let first_tick = s.tempo.samples_to_ticks_f(sample_at(s, tl, vis.left()), s.sample_rate);
        let axis = TimelineAxis::new(s);
        let events = s.tempo.tempos();
        let index = events.partition_point(|event| event.tick as f64 <= first_tick);
        let mut current = events.get(index.saturating_sub(1)).copied().unwrap_or(soundcraft_time::TempoEvent { tick: 0, bpm: 120.0 });
        let mut clip_left = vis.left();
        for next in events[index..].iter().map(Some).chain(std::iter::once(None)) {
            let right = next.map_or(vis.right(), |event| x_of(s, tl, s.tempo.tick_to_samples(event.tick, s.sample_rate)));
            if right > clip_left {
                // Anchor close to the painted pixels to retain precision far into a session.
                let at = sample_at(s, tl, clip_left);
                let x = x_of(s, tl, at);
                let local = axis.local_samples_per_px(spp, current.bpm);
                let segment = painter.with_clip_rect(vis.with_min_x(clip_left).with_max_x(right.min(vis.right())));
                if let Some(grid) = Self::new(&segment, band, x, at as f64, local) {
                    draw(&segment, grid);
                }
            }
            if right >= vis.right() {
                break;
            }
            if let Some(next) = next {
                current = *next;
                clip_left = clip_left.max(right);
            }
        }
    }

    fn new(painter: &Painter, band: Rect, tl_x: f32, scroll: f64, spp: f64) -> Option<Grid> {
        let vis = painter.clip_rect().intersect(band);
        if !vis.is_positive() {
            return None;
        }
        let ppp = painter.pixels_per_point();
        let px = 1.0 / ppp;
        let weight = ppp.round().max(1.0) * px;
        let step = spp * f64::from(px);
        let p0 = (vis.min.x * ppp).floor();
        let k0 = ((scroll + f64::from((p0 + 0.5) * px - tl_x) * spp) / step).floor();
        let cy = ((band.center().y - weight * 0.5) * ppp).round() * px + weight * 0.5;
        let cols = ((vis.max.x * ppp).ceil() - p0).max(0.0) as usize;
        Some(Grid { vis, tl_x, scroll, spp, step, px, weight, cy, half: band.height() * 0.46, p0, k0, cols })
    }

    fn pos_at(&self, x: f32) -> f64 {
        self.scroll + f64::from(x - self.tl_x) * self.spp
    }

    fn x_at(&self, pos: f64) -> f32 {
        self.tl_x + ((pos - self.scroll) / self.spp) as f32
    }

    /// How far each column's window reaches into its neighbours': a column is `step` apart but sums
    /// up a whole point.
    fn overlap(&self) -> f64 {
        (self.spp - self.step).max(0.0)
    }

    /// The timeline position where the first column's window starts.
    fn start(&self) -> f64 {
        self.k0 * self.step - self.overlap() * 0.5
    }

    /// Fill the columns' (top, bottom) spans; with `outlines`, edge them in `wave` around a lighter
    /// fill, along the top only when `rectified`.
    fn paint(&self, painter: &Painter, ys: &[Option<(f32, f32)>], wave: Color32, outlines: bool, rectified: bool) {
        let mut mesh = Mesh::default();
        self.strip(&mut mesh, ys, if outlines { wave.gamma_multiply(0.55) } else { wave });
        let edges: &[fn((f32, f32)) -> f32] = match (outlines, rectified) {
            (false, _) => &[],
            (true, true) => &[|y| y.0],
            (true, false) => &[|y| y.0, |y| y.1],
        };
        for edge in edges {
            let line: Vec<Option<(f32, f32)>> = ys
                .iter()
                .enumerate()
                .map(|(c, y)| {
                    let y = edge((*y)?);
                    let near = |i: Option<usize>| i.and_then(|i| ys.get(i).copied().flatten()).map_or(y, |n| (edge(n) + y) * 0.5);
                    let (a, b) = (near(c.checked_sub(1)), near(Some(c + 1)));
                    Some((y.min(a).min(b) - self.weight * 0.5, y.max(a).max(b) + self.weight * 0.5))
                })
                .collect();
            self.strip(&mut mesh, &line, wave);
        }
        painter.add(Shape::mesh(mesh));
    }

    /// Fill each column's (top, bottom) span, at least `weight` tall, joined to its neighbours in
    /// one triangle strip and anti-aliased at both ends. Runs of equal spans share vertices.
    fn strip(&self, mesh: &mut Mesh, spans: &[Option<(f32, f32)>], color: Color32) {
        let half = self.px * 0.5;
        let thick = |(top, bot): (f32, f32)| {
            if bot - top < self.weight { ((top + bot - self.weight) * 0.5, (top + bot + self.weight) * 0.5) } else { (top, bot) }
        };
        let push = |mesh: &mut Mesh, prev: &mut Option<u32>, x: f32, (top, bot): (f32, f32)| {
            let i = mesh.vertices.len() as u32;
            mesh.colored_vertex(pos2(x, top - half), Color32::TRANSPARENT);
            mesh.colored_vertex(pos2(x, top + half), color);
            mesh.colored_vertex(pos2(x, bot - half), color);
            mesh.colored_vertex(pos2(x, bot + half), Color32::TRANSPARENT);
            if let Some(j) = *prev {
                for k in 0..3 {
                    mesh.add_triangle(j + k, j + k + 1, i + k);
                    mesh.add_triangle(j + k + 1, i + k + 1, i + k);
                }
            }
            *prev = Some(i);
        };
        let at = |c: Option<usize>| c.and_then(|c| spans.get(c).copied().flatten()).map(thick);
        let mut prev = None;
        for c in 0..spans.len() {
            let Some(span) = at(Some(c)) else {
                prev = None;
                continue;
            };
            let x = (self.p0 + c as f32 + 0.5) * self.px;
            let (before, after) = (at(c.checked_sub(1)), at(Some(c + 1)));
            if before.is_none() {
                push(mesh, &mut prev, x - half, span);
            }
            if before != Some(span) || after != Some(span) {
                push(mesh, &mut prev, x, span);
            }
            if after.is_none() {
                push(mesh, &mut prev, x + half, span);
            }
        }
    }
}
