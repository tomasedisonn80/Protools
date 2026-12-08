//! Settings for a named mix delivery saved in the session. The destination and edit selection
//! always come from the current bounce, so recalling a recipe cannot redirect an output file.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{BusId, MAX_NAME_CHARS, Session};
use soundcraft_time::SampleRate;

use super::bounce_sources::{NamedBounceSource, supports_companion_mp3, usable_bounce_source_names};
use super::{CommandSpec, always, bad, bool_or, str_param};
use crate::{Engine, Result, cmd};

const PREFIX: &str = "bounce.preset=";
const SAVE: &str = "session.bounce_preset_save";
const RECALL: &str = "session.bounce_preset_recall";

/// Rate selection for a standalone lossy bounce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum LossyBounceRate {
    #[default]
    Default,
    Constant {
        kbps: u32,
    },
    Quality {
        percent: u8,
    },
}

pub type AacBounceRate = LossyBounceRate;
pub type Mp3BounceRate = LossyBounceRate;

impl LossyBounceRate {
    fn is_default(&self) -> bool {
        *self == Self::Default
    }

    pub(super) fn options(self, command: &str, format: craft_audio::EncodeFormat) -> Result<Option<craft_audio::RateControl>> {
        use craft_audio::RateControl;
        if self.is_default() {
            return Ok(None);
        }
        if format != craft_audio::EncodeFormat::Aac {
            return Err(bad(command, "AAC rate control requires AAC (M4A) output"));
        }
        match self {
            Self::Constant { kbps } => {
                let bps = kbps.checked_mul(1000).filter(|bps| *bps > 0).ok_or_else(|| bad(command, "invalid AAC bitrate in kbit/s"))?;
                Ok(Some(RateControl::Bitrate(bps)))
            }
            Self::Quality { percent } if percent <= 100 => Ok(Some(RateControl::Quality(f32::from(percent) / 100.0))),
            _ => Err(bad(command, "AAC quality must be between 0 and 100")),
        }
    }
    /// The configured constant bitrate at this MP3 sample rate, in kbit/s.
    pub fn mp3_kbps(self, sample_rate: u32) -> Option<u32> {
        let rates = craft_audio::mp3::bitrates(sample_rate);
        match self {
            Self::Constant { kbps } => rates.contains(&kbps).then_some(kbps),
            Self::Quality { percent } if percent <= 100 => {
                let index = (rates.len().saturating_sub(1) * usize::from(percent) + 50) / 100;
                rates.get(index).copied()
            }
            _ => None,
        }
    }

    pub(super) fn mp3_options(self, command: &str, format: craft_audio::EncodeFormat, sample_rate: u32) -> Result<Option<craft_audio::RateControl>> {
        if self.is_default() {
            return Ok(None);
        }
        if format != craft_audio::EncodeFormat::Mp3 {
            return Err(bad(command, "MP3 rate control requires MP3 output"));
        }
        let kbps = self
            .mp3_kbps(sample_rate)
            .ok_or_else(|| bad(command, "choose a bitrate compatible with the MP3 sample rate and a quality from 0 to 100"))?;
        Ok(Some(craft_audio::RateControl::Bitrate(kbps * 1000)))
    }
}

/// The authored settings of a Bounce Mix dialog, independent of its path.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BouncePreset {
    pub format: String,
    #[serde(skip_serializing_if = "AacBounceRate::is_default")]
    pub aac_rate: AacBounceRate,
    #[serde(skip_serializing_if = "Mp3BounceRate::is_default")]
    pub mp3_rate: Mp3BounceRate,
    pub source: Option<BusId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<NamedBounceSource>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub interleave_stems: bool,
    pub bit_depth: String,
    pub sample_rate: Option<u32>,
    pub sum_mono: bool,
    pub pad_to_frame: bool,
    pub import_back: bool,
    pub normalize: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub realtime: bool,
    pub dither: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub companion_mp3: bool,
}

