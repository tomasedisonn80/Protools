//! Pack independent latency-compensated mixes as discrete channels in one BWF.
use super::{BOUNCE_BLOCK_FRAMES, BounceSpan, EngineError, Range, Result, Session};
use serde::Serialize;
use soundcraft_mix::{RangeRender, source_channels};
use soundcraft_model::BusId;
use std::fmt::Write;

const DESCRIPTION_PREFIX: &str = "SoundCraft stems v1 ";
const MAX_CHANNELS: u16 = 32;

pub(crate) struct PackedLayout {
    routes: Vec<(Option<BusId>, u16)>,
    pub channels: u16,
    pub description: String,
}

impl PackedLayout {
    pub fn new(session: &Session, sources: impl IntoIterator<Item = (Option<BusId>, String)>) -> Result<Self> {
        #[derive(Serialize)]
        struct Label {
            name: String,
            first: u16,
            channels: u16,
        }
        let mut routes = Vec::new();
        let mut labels = Vec::new();
        let mut channels = 0u16;
        for (route, name) in sources {
            let width = u16::try_from(source_channels(session, route)).unwrap_or(u16::MAX);
            let first = channels + 1;
            channels = channels
                .checked_add(width)
                .filter(|count| width > 0 && *count <= MAX_CHANNELS)
                .ok_or_else(|| bad("packed stem delivery supports at most 32 channels"))?;
            routes.push((route, width));
            labels.push(Label { name, first, channels: width });
        }
        if routes.len() < 2 {
            return Err(bad("choose at least two named mix sources to pack the stems"));
        }
        let labels = serde_json::to_string(&labels).map_err(|err| bad(err.to_string()))?;
        let mut description = DESCRIPTION_PREFIX.to_owned();
        for ch in labels.chars() {
            if ch.is_ascii() {
                description.push(ch);
            } else {
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    write!(description, "\\u{unit:04x}").map_err(|err| bad(err.to_string()))?;
                }
            }
        }
        if description.len() > 256 {
            return Err(bad("stem labels exceed the Broadcast Wave description limit; choose shorter names"));
        }
        Ok(Self { routes, channels, description })
    }

    pub(super) fn renderer(&self, session: &Session, span: BounceSpan) -> PackedRenderer {
        let stems = self.routes.iter().map(|&(route, width)| Stem::new(session, span.audio, route, width)).collect();
        PackedRenderer { stems, remaining: span.audio.len() as usize }
    }
}

pub(super) struct PackedRenderer {
    stems: Vec<Stem>,
    remaining: usize,
}

impl PackedRenderer {
    pub(super) fn next(&mut self, session: &Session, block: &mut [Vec<f32>], gain: f32) -> Result<Option<usize>> {
        let frames = self.remaining.min(BOUNCE_BLOCK_FRAMES);
        if frames == 0 {
            return Ok(None);
        }
        let mut channels = block;
        for stem in &mut self.stems {
            let (output, rest) = channels.split_at_mut(stem.pending.len());
            stem.take(session, output, frames, gain)?;
            channels = rest;
        }
        self.remaining -= frames;
        Ok(Some(frames))
    }
}

struct Stem {
    render: RangeRender,
    pending: Vec<Vec<f32>>,
    at: usize,
}

impl Stem {
    fn new(session: &Session, range: Range, route: Option<BusId>, width: u16) -> Self {
        Self { render: RangeRender::new(session, route, range, BOUNCE_BLOCK_FRAMES), pending: vec![Vec::new(); usize::from(width)], at: 0 }
    }

    /// Each source drops its own render latency. Keep the unused tail of its current block so all
    /// sources write exactly the same timeline frames even when their block boundaries differ.
    fn take(&mut self, session: &Session, output: &mut [Vec<f32>], frames: usize, gain: f32) -> Result<()> {
        output.iter_mut().for_each(Vec::clear);
        let mut copied = 0;
        while copied < frames {
            let ready = self.pending[0].len() - self.at;
            if ready == 0 {
                let (block, count) =
                    self.render.next_block(session).ok_or_else(|| EngineError::Io("A packed stem ended before the shared bounce range".into()))?;
                for (cached, source) in self.pending.iter_mut().zip(block) {
                    cached.clear();
                    cached.extend_from_slice(&source[..count]);
                }
                self.at = 0;
                continue;
            }
            let take = ready.min(frames - copied);
            for (dest, cached) in output.iter_mut().zip(&self.pending) {
                dest.extend(cached[self.at..self.at + take].iter().map(|value| *value * gain));
            }
            self.at += take;
            copied += take;
        }
        Ok(())
    }
}

fn bad(message: impl Into<String>) -> EngineError {
    EngineError::BadParams("file.bounce_mix".into(), message.into())
}
