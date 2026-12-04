use crate::send_automation::SignalAge;
use crate::strip::{BusBuf, DelayLine};
use soundcraft_dsp::plugins::band_splitter;
use soundcraft_dsp::{Plugin, PluginAuxOutput};
use soundcraft_model::{BusId, Session, TrackId, TrackKind, plugin_aux};
use std::collections::HashMap;

/// A named auxiliary plug-in output and the bus width it requires.
pub struct AuxOutputPort {
    pub id: u32,
    pub name: String,
    pub channels: usize,
}

/// Resolve the output ports of the insert or instrument at the given track position.
pub fn plugin_auxiliary_outputs(session: &Session, track: TrackId, slot: Option<usize>) -> Vec<AuxOutputPort> {
    let Some(track) = session.track(track).filter(|track| track.kind != TrackKind::Master) else { return Vec::new() };
    let insert = slot.map_or(track.instrument.as_ref(), |slot| track.mixer.inserts.get(slot).and_then(Option::as_ref));
    let Some(insert) = insert else { return Vec::new() };
    if let Some(slot) = slot
        && insert.plugin == band_splitter::INFO.id
    {
        let channels = crate::insert_processing_width(track, crate::master_path_width(session, track), slot);
        return band_splitter::OUTPUTS.into_iter().map(|(id, name)| AuxOutputPort { id, name: name.to_string(), channels }).collect();
    }
    soundcraft_clap_host::auxiliary_outputs(&insert.plugin)
        .into_iter()
        .map(|port| AuxOutputPort { id: port.id, name: port.name, channels: port.channels as usize })
        .collect()
}

#[derive(Default)]
pub(crate) struct AuxOutputs {
    audio: Vec<PluginAuxOutput>,
    routes: Vec<(BusId, DelayLine)>,
    pub(crate) produced: Option<(SignalAge, usize)>,
}

impl AuxOutputs {
    pub fn configure(&mut self, session: &Session, track: TrackId, slot: Option<usize>, plugin: &str, frames: usize) {
        let desired = plugin_aux::routes(&session.edit)
            .filter(|route| route.track == track && route.slot == slot && route.plugin == plugin)
            .filter_map(|route| {
                let channels = session.bus(route.bus)?.format.channels();
                (channels <= crate::MAX_CHANNELS).then_some((route.port, route.bus, channels))
            })
            .collect::<Vec<_>>();
        let current = self.audio.iter().zip(&self.routes).map(|(output, (bus, _))| (output.port, *bus, output.audio.len()));
        if desired.iter().copied().eq(current) {
            return;
        }
        self.audio.clear();
        self.routes.clear();
        self.produced = None;
        for (port, bus, channels) in desired {
            self.audio.push(PluginAuxOutput { port, audio: vec![vec![0.0; frames]; channels] });
            self.routes.push((bus, DelayLine::default()));
        }
    }

    pub fn reset(&mut self) {
        self.produced = None;
        for (_, delay) in &mut self.routes {
            delay.clear();
        }
    }

    pub fn process(&mut self, plugin: &mut dyn Plugin, signal: &mut [Vec<f32>], frames: usize) {
        if self.audio.is_empty() {
            plugin.process(signal, frames);
        } else {
            for output in &mut self.audio {
                for channel in &mut output.audio {
                    channel.iter_mut().take(frames).for_each(|sample| *sample = 0.0);
                }
            }
            plugin.process_with_aux(signal, frames, &mut self.audio);
        }
    }

    pub fn mix_to_busses(&mut self, busses: &mut HashMap<BusId, BusBuf>, frames: usize, alignment: Option<(usize, usize)>) {
        let Some((age, latency)) = self.produced.take() else { return };
        let pad = alignment.map_or(0, |(end_latency, align)| end_latency.saturating_sub(latency).saturating_add(align));
        for (output, (bus, delay)) in self.audio.iter_mut().zip(&mut self.routes) {
            let Some(bus) = busses.get_mut(bus).filter(|bus| bus.buf.len() == output.audio.len()) else { continue };
            delay.set(pad, output.audio.len());
            delay.process(&mut output.audio, frames);
            for (out, input) in bus.buf.iter_mut().zip(&output.audio) {
                for (out, sample) in out.iter_mut().zip(input).take(frames) {
                    if sample.is_finite() {
                        *out += *sample;
                    }
                }
            }
            bus.age.include(age.delayed(pad));
        }
    }
}