impl Default for BouncePreset {
    fn default() -> Self {
        Self {
            format: "wav".into(),
            aac_rate: AacBounceRate::default(),
            mp3_rate: Mp3BounceRate::default(),
            source: None,
            sources: Vec::new(),
            interleave_stems: false,
            bit_depth: "24".into(),
            sample_rate: None,
            sum_mono: false,
            pad_to_frame: false,
            import_back: false,
            normalize: false,
            realtime: false,
            dither: false,
            companion_mp3: false,
        }
    }
}

impl BouncePreset {
    pub fn params(&self) -> Value {
        let mut params = json!({"format": self.format, "bit_depth": self.bit_depth, "normalize": self.normalize, "dither": self.dither && self.bit_depth != "32f", "pad_to_frame": self.pad_to_frame, "import_back": self.import_back});
        if self.realtime {
            params["realtime"] = json!(true);
        }
        if !self.aac_rate.is_default() {
            params["aac_rate"] = json!(self.aac_rate);
        }
        if !self.mp3_rate.is_default() {
            params["mp3_rate"] = json!(self.mp3_rate);
        }
        if self.interleave_stems {
            params["interleave_stems"] = json!(true);
        }
        if !self.sources.is_empty() {
            params["sources"] = json!(self.sources);
        } else if let Some(bus) = self.source {
            params["source"] = json!(bus.0);
        }
        if let Some(rate) = self.sample_rate {
            params["sample_rate"] = json!(rate);
        }
        if self.sum_mono {
            params["fold_down"] = json!("mono");
        }
        if self.companion_mp3 {
            params["companion_mp3"] = json!(true);
        }
        params
    }
}

#[derive(Deserialize, Serialize)]
struct SavedPreset {
    name: String,
    settings: BouncePreset,
}

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "session.bounce_preset_save",
            "Save Bounce Preset",
            [],
            None,
            "{name, settings: {format?, aac_rate?: {mode: default|constant|quality, kbps? | percent?}, mp3_rate?: same shape (CBR or quality preset), source?: bus ID, sources?: [{name, source: bus ID|null for main}], interleave_stems?: false, bit_depth?: 16|24|32f (string), sample_rate?, sum_mono?, pad_to_frame?, import_back?, normalize?, realtime?, dither?, companion_mp3?}, replace?: false}",
            always,
            save
        ),
        cmd!(query "session.bounce_presets", "List Bounce Presets", [], None, "{}", always, |e, _| Ok(json!({"names": bounce_preset_names(e.session())}))),
        cmd!(query "session.bounce_preset_recall", "Recall Bounce Preset", [], None, "{name} — returns the settings without setting a destination", always, recall),
    ]
}

fn stored(session: &Session) -> impl Iterator<Item = (&String, SavedPreset)> {
    session
        .edit
        .flags
        .range(PREFIX.to_owned()..)
        .map_while(|flag| Some((flag, flag.strip_prefix(PREFIX)?)))
        .filter_map(|(flag, text)| serde_json::from_str(text).ok().map(|preset| (flag, preset)))
}

pub fn bounce_preset_names(session: &Session) -> Vec<String> {
    let mut names: Vec<_> = stored(session).map(|(_, preset)| preset.name).collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn name<'a>(command: &str, params: &'a Value) -> Result<&'a str> {
    str_param(params, "name")
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS && !name.chars().any(char::is_control))
        .ok_or_else(|| bad(command, "choose a valid bounce preset name"))
}

