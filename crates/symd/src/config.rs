use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::Path;

pub const BUILTIN_PROFILE_NAMES: [&str; 4] = ["balanced", "quiet", "performance", "battery_saver"];

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FanCurveConfig {
    pub min_duty_pct: f64,
    pub max_duty_pct: f64,
    pub curve: Vec<(f64, f64)>,
    /// Zone morte de montée (en points de % de consigne).
    pub hysteresis_up_pct: f64,
    /// Zone morte de descente, volontairement plus large : on ralentit le ventilateur
    /// moins facilement qu'on ne l'accélère (hystérésis asymétrique).
    pub hysteresis_down_pct: f64,
    pub max_step_up_pct: f64,
    pub max_step_down_pct: f64,
    pub critical_temp_c: f64,
    pub critical_exit_temp_c: f64,
    pub pch_high_temp_c: f64,
    pub pch_high_min_duty_pct: f64,
    pub pch_critical_temp_c: f64,
    pub fail_safe_duty_pct: f64,
}

impl Default for FanCurveConfig {
    fn default() -> Self {
        Self {
            min_duty_pct: 20.0,
            max_duty_pct: 100.0,
            curve: vec![
                (40.0, 20.0),
                (55.0, 30.0),
                (68.0, 50.0),
                (80.0, 75.0),
                (90.0, 95.0),
                (95.0, 100.0),
            ],
            hysteresis_up_pct: 2.0,
            hysteresis_down_pct: 8.0,
            max_step_up_pct: 20.0,
            max_step_down_pct: 5.0,
            critical_temp_c: 95.0,
            critical_exit_temp_c: 85.0,
            pch_high_temp_c: 80.0,
            pch_high_min_duty_pct: 70.0,
            pch_critical_temp_c: 92.0,
            fail_safe_duty_pct: 75.0,
        }
    }
}

