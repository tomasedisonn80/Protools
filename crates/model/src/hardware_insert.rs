//! Native inline hardware-loop assignments stored with the insert, so slot moves keep their ports.
use crate::{ChannelFormat, Insert, Route, Session, Track, TrackKind};

pub const ID: &str = "soundcraft.hardware_insert";
pub const MAX_PORT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ports {
    /// Zero-based first output and return channel in the open device streams.
    pub send: usize,
    pub input: usize,
    pub latency: usize,
}

impl Ports {
    pub fn of(insert: &Insert) -> Option<Self> {
        if insert.plugin != ID {
            return None;
        }
        let read = |key: &str, max: usize| {
            insert.params.get(key).copied().filter(|x| x.is_finite() && x.fract() == 0.0 && *x >= 0.0 && *x <= max as f32).map(|x| x as usize)
        };
        Some(Self {
            send: read("send", MAX_PORT - 1)?,
            input: read("return", MAX_PORT - 1)?,
            latency: read("latency", crate::MAX_DELAY_COMPENSATION_SAMPLES as usize)?,
        })
    }

    pub fn save(self, insert: &mut Insert) {
        insert.params.insert("send".into(), self.send as f32);
        insert.params.insert("return".into(), self.input as f32);
        insert.params.insert("latency".into(), self.latency as f32);
    }

    pub fn in_bounds(self, width: usize) -> bool {
        width != 0
            && self.send.saturating_add(width) <= MAX_PORT
            && self.input.saturating_add(width) <= MAX_PORT
            && self.latency <= crate::MAX_DELAY_COMPENSATION_SAMPLES as usize
    }
}

pub fn width(track: &Track) -> Option<usize> {
    if track.kind != TrackKind::Audio {
        return None;
    }
    match track.format {
        ChannelFormat::Mono => Some(1),
        ChannelFormat::Stereo => Some(2),
        _ => None,
    }
}

pub fn active(session: &Session) -> bool {
    session.tracks.iter().any(|track| {
        !track.inactive
            && !track.frozen
            && width(track).is_some()
            && track.mixer.inserts.iter().flatten().any(|insert| insert.active && !insert.bypass && Ports::of(insert).is_some())
    })
}

pub fn device_widths(session: &Session) -> (u16, u16) {
    session
        .tracks
        .iter()
        .filter(|track| !track.inactive && !track.frozen)
        .filter_map(|track| width(track).map(|width| (track, width)))
        .flat_map(|(track, width)| {
            track.mixer.inserts.iter().flatten().filter_map(move |insert| {
                let ports = Ports::of(insert)?;
                ports.in_bounds(width).then_some((width, ports))
            })
        })
        .fold((0, 0), |(inputs, outputs), (width, ports)| (inputs.max((ports.input + width) as u16), outputs.max((ports.send + width) as u16)))
}

pub fn overlaps(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 < b.0.saturating_add(b.1) && b.0 < a.0.saturating_add(a.1)
}

pub fn output_reserved(session: &Session, ports: Ports, width: usize) -> bool {
    use crate::io_paths;
    let selected =
        io_paths::monitor_output_name(&session.edit).and_then(|name| session.outputs.iter().find(|path| path.name.eq_ignore_ascii_case(name)));
    let monitor = selected.map_or_else(
        || (0, crate::renderer_monitor::bus(session).map_or_else(|| session.main_format().channels(), |bus| bus.format.channels())),
        |path| (usize::from(path.first_channel), path.format.channels()),
    );
    let physical = (ports.send, width);
    if overlaps(physical, monitor) {
        return true;
    }
    if crate::linear_timecode::destination(session).is_some_and(|channel| overlaps(physical, (usize::from(channel - 1), 1)))
        || io_paths::audition_output_name(&session.edit).is_some_and(|name| {
            session
                .outputs
                .iter()
                .filter(|path| path.name.eq_ignore_ascii_case(name))
                .any(|path| overlaps(physical, (usize::from(path.first_channel), path.format.channels())))
        })
    {
        return true;
    }
    let sends = session.tracks.iter().flat_map(|t| t.mixer.sends.iter().flatten());
    let fanouts = io_paths::output_fanouts(&session.edit);
    let subpaths = io_paths::output_subpaths(&session.edit);
    sends
        .filter_map(|send| match &send.target {
            Route::Hardware(name) => Some(name),
            _ => None,
        })
        .any(|name| {
            session.outputs.iter().any(|path| {
                io_paths::output_active(&session.edit, &path.name)
                    && (path.name == *name
                        || fanouts.iter().any(|f| f.source.eq_ignore_ascii_case(name) && f.target.eq_ignore_ascii_case(&path.name))
                        || subpaths.iter().any(|s| s.parent.eq_ignore_ascii_case(name) && s.name.eq_ignore_ascii_case(&path.name)))
                    && overlaps(physical, (usize::from(path.first_channel), path.format.channels()))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OutputPath, SendSlot};

    #[test]
    fn hardware_insert_rejects_an_output_that_receives_an_existing_send_fanout() {
        let mut s = Session::default();
        s.outputs.push(OutputPath { name: "Cue".into(), first_channel: 2, format: ChannelFormat::Stereo });
        s.outputs.push(OutputPath { name: "Return Test".into(), first_channel: 4, format: ChannelFormat::Stereo });
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Original signal"));
        s.track_mut(track).unwrap().mixer.sends[0] = Some(SendSlot::new(Route::Hardware("Cue".into())));
        let loop_ports = Ports { send: 4, input: 0, latency: 64 };
        assert!(!output_reserved(&s, loop_ports, 2));
        crate::io_paths::set_output_fanout(&mut s.edit, "cue", "return test", true);
        assert!(output_reserved(&s, loop_ports, 2));
    }
}
