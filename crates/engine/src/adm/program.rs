//! Portable SoundCraft program renderer settings. The bounded private BW64 chunk is
//! independent of the ADM XML scene and never carries personal headphone calibration.

use super::{Error, ReadResult};
use crate::{EngineError, Result, io};
use serde::{Deserialize, Serialize};
use soundcraft_model::{ChannelFormat, Session, renderer_monitor::Profile};
use std::path::{Path, PathBuf};

const SCHEMA: &str = "org.soundcraft.adm.program";
pub(super) const TAG: [u8; 4] = *b"scpm";
pub(super) const MAX_BYTES: u64 = 4096;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Source {
    CurrentRenderer,
    PreviousMaster { path: PathBuf },
    Defaults,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Metadata {
    schema: String,
    version: u8,
    renderer: Profile,
}

impl Metadata {
    fn from_profile(renderer: Profile) -> Self {
        Self { schema: SCHEMA.into(), version: 1, renderer }
    }

    pub(super) fn parse(data: &[u8]) -> ReadResult<Self> {
        let metadata: Self = serde_json::from_slice(data).map_err(|_| Error::invalid("invalid SoundCraft program metadata JSON"))?;
        if metadata.schema != SCHEMA || metadata.version != 1 || !metadata.renderer.is_valid() {
            return Err(Error::invalid("unsupported SoundCraft program metadata schema, version or trim"));
        }
        Ok(metadata)
    }
}

impl Source {
    pub(crate) fn resolve(self, session: &Session, destination: &Path, renders: &[ChannelFormat]) -> Result<Metadata> {
        match self {
            Self::Defaults => Ok(Metadata::from_profile(Profile::default())),
            Self::CurrentRenderer => Ok(Metadata::from_profile(Profile::read(&session.edit))),
            Self::PreviousMaster { path } => {
                let master = io::read_adm_master(&path, false)?;
                // A previous master is reference material, not a destination to be replaced.
                crate::file_access::check_write(destination).map_err(EngineError::Io)?;
                let overlaps = || EngineError::Io("The previous ADM master cannot also be an output file".into());
                if io::same_path(&path, destination) {
                    return Err(overlaps());
                }
                for &format in renders {
                    let render = super::export::render_path(destination, format)?;
                    crate::file_access::check_write(&render).map_err(EngineError::Io)?;
                    if io::same_path(&path, &render) {
                        return Err(overlaps());
                    }
                }
                match master.program {
                    Some(Ok(metadata)) => Ok(metadata),
                    Some(Err(error)) => Err(EngineError::Io(format!("{}: {error}", path.display()))),
                    None => Err(EngineError::Io("The previous ADM master has no supported SoundCraft program metadata".into())),
                }
            }
        }
    }
}
