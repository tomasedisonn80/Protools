//! Device clock controls, separate from the local playback-rate override. The ALSA adapter
//! reads the actual driver after applying a control. It does not infer a lock from the project
//! rate, generate clock signals in the mixer, or change the session's sample rate.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub card: String,
    pub reference: Option<ReferenceControls>,
    pub word_clock: Option<WordClockControls>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceControls {
    pub source: u32,
    pub internal: u32,
    pub external: u32,
    pub locked: u32,
    pub measured_rate: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WordClockControls {
    pub enabled: u32,
    pub rate: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Internal,
    External,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reference {
    pub source: Source,
    pub locked: Option<bool>,
    pub measured_rate: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WordClock {
    pub enabled: bool,
    pub rate: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub card: String,
    pub reference: Option<Reference>,
    pub word_clock: Option<WordClock>,
}

#[derive(Clone, Copy, Debug)]
pub enum Change {
    Reference(Source),
    WordClock { enabled: bool, session_rate: u32 },
}

impl Profile {
    pub fn validate(&self) -> Result<(), String> {
        if self.card.is_empty() || self.card.len() > 80 || !self.card.bytes().all(|b| b.is_ascii_alphanumeric() || b"_:-".contains(&b)) {
            return Err("Enter an ALSA control device such as hw:2".into());
        }
        if self.reference.is_none() && self.word_clock.is_none() {
            return Err("Configure at least one supported clock control group".into());
        }
        let mut indices = Vec::with_capacity(5);
        if let Some(r) = &self.reference {
            if r.internal == r.external {
                return Err("Internal and external clock values must be different".into());
            }
            indices.extend([r.source, r.locked]);
            indices.extend(r.measured_rate);
        }
        if let Some(w) = &self.word_clock {
            indices.extend([w.enabled, w.rate]);
        }
        indices.sort_unstable();
        if indices.first() == Some(&0) || indices.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err("Clock controls need different nonzero ALSA control IDs".into());
        }
        Ok(())
    }
}

/// Device reads/writes can block in the driver. Call from a background setup worker.
pub fn device_status(profile: &Profile, change: Option<Change>) -> Result<Status, String> {
    profile.validate()?;
    #[cfg(target_os = "linux")]
    {
        linux::run(profile, change)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = change;
        Err("This device clock adapter requires ALSA on Linux".into())
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use alsa::ctl::ElemValue;
    use alsa::hctl::{Elem, HCtl};
    use std::ffi::CString;

    struct Card(HCtl);

    impl Card {
        fn open(name: &str) -> Result<Self, String> {
            let name = CString::new(name).map_err(|error| error.to_string())?;
            let h = HCtl::open(&name, true).map_err(|error| format!("Could not open the clock device: {error}"))?;
            h.load().map_err(|error| format!("Could not read clock device controls: {error}"))?;
            Ok(Self(h))
        }

        fn elem(&self, numid: u32) -> Result<Elem<'_>, String> {
            self.0
                .elem_iter()
                .find(|elem| elem.get_id().is_ok_and(|id| id.get_numid() == numid))
                .ok_or_else(|| format!("Clock control #{numid} is unavailable"))
        }

        fn get<T>(&self, id: u32, parse: impl FnOnce(&ElemValue) -> Option<T>) -> Result<T, String> {
            let entry = self.elem(id)?;
            let value = entry.read().map_err(|e| format!("Cannot read clock control #{id}: {e}"))?;
            parse(&value).ok_or_else(|| format!("Clock control #{id} has the wrong type"))
        }

        fn write(&self, id: u32, update: impl FnOnce(&mut ElemValue) -> Option<()>) -> Result<(), String> {
            let entry = self.elem(id)?;
            let mut value = entry.read().map_err(|e| format!("Cannot read clock control #{id}: {e}"))?;
            update(&mut value).ok_or_else(|| format!("Clock control #{id} has the wrong type"))?;
            entry.write(&value).map_err(|e| format!("Cannot change clock control #{id}: {e}"))?;
            Ok(())
        }

        fn read_clock(&self, profile: &Profile) -> Result<Status, String> {
            let reference = profile
                .reference
                .as_ref()
                .map(|r| -> Result<_, String> {
                    let index = self.get(r.source, |value| value.get_enumerated(0))?;
                    let source = if index == r.internal {
                        Source::Internal
                    } else if index == r.external {
                        Source::External
                    } else {
                        Source::Other
                    };
                    let locked = if source == Source::External { Some(self.get(r.locked, |value| value.get_boolean(0))?) } else { None };
                    let measured_rate = match (locked, r.measured_rate) {
                        (Some(true), Some(rate)) => {
                            Some(self.get(rate, |value| value.get_integer(0).and_then(|rate| u32::try_from(rate).ok()).filter(|&rate| rate > 0))?)
                        }
                        _ => None,
                    };
                    Ok(Reference { source, locked, measured_rate })
                })
                .transpose()?;
            let word_clock = profile
                .word_clock
                .as_ref()
                .map(|w| -> Result<_, String> {
                    let enabled = self.get(w.enabled, |value| value.get_boolean(0))?;
                    let rate = self.get(w.rate, |value| value.get_integer(0).and_then(|value| u32::try_from(value).ok()))?;
                    Ok(WordClock { enabled, rate })
                })
                .transpose()?;
            Ok(Status { card: profile.card.clone(), reference, word_clock })
        }

        fn reference(&self, r: &ReferenceControls, source: Source) -> Result<(), String> {
            let index = match source {
                Source::Internal => r.internal,
                Source::External => r.external,
                Source::Other => return Err("Choose Internal or External".into()),
            };
            // Verify the status control's type before changing the reference.
            self.get(r.locked, |value| value.get_boolean(0))?;
            if let Some(rate) = r.measured_rate {
                self.get(rate, |value| value.get_integer(0))?;
            }
            self.write(r.source, |value| value.set_enumerated(0, index))?;
            if self.get(r.source, |value| value.get_enumerated(0))? != index {
                return Err("The device did not select the requested clock reference".into());
            }
            Ok(())
        }

        fn word_clock(&self, w: &WordClockControls, enabled: bool, rate: u32) -> Result<(), String> {
            let was_enabled = self.get(w.enabled, |value| value.get_boolean(0))?;
            let old_rate = self.get(w.rate, |value| value.get_integer(0))?;
            let switch = |value| self.write(w.enabled, |control| control.set_boolean(0, value));
            let write_rate = |rate| self.write(w.rate, |control| control.set_integer(0, rate));
            if enabled {
                let rate = i32::try_from(rate).ok().filter(|rate| (8000..=768000).contains(rate)).ok_or("Unsupported project clock rate")?;
                if rate != old_rate {
                    // Avoid generating the old clock rate while changing the rate register.
                    if was_enabled {
                        switch(false)?;
                    }
                    if let Err(error) = write_rate(rate).and_then(|()| {
                        if self.get(w.rate, |value| value.get_integer(0))? != rate {
                            return Err("The device did not accept the project's clock rate".into());
                        }
                        switch(true)
                    }) {
                        let _ = write_rate(old_rate);
                        let _ = switch(was_enabled);
                        return Err(error);
                    }
                } else {
                    switch(true)?;
                }
            } else {
                switch(false)?;
            }
            if self.get(w.enabled, |value| value.get_boolean(0))? != enabled {
                return Err("The device did not apply the requested Word Clock output state".into());
            }
            Ok(())
        }
    }

    pub(super) fn run(profile: &Profile, change: Option<Change>) -> Result<Status, String> {
        let device = Card::open(&profile.card)?;
        match change {
            Some(Change::Reference(source)) => {
                device.reference(profile.reference.as_ref().ok_or("This device profile has no external reference controls")?, source)?
            }
            Some(Change::WordClock { enabled, session_rate }) => device.word_clock(
                profile.word_clock.as_ref().ok_or("This device profile has no Word Clock output controls")?,
                enabled,
                session_rate,
            )?,
            None => {}
        }
        device.read_clock(profile)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    mod fixture {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/alsa_clock_fixture.rs"));
    }
    use fixture::{ROOT, independent_source, observe_rate, runner};
    use std::{fs, path::Path, process::Command};

    const TEST: &str = "sample_clock_device::tests::alsa_clock_reference_locks_to_observed_edges_and_word_output_drives_an_independent_follower";

    #[test]
    fn alsa_clock_reference_locks_to_observed_edges_and_word_output_drives_an_independent_follower() {
        let Some(root) = std::env::var_os(ROOT) else {
            let scratch = runner(Path::new(env!("CARGO_MANIFEST_DIR")));
            let probe = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(ROOT, &scratch.0)
                .env("ALSA_CONFIG_PATH", scratch.0.join("fixture.conf"))
                .output()
                .unwrap();
            assert!(probe.status.success(), "{}\n{}", String::from_utf8_lossy(&probe.stdout), String::from_utf8_lossy(&probe.stderr));
            assert!(String::from_utf8_lossy(&probe.stdout).contains("1 passed"), "{}", String::from_utf8_lossy(&probe.stdout));
            return;
        };
        let p = Path::new(&root);
        let profile = Profile {
            card: "dexclock".into(),
            reference: Some(ReferenceControls { source: 1, internal: 0, external: 1, locked: 2, measured_rate: Some(3) }),
            word_clock: Some(WordClockControls { enabled: 4, rate: 5 }),
        };
        let report = |change| device_status(&profile, change).unwrap();
        let before = report(None);
        assert_eq!(before.reference.unwrap().source, Source::Internal);
        assert!(!before.word_clock.unwrap().enabled);
        assert!(report(Some(Change::Reference(Source::External))).reference.unwrap().locked == Some(false));
        independent_source(p, 48_000);
        let reference = report(None).reference.unwrap();
        assert_eq!(reference, Reference { source: Source::External, locked: Some(true), measured_rate: Some(48_000) });
        independent_source(p, 0);
        assert_eq!(report(None).reference.unwrap(), Reference { source: Source::External, locked: Some(false), measured_rate: None });
        assert_eq!(report(Some(Change::Reference(Source::Internal))).reference.unwrap().source, Source::Internal);

        let captured = || fs::read(p.join("word-out.pcm")).unwrap();
        for rate in [48_000, 96_000] {
            let status = report(Some(Change::WordClock { enabled: true, session_rate: rate }));
            assert_eq!(status.word_clock.unwrap(), WordClock { enabled: true, rate });
            assert_eq!(observe_rate(&captured()), Some(rate));
        }
        assert!(device_status(&profile, Some(Change::WordClock { enabled: true, session_rate: 44_100 })).is_err());
        assert_eq!(observe_rate(&captured()), Some(96_000), "rejected rate preserved the prior output");
        let off = report(Some(Change::WordClock { enabled: false, session_rate: 96_000 }));
        assert!(!off.word_clock.unwrap().enabled);
        assert!(captured().iter().all(|&value| value == 0));
        assert_eq!(observe_rate(&captured()), None);
    }
}
