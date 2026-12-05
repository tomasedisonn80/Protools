//! Meter profile settings: track/master meter types and their link, ballistics, calibration
//! reference, colour breaks, peak-hold and clip-clear modes.
//!
//! The settings live with the session (see [`soundcraft_model::metering`]) so the meter display,
//! the preferences surface and automation all read and write one profile.
use super::{CommandSpec, always, bad};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::metering::{ClearMode, GrAggregation, HoldMode, MeterConfig, MeterKind};

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "setup.meter",
        "Meter Settings",
        ["Setup"],
        None,
        "{action?: get|set|reset, linked?, track_kind?, master_kind?, release_db_per_second?, integration_ms?, reference_dbfs?, color_high_db?, color_low_db?, peak_hold?, clip_clear?, gr_aggregation?}",
        always,
        meter_settings
    )]
}

fn meter_settings(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.meter";
    let action = p.get("action").and_then(Value::as_str).unwrap_or("get");
    match action {
        "get" => {}
        "reset" => MeterConfig::default().store(&mut e.session_mut().edit),
        "set" => {
            let mut config = MeterConfig::from_edit(&e.session().edit);
            let was_linked = config.linked;
            if let Some(linked) = p.get("linked") {
                config.linked = linked.as_bool().ok_or_else(|| bad(ID, "`linked` must be a boolean"))?;
            }
            let track_kind = enum_param::<MeterKind>(ID, p, "track_kind", MeterKind::from_id)?;
            let master_kind = enum_param::<MeterKind>(ID, p, "master_kind", MeterKind::from_id)?;
            if config.linked {
                let requested = master_kind.or(track_kind).or((!was_linked).then_some(config.track_kind));
                if let Some(kind) = requested {
                    config.track_kind = kind;
                    config.master_kind = kind;
                }
            } else {
                if let Some(kind) = track_kind {
                    config.track_kind = kind;
                }
                if let Some(kind) = master_kind {
                    config.master_kind = kind;
                }
            }
            if let Some(value) = number_param(ID, p, "release_db_per_second", MeterConfig::RELEASE_RANGE)? {
                config.release_db_per_second = value;
            }
            if let Some(value) = number_param(ID, p, "integration_ms", MeterConfig::INTEGRATION_RANGE)? {
                config.integration_ms = value;
            }
            if let Some(value) = number_param(ID, p, "reference_dbfs", MeterConfig::REFERENCE_RANGE)? {
                config.reference_dbfs = value;
            }
            if let Some(value) = number_param(ID, p, "color_high_db", MeterConfig::COLOR_RANGE)? {
                config.color_high_db = value;
            }
            if let Some(value) = number_param(ID, p, "color_low_db", MeterConfig::COLOR_RANGE)? {
                config.color_low_db = value;
            }
            if config.color_low_db >= config.color_high_db {
                return Err(bad(ID, "`color_low_db` must be below `color_high_db`"));
            }
            if let Some(mode) = enum_param::<HoldMode>(ID, p, "peak_hold", HoldMode::from_id)? {
                config.peak_hold = mode;
            }
            if let Some(mode) = enum_param::<ClearMode>(ID, p, "clip_clear", ClearMode::from_id)? {
                config.clip_clear = mode;
            }
            if let Some(rule) = enum_param::<GrAggregation>(ID, p, "gr_aggregation", GrAggregation::from_id)? {
                config.gr_aggregation = rule;
            }
            config.store(&mut e.session_mut().edit);
        }
        other => return Err(bad(ID, &format!("unknown action `{other}`; use get, set or reset"))),
    }
    let config = MeterConfig::from_edit(&e.session().edit);
    Ok(json!({
        "linked": config.linked,
        "track_kind": config.track_kind.id(),
        "master_kind": config.master_kind.id(),
        "release_db_per_second": config.release_db_per_second,
        "integration_ms": config.integration_ms,
        "reference_dbfs": config.reference_dbfs,
        "color_high_db": config.color_high_db,
        "color_low_db": config.color_low_db,
        "peak_hold": config.peak_hold.id(),
        "clip_clear": config.clip_clear.id(),
        "gr_aggregation": config.gr_aggregation.id(),
        "track": config.profile(false),
        "master": config.profile(true),
    }))
}

fn number_param(id: &str, p: &Value, name: &str, range: (f32, f32)) -> Result<Option<f32>> {
    let Some(value) = p.get(name) else { return Ok(None) };
    let value = value.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(id, &format!("`{name}` must be a finite number")))? as f32;
    if !(range.0..=range.1).contains(&value) {
        return Err(bad(id, &format!("`{name}` must be between {} and {}", range.0, range.1)));
    }
    Ok(Some(value))
}

