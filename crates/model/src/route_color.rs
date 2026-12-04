use crate::{BusId, EditState, Route, Session, TrackKind};

#[derive(Clone, Copy)]
pub enum Path<'a> {
    Bus(BusId),
    Output(&'a str),
}

impl Path<'_> {
    fn key(self) -> String {
        match self {
            Self::Bus(id) => format!("io.color.bus.{}", id.0),
            Self::Output(name) => format!("io.color.output.{name}"),
        }
    }

    pub fn color(self, edit: &EditState) -> Option<[u8; 3]> {
        let raw = edit.values.get(&self.key()).copied().filter(|value| (0.0..=16_777_215.0).contains(value))? as u32;
        let [_, red, green, blue] = raw.to_be_bytes();
        Some([red, green, blue])
    }

    /// Bus colour follows a unique physical output reached directly by an aux return.
    pub fn effective(self, session: &Session) -> Option<[u8; 3]> {
        if let Some(color) = self.color(&session.edit) {
            return Some(color);
        }
        let Self::Bus(bus) = self else { return None };
        let mut outputs = session
            .tracks
            .iter()
            .filter(|track| matches!(track.kind, TrackKind::Aux | TrackKind::Folder) && track.mixer.input == Route::Bus(bus))
            .filter_map(|track| physical_output(session, &track.mixer.output));
        let output = outputs.next()?;
        if outputs.any(|other| other != output) {
            return None;
        }
        Self::Output(output).color(&session.edit)
    }

    pub fn set(self, edit: &mut EditState, color: Option<[u8; 3]>) {
        let key = self.key();
        if let Some([red, green, blue]) = color {
            edit.values.insert(key, f64::from(u32::from_be_bytes([0, red, green, blue])));
        } else {
            edit.values.remove(&key);
        }
    }
}

fn physical_output<'a>(session: &'a Session, route: &Route) -> Option<&'a str> {
    let output = match route {
        Route::Main => session.outputs.first(),
        Route::Hardware(name) => session.outputs.iter().find(|output| output.name == *name),
        _ => None,
    }?;
    Some(&output.name)
}

pub fn for_route(session: &Session, route: &Route) -> Option<[u8; 3]> {
    let path = match route {
        Route::Bus(id) => Path::Bus(*id),
        _ => Path::Output(physical_output(session, route)?),
    };
    path.effective(session)
}

/// Output identity is stored by name in the native document, so preserve its colour on rename.
pub fn rename_output(edit: &mut EditState, old: &str, new: &str) {
    let from = Path::Output(old);
    if old != new
        && let Some(color) = from.color(edit)
    {
        from.set(edit, None);
        Path::Output(new).set(edit, Some(color));
    }
}
