//! Imported program-level stereo delivery matrix. This is separate from monitoring preferences.

use crate::{EngineError, Result, io};
use serde::{Deserialize, Serialize};
use soundcraft_model::{ChannelFormat, EditState, Speaker};
use std::{io::Read, path::Path};

const PREFIX: &str = "adm.program_downmix=";
const LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    trim_db: f32,
    left: f32,
    right: f32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Matrix {
    #[serde(rename = "L")]
    left: Route,
    #[serde(rename = "R")]
    right: Route,
    #[serde(rename = "C")]
    center: Route,
    #[serde(rename = "LFE")]
    lfe: Route,
    #[serde(rename = "Ls")]
    left_surround: Route,
    #[serde(rename = "Rs")]
    right_surround: Route,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProgramDownmix {
    version: u8,
    channels: Matrix,
}

impl ProgramDownmix {
    fn route(&self, speaker: Speaker) -> Option<Route> {
        let m = &self.channels;
        Some(match speaker {
            Speaker::L => m.left,
            Speaker::R => m.right,
            Speaker::C => m.center,
            Speaker::Lfe => m.lfe,
            Speaker::Ls => m.left_surround,
            Speaker::Rs => m.right_surround,
            _ => return None,
        })
    }

    fn parse(data: &[u8]) -> Result<Self> {
        if data.len() > LIMIT {
            return Err(EngineError::Io("A program downmix configuration must be at most 4 KiB.".into()));
        }
        let profile: Self = serde_json::from_slice(data).map_err(|error| EngineError::Io(format!("Invalid program downmix: {error}")))?;
        if profile.version != 1
            || ChannelFormat::Surround51.speakers().iter().any(|&speaker| {
                profile.route(speaker).is_none_or(|route| {
                    !(-60.0..=12.0).contains(&route.trim_db) || !(-1.0..=1.0).contains(&route.left) || !(-1.0..=1.0).contains(&route.right)
                })
            })
        {
            return Err(EngineError::Io(
                "Expected program downmix version 1, trims between -60 and 12 dB, and coefficients between -1 and 1.".into(),
            ));
        }
        Ok(profile)
    }

    pub(crate) fn read_file(path: &Path) -> Result<Self> {
        let (file, _) = io::open_checked_file(path)?;
        let mut bytes = Vec::new();
        file.take(LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))?;
        Self::parse(&bytes)
    }

    pub(crate) fn in_session(edit: &EditState) -> Result<Option<Self>> {
        edit.flags.iter().find_map(|flag| flag.strip_prefix(PREFIX)).map(|data| Self::parse(data.as_bytes())).transpose()
    }

    pub(crate) fn set(edit: &mut EditState, profile: Option<&Self>) -> Result<()> {
        let encoded = profile.map(serde_json::to_string).transpose().map_err(|error| EngineError::Io(error.to_string()))?;
        edit.flags.retain(|flag| !flag.starts_with(PREFIX));
        if let Some(value) = encoded {
            edit.flags.insert(format!("{PREFIX}{value}"));
        }
        Ok(())
    }
}

/// Both delivery paths render the scene to the same named 5.1 speakers before folding to stereo.
pub(super) fn stereo(edit: &EditState, channels: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
    let format = ChannelFormat::Surround51;
    let Some(profile) = ProgramDownmix::in_session(edit)? else { return Ok(soundcraft_mix::fold_down_stereo(format, channels)) };
    if channels.len() != format.channels() {
        return Err(EngineError::Io("The program downmix requires a rendered 5.1 feed.".into()));
    }
    let frames = channels.iter().map(Vec::len).max().unwrap_or(0);
    let mut stereo = vec![vec![0.0; frames]; 2];
    for (&speaker, src) in format.speakers().iter().zip(channels) {
        let Some(route) = profile.route(speaker) else {
            return Err(EngineError::Io("The program downmix contains an unsupported speaker.".into()));
        };
        let gain = 10.0_f32.powf(route.trim_db / 20.0);
        for (dst, scale) in stereo.iter_mut().zip([route.left * gain, route.right * gain]) {
            for (target, sample) in dst.iter_mut().zip(src) {
                *target += sample * scale;
            }
        }
    }
    Ok(stereo)
}