fn enum_param<T: Copy>(id: &str, p: &Value, name: &str, from_id: impl Fn(&str) -> Option<T>) -> Result<Option<T>> {
    let Some(value) = p.get(name) else { return Ok(None) };
    let value = value.as_str().ok_or_else(|| bad(id, &format!("`{name}` must be a string id")))?;
    from_id(value).map(Some).ok_or_else(|| bad(id, &format!("unknown value `{value}` for `{name}`")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(e: &Engine) -> MeterConfig {
        MeterConfig::from_edit(&e.session().edit)
    }

    #[test]
    fn linking_follows_the_track_meter_and_unlinking_allows_independent_types() {
        let mut e = Engine::default();
        e.execute("setup.meter", &json!({"action":"set","track_kind":"integrating"})).unwrap();
        let cfg = config(&e);
        assert!(cfg.linked);
        assert_eq!(cfg.track_kind, MeterKind::Integrating);
        assert_eq!(cfg.master_kind, MeterKind::Integrating, "linked master follows the track type");

        e.execute("setup.meter", &json!({"action":"set","linked":false,"master_kind":"peak"})).unwrap();
        let cfg = config(&e);
        assert_eq!(cfg.track_kind, MeterKind::Integrating);
        assert_eq!(cfg.master_kind, MeterKind::Peak, "unlinked types change independently");
        let track_before = cfg.track_kind;
        e.execute("setup.meter", &json!({"action":"set","track_kind":"peak"})).unwrap();
        assert_eq!(config(&e).master_kind, MeterKind::Peak, "changing one type leaves the other alone");
        assert_ne!(track_before, config(&e).track_kind);

        e.execute("setup.meter", &json!({"action":"set","linked":true})).unwrap();
        assert_eq!(config(&e).master_kind, MeterKind::Peak, "relinking syncs the master to the track");
    }

    #[test]
    fn ballistics_settings_validate_and_reset() {
        let mut e = Engine::default();
        e.execute(
            "setup.meter",
            &json!({
                "action":"set",
                "release_db_per_second":12.5,
                "integration_ms":800,
                "reference_dbfs":-18.0,
                "color_high_db":-6.0,
                "color_low_db":-20.0,
                "peak_hold":"infinite",
                "clip_clear":"none",
            }),
        )
        .unwrap();
        let cfg = config(&e);
        assert!((cfg.release_db_per_second - 12.5).abs() < 1e-4);
        assert!((cfg.integration_ms - 800.0).abs() < 1e-4);
        assert!((cfg.reference_dbfs + 18.0).abs() < 1e-4);
        assert!((cfg.color_high_db + 6.0).abs() < 1e-4);
        assert!((cfg.color_low_db + 20.0).abs() < 1e-4);
        assert_eq!(cfg.peak_hold, HoldMode::Infinite);
        assert_eq!(cfg.clip_clear, ClearMode::None);

        assert!(e.execute("setup.meter", &json!({"action":"set","release_db_per_second":0})).is_err());
        assert!(e.execute("setup.meter", &json!({"action":"set","peak_hold":"forever"})).is_err());
        assert!(
            e.execute("setup.meter", &json!({"action":"set","color_high_db":-10.0,"color_low_db":-10.0})).is_err(),
            "colour breaks must not cross"
        );
        assert!(e.execute("setup.meter", &json!({"action":"dance"})).is_err());

        e.execute("setup.meter", &json!({"action":"reset"})).unwrap();
        let reset = config(&e);
        assert_eq!(reset, MeterConfig::default());
    }

    #[test]
    fn meter_profile_survives_save_and_reopen() {
        let path = std::env::temp_dir().join(format!("sc-meter-profile-{}.scraft", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut e = Engine::default();
        e.execute("setup.meter", &json!({"action":"set","linked":false,"track_kind":"integrating","master_kind":"peak","reference_dbfs":-20.0}))
            .unwrap();
        e.execute("session.save_as", &json!({"path":path.to_string_lossy()})).unwrap();
        let mut reopened = Engine::default();
        reopened.execute("session.open", &json!({"path":path.to_string_lossy()})).unwrap();
        let cfg = config(&reopened);
        assert!(!cfg.linked);
        assert_eq!(cfg.track_kind, MeterKind::Integrating);
        assert_eq!(cfg.master_kind, MeterKind::Peak);
        assert!((cfg.reference_dbfs + 20.0).abs() < 1e-4);
        let _ = std::fs::remove_file(path);
    }
}
