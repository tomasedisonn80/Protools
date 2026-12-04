use crate::instances::create_instance_for;
use crate::strip::PluginSlot;
use soundcraft_dsp::{Plugin, Transport};
use soundcraft_model::{Insert, multi_mono::Settings};
use std::collections::BTreeMap;

pub(crate) struct MonoBank {
    /// The strip's primary plug-in instance processes channel one.
    others: Vec<Box<dyn Plugin>>,
    parameters: Vec<BTreeMap<String, f32>>,
}

impl MonoBank {
    pub(crate) fn new(id: &str, channels: usize, sr: f32, block: usize, offline: bool) -> Option<Self> {
        let others =
            (1..channels).map(|_| create_instance_for(id, None, sr, block, 1, offline).map(|instance| instance.plugin)).collect::<Option<_>>()?;
        Some(Self { others, parameters: vec![BTreeMap::new(); channels] })
    }
}

impl PluginSlot {
    pub(crate) fn retire_into(self, retired: &mut Vec<Box<dyn Plugin>>) {
        retired.push(self.plugin);
        if let Some(mono) = self.mono {
            retired.extend(mono.others);
        }
    }

    pub(crate) fn reset_audio(&mut self) {
        self.plugin.reset();
        if let Some(mono) = &mut self.mono {
            for plugin in &mut mono.others {
                plugin.reset();
            }
        }
    }

    pub(crate) fn set_audio_transport(&mut self, transport: &Transport) {
        self.plugin.set_transport(transport);
        if let Some(mono) = &mut self.mono {
            for plugin in &mut mono.others {
                plugin.set_transport(transport);
            }
        }
    }

    pub(crate) fn process_audio(&mut self, buffers: &mut [Vec<f32>], frames: usize) {
        if let Some(mono) = &mut self.mono {
            for (plugin, buffer) in std::iter::once(&mut self.plugin).chain(mono.others.iter_mut()).zip(buffers) {
                plugin.process(std::slice::from_mut(buffer), frames);
            }
        } else {
            self.plugin.process(buffers, frames);
        }
    }

    pub(crate) fn apply_channel_parameter(&mut self, parameter: &str, value: f32) {
        if let Some(mono) = &mut self.mono {
            let plugins = std::iter::once(&mut self.plugin).chain(mono.others.iter_mut());
            for (plugin, overrides) in plugins.zip(&mono.parameters) {
                if !overrides.contains_key(parameter) {
                    plugin.set_param(parameter, value);
                }
            }
        } else {
            self.plugin.set_param(parameter, value);
        }
    }

    pub(crate) fn sync_mono_settings(&mut self, insert: &Insert, settings: Settings) {
        let Some(mono) = &mut self.mono else { return };
        let info = self.plugin.info();
        let mut next = vec![BTreeMap::new(); mono.parameters.len()];
        for (key, value) in settings.overrides {
            let Some((channel, parameter)) = key.split_once('.') else { continue };
            let Some(index) = channel.parse::<usize>().ok().and_then(|channel| channel.checked_sub(1)) else { continue };
            if let Some(overrides) = next.get_mut(index)
                && let Some(param) = info.param(parameter)
                && value.is_finite()
            {
                let value = value.clamp(f64::from(param.min), f64::from(param.max)) as f32;
                overrides.insert(parameter.to_owned(), param.clamp(value));
            }
        }
        let plugins = std::iter::once(&mut self.plugin).chain(mono.others.iter_mut());
        for ((plugin, previous), upcoming) in plugins.zip(&mono.parameters).zip(&next) {
            for key in previous.keys().filter(|key| !upcoming.contains_key(*key)) {
                if let Some(param) = info.param(key) {
                    let value = insert.params.get(key).copied().unwrap_or(param.default);
                    plugin.set_param(key, value);
                    // Reapply this parameter from its shared automation lane on the next block.
                    if let Some(index) = insert.params.keys().position(|name| name == key)
                        && let Some(applied) = self.applied.get_mut(index)
                    {
                        *applied = f32::NAN;
                    }
                }
            }
            for (key, &value) in upcoming {
                if previous.get(key) != Some(&value) {
                    plugin.set_param(key, value);
                }
            }
        }
        mono.parameters = next;
    }
}
