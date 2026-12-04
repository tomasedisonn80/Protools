use crate::{BusId, EditState, Route, Session};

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

    pub fn set(self, edit: &mut EditState, color: Option<[u8; 3]>) {
        let key = self.key();
        if let Some([red, green, blue]) = color {
            edit.values.insert(key, f64::from(u32::from_be_bytes([0, red, green, blue])));
        } else {
            edit.values.remove(&key);
        }
    }
}

pub fn for_route(session: &Session, route: &Route) -> Option<[u8; 3]> {
    let path = match route {
        Route::None => return None,
        Route::Main => Path::Output(&session.outputs.first()?.name),
        Route::Bus(id) => Path::Bus(*id),
        Route::Hardware(name) => Path::Output(name),
    };
    path.color(&session.edit)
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