impl FanCurveConfig {
    pub fn validate(&self) -> Result<(), String> {
        let mut errs = Vec::new();
        if self.curve.len() < 2 {
            errs.push("fan.curve doit contenir au moins 2 points".to_owned());
        }
        for (i, &(t, d)) in self.curve.iter().enumerate() {
            if !t.is_finite() || !d.is_finite() {
                errs.push(format!("fan.curve point {i} non fini"));
            }
            if !(0.0..=100.0).contains(&d) {
                errs.push(format!("fan.curve point {i} : duty {d} hors [0, 100]"));
            }
            if i > 0 {
                let (pt, pd) = self.curve[i - 1];
                if t <= pt {
                    errs.push(format!(
                        "fan.curve températures non strictement croissantes à l'indice {i} ({pt} >= {t})"
                    ));
                }
                if d < pd {
                    errs.push(format!(
                        "fan.curve duty non monotone à l'indice {i} ({pd} -> {d})"
                    ));
                }
            }
        }
        if !(0.0..=100.0).contains(&self.min_duty_pct)
            || !(0.0..=100.0).contains(&self.max_duty_pct)
            || self.min_duty_pct > self.max_duty_pct
        {
            errs.push(
                "min_duty_pct / max_duty_pct invalides (doivent être dans [0,100] avec min <= max)"
                    .to_owned(),
            );
        }
        if self.hysteresis_up_pct.partial_cmp(&0.0) == Some(core::cmp::Ordering::Less)
            || !self.hysteresis_up_pct.is_finite()
        {
            errs.push("hysteresis_up_pct doit être >= 0".to_owned());
        }
        if self.hysteresis_down_pct.partial_cmp(&0.0) == Some(core::cmp::Ordering::Less)
            || !self.hysteresis_down_pct.is_finite()
        {
            errs.push("hysteresis_down_pct doit être >= 0".to_owned());
        }
        if self.max_step_up_pct.partial_cmp(&0.0) == Some(core::cmp::Ordering::Less)
            || !self.max_step_up_pct.is_finite()
        {
            errs.push("max_step_up_pct doit être > 0".to_owned());
        }
        if self.max_step_down_pct.partial_cmp(&0.0) == Some(core::cmp::Ordering::Less)
            || !self.max_step_down_pct.is_finite()
        {
            errs.push("max_step_down_pct doit être > 0".to_owned());
        }
        if self.critical_exit_temp_c.partial_cmp(&self.critical_temp_c)
            != Some(core::cmp::Ordering::Less)
        {
            errs.push(
                "critical_exit_temp_c doit être strictement inférieur à critical_temp_c".to_owned(),
            );
        }
        if self.pch_high_temp_c.partial_cmp(&self.pch_critical_temp_c)
            != Some(core::cmp::Ordering::Less)
        {
            errs.push("pch_high_temp_c doit être inférieur à pch_critical_temp_c".to_owned());
        }
        if !(0.0..=100.0).contains(&self.fail_safe_duty_pct) {
            errs.push("fail_safe_duty_pct doit être dans [0, 100]".to_owned());
        }
        if !(0.0..=100.0).contains(&self.pch_high_min_duty_pct) {
            errs.push("pch_high_min_duty_pct doit être dans [0, 100]".to_owned());
        }

        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join(" ; "))
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct GovernorConfig {
    pub ac: String,
    pub battery: String,
    pub critical: String,
    pub disable_turbo_on_battery: bool,
    pub disable_turbo_on_critical: bool,
}

impl Default for GovernorConfig {
    fn default() -> Self {
        Self {
            ac: "schedutil".to_owned(),
            battery: "powersave".to_owned(),
            critical: "powersave".to_owned(),
            disable_turbo_on_battery: false,
            disable_turbo_on_critical: true,
        }
    }
}

impl GovernorConfig {
    pub fn validate(&self) -> Result<(), String> {
        for (label, val) in [
            ("ac", &self.ac),
            ("battery", &self.battery),
            ("critical", &self.critical),
        ] {
            if val.trim().is_empty() {
                return Err(format!("governor.{label} ne doit pas être vide"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ProfileConfig {
    pub fan: FanCurveConfig,
    pub governor: GovernorConfig,
}

impl ProfileConfig {
    pub fn validate(&self) -> Result<(), String> {
        self.fan.validate()?;
        self.governor.validate()?;
        Ok(())
    }
}

pub fn builtin_profile(name: &str) -> Option<ProfileConfig> {
    let mut p = ProfileConfig::default();
    match name {
        "balanced" => Some(p),
        "quiet" => {
            p.fan.min_duty_pct = 18.0;
            p.fan.max_duty_pct = 85.0;
            p.fan.curve = vec![
                (40.0, 18.0),
                (55.0, 25.0),
                (68.0, 40.0),
                (80.0, 60.0),
                (90.0, 85.0),
            ];
            p.fan.hysteresis_down_pct = 10.0;
            p.fan.max_step_down_pct = 3.0;
            p.governor.ac = "powersave".to_owned();
            p.governor.battery = "powersave".to_owned();
            Some(p)
        }
        "performance" => {
            p.fan.min_duty_pct = 30.0;
            p.fan.curve = vec![
                (35.0, 30.0),
                (50.0, 45.0),
                (65.0, 65.0),
                (75.0, 85.0),
                (85.0, 100.0),
            ];
            p.fan.hysteresis_up_pct = 1.0;
            p.fan.hysteresis_down_pct = 6.0;
            p.fan.max_step_up_pct = 30.0;
            p.fan.max_step_down_pct = 8.0;
            p.governor.ac = "performance".to_owned();
            p.governor.battery = "schedutil".to_owned();
            Some(p)
        }
        "battery_saver" => {
            p.fan.min_duty_pct = 18.0;
            p.fan.max_duty_pct = 85.0;
            p.fan.curve = vec![
                (40.0, 18.0),
                (58.0, 28.0),
                (72.0, 50.0),
                (84.0, 80.0),
                (92.0, 85.0),
            ];
            p.governor.ac = "schedutil".to_owned();
            p.governor.battery = "powersave".to_owned();
            p.governor.disable_turbo_on_battery = true;
            Some(p)
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct DaemonConfig {
    pub dry_run: bool,
    pub default_profile: String,
    pub interval_ms: u64,
    pub profiles: BTreeMap<String, ProfileConfig>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            dry_run: true,
            default_profile: "balanced".to_owned(),
            interval_ms: 3000,
            profiles: BTreeMap::new(),
        }
    }
}

impl DaemonConfig {
    pub fn available_profiles(&self) -> Vec<String> {
        let mut set: BTreeSet<String> = self.profiles.keys().cloned().collect();
        for name in BUILTIN_PROFILE_NAMES {
            set.insert(name.to_owned());
        }
        set.into_iter().collect()
    }

    pub fn resolve_profile(
        &self,
        requested: Option<&str>,
    ) -> Result<(String, ProfileConfig), ConfigError> {
        let name = requested.unwrap_or(&self.default_profile);
        if name.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "Le nom de profil ne peut pas être vide".to_owned(),
            ));
        }
        if let Some(p) = self.profiles.get(name) {
            p.validate().map_err(ConfigError::Invalid)?;
            return Ok((name.to_owned(), p.clone()));
        }
        if let Some(p) = builtin_profile(name) {
            p.validate().map_err(ConfigError::Invalid)?;
            return Ok((name.to_owned(), p));
        }
        Err(ConfigError::UnknownProfile {
            name: name.to_owned(),
            available: self.available_profiles(),
        })
    }

    pub fn validate_common(&self) -> Result<(), ConfigError> {
        if self.interval_ms < 50 {
            return Err(ConfigError::Invalid(
                "interval_ms doit être >= 50 ms (protection anti-boucle folle)".to_owned(),
            ));
        }
        if self.default_profile.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "default_profile ne doit pas être vide".to_owned(),
            ));
        }
        for (name, p) in &self.profiles {
            p.validate()
                .map_err(|e| ConfigError::Invalid(format!("profil '{name}' invalide : {e}")))?;
        }
        Ok(())
    }
}

pub const DEFAULT_SYSTEM_CONFIG_PATH: &str = "/etc/symetric/symd.toml";

pub fn load_config(explicit_path: Option<&Path>) -> Result<DaemonConfig, ConfigError> {
    match explicit_path {
        Some(path) => {
            let text = fs::read_to_string(path).map_err(|e| ConfigError::Io {
                path: path.display().to_string(),
                message: e.to_string(),
            })?;
            parse_config_str(&text)
        }
        None => {
            let default_path = Path::new(DEFAULT_SYSTEM_CONFIG_PATH);
            if default_path.is_file() {
                let text = fs::read_to_string(default_path).map_err(|e| ConfigError::Io {
                    path: default_path.display().to_string(),
                    message: e.to_string(),
                })?;
                parse_config_str(&text)
            } else {
                Ok(DaemonConfig::default())
            }
        }
    }
}

pub fn parse_config_str(text: &str) -> Result<DaemonConfig, ConfigError> {
    toml::from_str::<DaemonConfig>(text).map_err(|e| ConfigError::Parse(e.to_string()))
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConfigError {
    Io {
        path: String,
        message: String,
    },
    Parse(String),
    Invalid(String),
    UnknownProfile {
        name: String,
        available: Vec<String>,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(f, "lecture config '{path}' impossible : {message}")
            }
            Self::Parse(msg) => write!(f, "TOML invalide : {msg}"),
            Self::Invalid(msg) => write!(f, "configuration invalide : {msg}"),
            Self::UnknownProfile { name, available } => write!(
                f,
                "profil '{name}' inconnu (profils disponibles : {})",
                available.join(", ")
            ),
        }
    }
}

impl std::error::Error for ConfigError {}
