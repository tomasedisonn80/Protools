use super::{
    bad,
    more_util::{set_text, text},
};
use crate::{Engine, EngineError, Result};
use serde_json::{Value, json};
use soundcraft_model::Session;
use std::path::{Path, PathBuf};

const SETTING: &str = "session.bounce_folder";

fn relative_folder(folder: &str) -> Result<Option<String>> {
    let folder = folder.trim().replace('\\', "/");
    if folder.is_empty() {
        return Ok(None);
    }
    if folder.chars().count() > 200
        || folder.split('/').any(|part| {
            part.is_empty() || part.ends_with('.') || part.ends_with(' ') || part.chars().any(|c| c.is_control() || "<>:\"|?*".contains(c))
        })
    {
        return Err(bad(SETTING, "Enter a folder within the saved session's folder using relative directory names"));
    }
    Ok(Some(folder))
}

/// The configured relative bounce folder, with old settings defaulting to the project folder.
pub fn bounce_folder(session: &Session) -> Option<String> {
    relative_folder(&text(&session.edit, SETTING)?).ok().flatten()
}

fn project_folder(engine: &Engine) -> Option<PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    let parent = Path::new(engine.path.as_deref()?).parent()?;
    std::path::absolute(if parent.as_os_str().is_empty() { Path::new(".") } else { parent }).ok()
}

/// Default name and location for a saved desktop session's bounce.
pub fn project_bounce_path(engine: &Engine, extension: &str) -> Option<PathBuf> {
    let folder = project_folder(engine)?.join(bounce_folder(engine.session()).unwrap_or_default());
    let name = crate::io::sanitize_name(&engine.session().name);
    Some(folder.join(format!("{name} Bounce.{extension}")))
}

pub(super) fn configure(engine: &mut Engine, params: &Value) -> Result<Value> {
    if let Some(folder) = params.get("folder") {
        let folder = relative_folder(folder.as_str().ok_or_else(|| bad(SETTING, "`folder` must be a relative folder name"))?)?;
        if folder != text(&engine.session().edit, SETTING) {
            set_text(&mut engine.session_mut().edit, SETTING, folder.as_deref());
        }
    }
    Ok(json!({"folder": bounce_folder(engine.session())}))
}

pub(super) struct Destination {
    pub(super) path: PathBuf,
    /// Parent creation is reserved for bounces using the configured project subfolder.
    pub(super) project: Option<(PathBuf, String)>,
}

pub(super) fn destination(engine: &Engine, explicit: Option<&str>, extension: &str) -> Result<Destination> {
    let project = project_folder(engine).zip(bounce_folder(engine.session()));
    if let Some(explicit) = explicit {
        let path = PathBuf::from(explicit);
        if path.file_name().is_none() {
            return Err(bad("file.bounce_mix", "Choose a bounce file name"));
        }
        let parent = std::path::absolute(&path).map_err(|error| EngineError::Io(error.to_string()))?;
        let project = project.filter(|(base, folder)| parent.parent().is_some_and(|parent| parent == base.join(folder)));
        return Ok(Destination { path, project });
    }
    let project = project.ok_or_else(|| bad("file.bounce_mix", "Pass a bounce path or set a default folder for the saved session"))?;
    let path =
        project_bounce_path(engine, extension).ok_or_else(|| bad("file.bounce_mix", "Save the session before using its default bounce folder"))?;
    Ok(Destination { path, project: Some(project) })
}
