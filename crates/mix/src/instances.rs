use super::strip::StripWidths;
use super::{Plugin, Session, SourceAudio, Track, TrackId, main_channels};
use soundcraft_dsp::plugins::convolution::{self, ConvolutionReverb};
use soundcraft_model::{Insert, freeze::FreezeCache};
use std::sync::Arc;

/// Slot index used for a track's instrument plugin in [`InstanceSpec`] and [`PreparedInstance`]
/// (insert slots use their index).
pub const INSTRUMENT_SLOT: usize = usize::MAX;

/// Hosted third-party plugin ids (CLAP or VST3): created off the audio thread in realtime use.
pub fn is_third_party(id: &str) -> bool {
    id.starts_with(soundcraft_clap_host::ID_PREFIX)
        || id.starts_with(soundcraft_vst3_host::ID_PREFIX)
        || id.starts_with(soundcraft_au_host::ID_PREFIX)
}

/// A plugin slot, channel count and saved state for preparation outside the audio callback.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceSpec {
    pub track: TrackId,
    /// Insert slot index, or [`INSTRUMENT_SLOT`].
    pub slot: usize,
    pub id: String,
    /// Channel count the instance is prepared for.
    pub ch: usize,
    /// Decoded [`Insert::state`](soundcraft_model::Insert::state).
    pub state: Option<Vec<u8>>,
}

/// A plugin instance created and prepared off the audio thread, handed to [`MixEngine::adopt`].
pub struct PreparedInstance {
    pub track: TrackId,
    pub slot: usize,
    pub id: String,
    pub ch: usize,
    pub plugin: Box<dyn Plugin>,
}

pub(crate) fn frozen_input<'a>(s: &'a Session, track: &Track, widths: &StripWidths) -> Option<(FreezeCache, &'a Arc<SourceAudio>)> {
    let cache = soundcraft_model::freeze::cache(s, track)?;
    let source = s.pool.get(cache.source)?;
    (source.buffer.channels.len() == widths.through(cache.through) && source.buffer.sample_rate == s.sample_rate.hz()).then_some((cache, source))
}

/// Every plugin slot that requires off-thread preparation, with the channel count
/// [`MixEngine::sync`] prepares it for. Inactive and master tracks are included (they have strips).
pub fn instance_specs(s: &Session) -> Vec<InstanceSpec> {
    let main_ch = main_channels(s);
    let mut out = Vec::new();
    for t in &s.tracks {
        let widths = StripWidths::new(t, main_ch);
        let frozen = frozen_input(s, t, &widths);
        for (i, ins) in t.mixer.inserts.iter().enumerate() {
            if let Some(ins) = ins
                && ins.active
                && !frozen.is_some_and(|(cache, _)| cache.covers(i))
                && prepare_off_thread(&ins.plugin)
            {
                out.push(InstanceSpec { track: t.id, slot: i, id: ins.plugin.clone(), ch: widths.through(i), state: ins.state_bytes() });
            }
        }
        if frozen.is_none()
            && let Some(ins) = &t.instrument
            && is_third_party(&ins.plugin)
        {
            out.push(InstanceSpec { track: t.id, slot: INSTRUMENT_SLOT, id: ins.plugin.clone(), ch: widths.input.max(2), state: ins.state_bytes() });
        }
    }
    out
}

/// A plugin made by [`create_instance`].
pub struct NewInstance {
    pub plugin: Box<dyn Plugin>,
    /// The plugin refused the stored state and starts from its defaults.
    pub refused_state: bool,
}

/// Creates a plugin (built-in or hosted), restores `state` (if any) and prepares it. Expensive
/// for third-party plugins: in realtime use, call it on the control thread.
pub fn create_instance(id: &str, state: Option<&[u8]>, sample_rate: f32, max_block: usize, ch: usize) -> Option<NewInstance> {
    create_instance_for(id, state, sample_rate, max_block, ch, false)
}

/// [`create_instance`] for an engine that renders offline (`offline`) or in realtime: the plugin
/// is told which before it is prepared ([`Plugin::set_offline`]).
pub(crate) fn create_instance_for(
    id: &str,
    state: Option<&[u8]>,
    sample_rate: f32,
    max_block: usize,
    ch: usize,
    offline: bool,
) -> Option<NewInstance> {
    let plugin = create_plugin(id)?;
    Some(prepare_instance(plugin, state, sample_rate, max_block, ch, offline))
}