fn save(engine: &mut Engine, params: &Value) -> Result<Value> {
    let name = name(SAVE, params)?;
    let settings = params.get("settings").ok_or_else(|| bad(SAVE, "`settings` is required"))?;
    let mut settings: BouncePreset = serde_json::from_value(settings.clone()).map_err(|err| bad(SAVE, err.to_string()))?;
    let format = craft_audio::encode_format_for(&settings.format)
        .filter(|format| format.is_built())
        .ok_or_else(|| bad(SAVE, "unknown or unsupported bounce format"))?;
    settings.format = format.extension().into();
    settings.aac_rate.options(SAVE, format)?;
    if settings.companion_mp3 && !supports_companion_mp3(format) {
        return Err(bad(SAVE, "a companion MP3 needs a supported lossless output format"));
    }
    if !matches!(settings.bit_depth.as_str(), "16" | "24" | "32f") {
        return Err(bad(SAVE, "`bit_depth` must be 16, 24 or 32f"));
    }
    let session = engine.session();
    let hz = settings.sample_rate.unwrap_or(session.sample_rate.hz());
    if SampleRate::new(hz).is_err() || format.sample_rates().is_some_and(|rates| !rates.contains(&hz)) {
        return Err(bad(SAVE, "choose a sample rate supported by this format"));
    }
    settings.mp3_rate.mp3_options(SAVE, format, hz)?;
    if !usable_bounce_source_names(&settings.sources) {
        return Err(bad(SAVE, "choose distinct, nonempty bounce source names"));
    }
    let missing_bus = |source| session.bus(source).is_none();
    if (settings.sources.is_empty() && settings.source.is_some_and(missing_bus))
        || settings.sources.iter().filter_map(|source| source.source).any(missing_bus)
    {
        return Err(bad(SAVE, "the bounce source is unavailable"));
    }
    if settings.realtime && (cfg!(target_arch = "wasm32") || settings.normalize || settings.interleave_stems) {
        return Err(bad(SAVE, "real-time bounce requires a desktop single-pass render without packed stems"));
    }
    if settings.interleave_stems {
        if format != craft_audio::EncodeFormat::Wav || settings.sum_mono || settings.companion_mp3 {
            return Err(bad(SAVE, "packed stems require WAV, original channel widths, and no companion MP3"));
        }
        crate::io::PackedLayout::new(session, settings.sources.iter().map(|source| (source.source, source.name.clone())))?;
    }
    let previous = stored(session).find_map(|(flag, preset)| (preset.name == name).then(|| flag.clone()));
    if previous.is_some() && !bool_or(params, "replace", false) {
        return Err(bad(SAVE, "this preset already exists: pass `replace: true` to update it"));
    }
    let preset = SavedPreset { name: name.into(), settings };
    let encoded = serde_json::to_string(&preset).map_err(|err| bad(SAVE, err.to_string()))?;
    let flags = &mut engine.session_mut().edit.flags;
    if let Some(previous) = previous {
        flags.remove(&previous);
    }
    flags.insert(format!("{PREFIX}{encoded}"));
    Ok(json!({"name": name, "settings": preset.settings}))
}

fn recall(engine: &mut Engine, params: &Value) -> Result<Value> {
    let name = name(RECALL, params)?;
    Ok(json!({"name": name, "settings": find(engine.session(), RECALL, name)?}))
}

fn find(session: &Session, command: &str, name: &str) -> Result<BouncePreset> {
    stored(session)
        .find_map(|(_, preset)| (preset.name == name).then_some(preset.settings))
        .ok_or_else(|| bad(command, format!("unknown bounce preset `{name}`")))
}

pub(super) fn bounce_params(session: &Session, overrides: &Value) -> Result<Option<Value>> {
    let Some(preset) = overrides.get("preset") else { return Ok(None) };
    const BOUNCE: &str = "file.bounce_mix";
    let name = preset.as_str().map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(BOUNCE, "`preset` must be a preset name"))?;
    let settings = find(session, BOUNCE, name)?.params();
    let mut output = settings.as_object().cloned().unwrap_or_default();
    if let Some(overrides) = overrides.as_object() {
        if overrides.contains_key("source") && !overrides.contains_key("sources") {
            output.remove("sources");
            output.remove("interleave_stems");
        }
        if let Some(format) = overrides.get("format").and_then(Value::as_str).and_then(craft_audio::encode_format_for) {
            for (field, codec) in [("aac_rate", craft_audio::EncodeFormat::Aac), ("mp3_rate", craft_audio::EncodeFormat::Mp3)] {
                if format != codec && !overrides.contains_key(field) {
                    output.remove(field);
                }
            }
        }
        output.extend(overrides.iter().filter(|(key, _)| key.as_str() != "preset").map(|(key, value)| (key.clone(), value.clone())));
    }
    Ok(Some(Value::Object(output)))
}