fn prepare_instance(mut plugin: Box<dyn Plugin>, state: Option<&[u8]>, sample_rate: f32, max_block: usize, ch: usize, offline: bool) -> NewInstance {
    if offline {
        plugin.set_offline(true);
    }
    let refused_state = state.is_some_and(|st| !plugin.load_state(st));
    if refused_state {
        log::warn!("{}: the plugin did not accept its stored state", plugin.info().id);
    }
    plugin.prepare(sample_rate, max_block, ch);
    NewInstance { plugin, refused_state }
}

pub(crate) fn prepare_off_thread(id: &str) -> bool {
    id == convolution::ID || is_third_party(id)
}

pub(crate) fn insert_media<'s>(s: &'s Session, insert: &Insert) -> Option<&'s Arc<SourceAudio>> {
    if insert.plugin != convolution::ID && soundcraft_clap_host::parse_id(&insert.plugin).is_none() {
        return None;
    }
    s.pool.get(insert.sample?)
}

impl InstanceSpec {
    fn media<'s>(&self, s: &'s Session) -> Option<&'s Arc<SourceAudio>> {
        let track = s.track(self.track)?;
        let insert = if self.slot == INSTRUMENT_SLOT { track.instrument.as_ref() } else { track.mixer.inserts.get(self.slot)?.as_ref() }?;
        insert_media(s, insert)
    }

    /// Identity of the decoded media. A relink or new session can replace audio under the same source id.
    pub fn media_key(&self, s: &Session) -> Option<usize> {
        self.media(s).map(|audio| Arc::as_ptr(audio) as usize)
    }

    /// Prepares the instance with its decoded session media, using the control thread.
    pub fn create(&self, s: &Session, sample_rate: f32, max_block: usize) -> Option<NewInstance> {
        if self.id == convolution::ID {
            return Some(create_convolution(self.media(s), sample_rate, max_block, self.ch, false));
        }
        let mut instance = create_instance(&self.id, self.state.as_deref(), sample_rate, max_block, self.ch)?;
        if self.slot == INSTRUMENT_SLOT {
            prepare_sample(&mut instance, self.media(s))?;
        }
        Some(instance)
    }
}

pub(crate) fn prepare_sample(instance: &mut NewInstance, audio: Option<&Arc<SourceAudio>>) -> Option<()> {
    if let Some(audio) = audio {
        let sample = Arc::new(super::midi::PoolSample(Arc::clone(audio))) as Arc<dyn soundcraft_dsp::SampleSource>;
        if !instance.plugin.set_sample(Some(sample)) {
            return None;
        }
    }
    Some(())
}

pub(crate) fn create_convolution(audio: Option<&Arc<SourceAudio>>, rate: f32, block: usize, ch: usize, offline: bool) -> NewInstance {
    let source = audio.map(|audio| Arc::new(super::midi::PoolSample(Arc::clone(audio))) as Arc<dyn soundcraft_dsp::SampleSource>);
    prepare_instance(Box::new(ConvolutionReverb::new(source)), None, rate, block, ch, offline)
}

/// How often a strip's plugins were taken out of the signal path for putting out NaN or infinity.
/// Each stays out until the engine is next reset (playback starts or stops).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PluginFailures {
    /// It only grows.
    pub count: u32,
    /// The slot of the latest: an insert index or [`INSTRUMENT_SLOT`].
    pub last: usize,
}

impl PluginFailures {
    pub(crate) fn record(&mut self, slot: usize) {
        self.count = self.count.wrapping_add(1);
        self.last = slot;
    }
}

/// A built-in plugin, else a hosted CLAP plugin (`clap:<id>`).
fn create_plugin(id: &str) -> Option<Box<dyn Plugin>> {
    // Tests never load real plug-ins; adopt a fake instead. Scanning the machine's plug-in folders
    // loads every installed plug-in in-process, and some never unload, so a test that reached the
    // real hosts would hang on a developer machine (CI has none installed).
    #[cfg(test)]
    if is_third_party(id) {
        return None;
    }
    soundcraft_dsp::create(id)
        .or_else(|| soundcraft_clap_host::create(id))
        .or_else(|| soundcraft_vst3_host::create(id))
        .or_else(|| soundcraft_au_host::create(id))
}
