//! `symd` — Daemon système de **symetric** (phase non-GUI).
//!
//! Sécurité structurelle :
//! - Par défaut (sans feature Cargo `apply`), ce crate **n'écrit jamais dans `/sys`**
//!   et refuse `--apply` (code retour 3) ainsi que `dry_run = false` (code retour 3).
//! - `--apply` avec `--dry-run` est toujours une erreur d'usage (code retour 2, exclusivité).
//! - Même compilé avec `--features apply`, écrire dans le **vrai** `/sys` exige `--apply`
//!   + `--confirm-real-sys` + `euid == 0` (root) + interface `applesmc` auto présente.
//! - Les tests et le smoke-test CI passent par `--sys-root` / `--proc-root` (fausses arborescences).

#[cfg(feature = "apply")]
mod apply;
mod config;
mod controller;

#[cfg(feature = "apply")]
pub use apply::{
    ApplyOutcome, ApplyReport, PolicyGovernorOutcome, fan_duty_to_rpm, format_apply_human,
    is_real_sysfs,
};

pub use config::{
    BUILTIN_PROFILE_NAMES, ConfigError, DaemonConfig, FanCurveConfig, GovernorConfig,
    ProfileConfig, builtin_profile, load_config, parse_config_str,
};
pub use controller::{
    FanDecision, FanInputs, FanState, GovernorDecision, evaluate_fan, evaluate_governor,
    interpolate, steady_state_target,
};

use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;
use sym_hal::{FanInfo, Hal, PowerSource};

#[derive(Debug, Clone, PartialEq)]
pub struct RunOptions {
    pub sys_root: PathBuf,
    pub proc_root: PathBuf,
    pub config_path: Option<PathBuf>,
    pub profile: Option<String>,
    pub dry_run_flag: bool,
    pub apply_flag: bool,
    pub once: bool,
    pub json: bool,
    pub max_ticks: Option<u64>,
    pub interval_override_ms: Option<u64>,
    pub confirm_real_sys: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            sys_root: PathBuf::from("/sys"),
            proc_root: PathBuf::from("/proc"),
            config_path: None,
            profile: None,
            dry_run_flag: false,
            apply_flag: false,
            once: false,
            json: false,
            max_ticks: None,
            interval_override_ms: None,
            confirm_real_sys: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParseOutcome {
    Run(RunOptions),
    Help(String),
}

#[derive(Debug)]
pub enum DaemonError {
    Usage(String),
    Config(ConfigError),
    DryRunDisabled,
    ApplyRefused,
    ApplyFailed(String),
    Serialize(String),
}

impl DaemonError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) | Self::Config(_) => 2,
            Self::DryRunDisabled | Self::ApplyRefused => 3,
            Self::ApplyFailed(_) | Self::Serialize(_) => 1,
        }
    }
}

impl std::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage(m) => write!(f, "arguments invalides : {m}"),
            Self::Config(e) => write!(f, "{e}"),
            Self::DryRunDisabled => write!(
                f,
                "refus de sécurité : la configuration contient dry_run = false. \
                 Cette version de symd est strictement dry-run (aucune écriture dans /sys)."
            ),
            Self::ApplyRefused => write!(
                f,
                "refus de sécurité : --apply refusé (feature 'apply' inactive, ou racine réelle \
                 sans --confirm-real-sys + root, ou interface fan applesmc auto absente/déjà manuelle)."
            ),
            Self::ApplyFailed(m) => write!(f, "échec du mode apply : {m}"),
            Self::Serialize(m) => write!(f, "sérialisation JSON impossible : {m}"),
        }
    }
}

impl std::error::Error for DaemonError {}

impl From<ConfigError> for DaemonError {
    fn from(e: ConfigError) -> Self {
        Self::Config(e)
    }
}

pub fn help_text() -> String {
    "symd — daemon système symetric (dry-run par défaut, apply sous feature 'apply')\n\
     \n\
     Usage : symd [OPTIONS]\n\
     \n\
     Options :\n\
     \x20 --dry-run            Mode simulation explicite (aucune écriture /sys)\n\
     \x20 --once               Évalue une seule fois puis quitte\n\
     \x20 --json               Sortie JSON (JSON Lines en boucle, 1 objet JSON avec --once)\n\
     \x20 --profile NAME       Profil (défaut : default_profile du TOML ou 'balanced')\n\
     \x20                      Profils intégrés : balanced, quiet, performance, battery_saver\n\
     \x20 --config PATH        Fichier TOML (défaut : /etc/symetric/symd.toml s'il existe)\n\
     \x20 --sys-root PATH      Racine /sys alternative (tests, faux /sys)\n\
     \x20 --proc-root PATH     Racine /proc alternative (tests, faux /proc)\n\
     \x20 --max-ticks N        Arrête après N cycles (utile pour les tests et démonstrations)\n\
     \x20 --interval-ms MS     Intervalle entre cycles en ms (>= 50)\n\
     \x20 --apply              Mode écriture /sys (exige --features apply à la compilation ;\n\
     \x20                      exclusif avec --dry-run)\n\
     \x20 --confirm-real-sys   Confirmation explicite requise pour écrire dans le vrai /sys\n\
     \x20                      (avec --apply, root obligatoire ; inutile pour --sys-root de test)\n\
     \x20 -h, --help           Affiche cette aide\n\
     \n\
     Sécurité : dry_run = false dans le TOML est refusé (code retour 3) hors --apply explicite.\n\
     Codes retour : 0 = OK, 1 = erreur d'exécution apply/sérialisation, 2 = arguments/config,\n\
     \x20              3 = refus de sécurité (dry_run=false hors apply, ou --apply refusé).\n"
        .to_owned()
}

fn opt_value(
    raw: &[String],
    i: &mut usize,
    inline: Option<String>,
    key: &str,
) -> Result<String, DaemonError> {
    if let Some(v) = inline {
        return Ok(v);
    }
    *i += 1;
    raw.get(*i)
        .cloned()
        .ok_or_else(|| DaemonError::Usage(format!("option {key} : valeur attendue manquante")))
}

fn parse_u64_min(s: &str, key: &str, min: u64) -> Result<u64, DaemonError> {
    match s.parse::<u64>() {
        Ok(v) if v >= min => Ok(v),
        _ => Err(DaemonError::Usage(format!(
            "option {key} : attendu un entier >= {min}, reçu '{s}'"
        ))),
    }
}

pub fn parse_args<I, S>(args: I) -> Result<ParseOutcome, DaemonError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let raw: Vec<String> = args.into_iter().map(Into::into).collect();
    let mut opts = RunOptions::default();
    let mut i = 0;

    while i < raw.len() {
        let arg = &raw[i];
        if arg == "-h" || arg == "--help" {
            return Ok(ParseOutcome::Help(help_text()));
        }
        let (key, inline) = match arg.strip_prefix("--").and_then(|s| s.split_once('=')) {
            Some((k, v)) => (format!("--{k}"), Some(v.to_owned())),
            None => (arg.clone(), None),
        };

        match key.as_str() {
            "--dry-run" => {
                if inline.is_some() {
                    return Err(DaemonError::Usage(
                        "--dry-run ne prend pas de valeur".to_owned(),
                    ));
                }
                opts.dry_run_flag = true;
            }
            "--apply" => {
                if inline.is_some() {
                    return Err(DaemonError::Usage(
                        "--apply ne prend pas de valeur".to_owned(),
                    ));
                }
                opts.apply_flag = true;
            }
            "--confirm-real-sys" => {
                if inline.is_some() {
                    return Err(DaemonError::Usage(
                        "--confirm-real-sys ne prend pas de valeur".to_owned(),
                    ));
                }
                opts.confirm_real_sys = true;
            }
            "--once" => opts.once = true,
            "--json" => opts.json = true,
            "--profile" => {
                opts.profile = Some(opt_value(&raw, &mut i, inline, "--profile")?);
            }
            "--config" => {
                opts.config_path =
                    Some(PathBuf::from(opt_value(&raw, &mut i, inline, "--config")?));
            }
            "--sys-root" => {
                opts.sys_root = PathBuf::from(opt_value(&raw, &mut i, inline, "--sys-root")?);
            }
            "--proc-root" => {
                opts.proc_root = PathBuf::from(opt_value(&raw, &mut i, inline, "--proc-root")?);
            }
            "--max-ticks" => {
                let v = opt_value(&raw, &mut i, inline, "--max-ticks")?;
                opts.max_ticks = Some(parse_u64_min(&v, "--max-ticks", 1)?);
            }
            "--interval-ms" => {
                let v = opt_value(&raw, &mut i, inline, "--interval-ms")?;
                opts.interval_override_ms = Some(parse_u64_min(&v, "--interval-ms", 50)?);
            }
            _ => {
                return Err(DaemonError::Usage(format!(
                    "option inconnue '{arg}' (voir --help)"
                )));
            }
        }
        i += 1;
    }

    Ok(ParseOutcome::Run(opts))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SensorsReport {
    pub package_c: Option<f64>,
    pub core_max_c: Option<f64>,
    pub pch_c: Option<f64>,
    pub fan_rpm: Option<u32>,
    pub fan_min_rpm: Option<u32>,
    pub fan_max_rpm: Option<u32>,
    pub current_governor: Option<String>,
    pub available_governors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DecisionReport {
    pub fan_duty_pct: f64,
    pub fan_target_rpm_estimate: Option<u32>,
    pub fan_critical_mode: bool,
    pub fan_fail_safe: bool,
    pub fan_reasons: Vec<String>,
    pub governor: Option<String>,
    pub governor_requested: Option<String>,
    pub governor_fallback: bool,
    pub governor_validated: bool,
    pub no_turbo_recommended: Option<u8>,
    pub governor_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DryRunReport {
    pub mode: &'static str,
    pub dry_run: bool,
    pub tick: u64,
    pub profile: String,
    pub power_source: PowerSource,
    pub sensors: SensorsReport,
    pub decision: DecisionReport,
}

fn rpm_estimate(fan: Option<&FanInfo>, duty_pct: f64) -> Option<u32> {
    let f = fan?;
    let (min, max) = f.min_rpm.zip(f.max_rpm)?;
    if max <= min {
        return None;
    }
    let est = min as f64 + (max - min) as f64 * (duty_pct / 100.0);
    Some(est.round().clamp(0.0, u32::MAX as f64) as u32)
}

fn fmt_c(v: Option<f64>) -> String {
    v.map_or_else(|| "n/d".to_owned(), |t| format!("{t:.1} °C"))
}

pub fn format_human(r: &DryRunReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "=== symd [DRY-RUN — aucune écriture /sys] cycle {} | profil '{}' | source: {} ===\n",
        r.tick, r.profile, r.power_source
    ));
    out.push_str(&format!(
        "Capteurs : CPU package {} | cœur max {} | PCH {} | ventilateur actuel {} tr/min (plage {}–{})\n",
        fmt_c(r.sensors.package_c),
        fmt_c(r.sensors.core_max_c),
        fmt_c(r.sensors.pch_c),
        r.sensors.fan_rpm.map_or("n/d".to_owned(), |v| v.to_string()),
        r.sensors.fan_min_rpm.map_or("n/d".to_owned(), |v| v.to_string()),
        r.sensors.fan_max_rpm.map_or("n/d".to_owned(), |v| v.to_string())
    ));
    out.push_str(&format!(
        "Ventilation proposée : {:.1} %",
        r.decision.fan_duty_pct
    ));
    if let Some(rpm) = r.decision.fan_target_rpm_estimate {
        out.push_str(&format!(" (~{rpm} tr/min estimés)"));
    }
    if r.decision.fan_critical_mode {
        out.push_str(" [MODE CRITIQUE]");
    }
    if r.decision.fan_fail_safe {
        out.push_str(" [FAIL-SAFE]");
    }
    out.push('\n');
    for reason in &r.decision.fan_reasons {
        out.push_str(&format!("  - ventilateur : {reason}\n"));
    }
    out.push_str(&format!(
        "Gouverneur proposé   : {} (actuel: {}, souhaité: {}, validé: {}, repli: {})\n",
        r.decision.governor.as_deref().unwrap_or("n/d"),
        r.sensors.current_governor.as_deref().unwrap_or("n/d"),
        r.decision.governor_requested.as_deref().unwrap_or("n/d"),
        r.decision.governor_validated,
        r.decision.governor_fallback
    ));
    if let Some(nt) = r.decision.no_turbo_recommended {
        out.push_str(&format!(
            "Conseil no_turbo     : {nt} (dry-run, non appliqué)\n"
        ));
    }
    for reason in &r.decision.governor_reasons {
        out.push_str(&format!("  - gouverneur  : {reason}\n"));
    }
    out.push_str(&format!(
        "Gouverneurs dispo    : {}\n",
        if r.sensors.available_governors.is_empty() {
            "n/d".to_owned()
        } else {
            r.sensors.available_governors.join(" ")
        }
    ));
    out
}

/// Exécute le cycle dry-run (une passe avec `--once`, sinon boucle jusqu'à `--max-ticks` ou infini).
///
/// - `sleep_fn` est injecté : en production c'est `std::thread::sleep`, en tests une fonction
///   instantanée qui peut modifier la fausse arborescence `/sys` entre deux cycles.
/// - `emit` reçoit chaque rapport formaté (texte ou ligne JSON).
pub fn run<F>(
    opts: RunOptions,
    mut sleep_fn: F,
    emit: &mut dyn FnMut(&str),
) -> Result<(), DaemonError>
where
    F: FnMut(Duration),
{
    if opts.apply_flag && opts.dry_run_flag {
        return Err(DaemonError::Usage(
            "--dry-run et --apply sont mutuellement exclusifs".to_owned(),
        ));
    }
    #[cfg(not(feature = "apply"))]
    if opts.apply_flag {
        return Err(DaemonError::ApplyRefused);
    }

    let cfg = load_config(opts.config_path.as_deref())?;
    // Refus absolu de toute configuration désactivant le dry-run hors --apply explicite (feature apply).
    if !cfg.dry_run && !opts.apply_flag {
        return Err(DaemonError::DryRunDisabled);
    }
    cfg.validate_common()?;

    let (profile_name, profile) = cfg.resolve_profile(opts.profile.as_deref())?;
    let interval_ms = opts.interval_override_ms.unwrap_or(cfg.interval_ms);
    if interval_ms < 50 {
        return Err(DaemonError::Config(ConfigError::Invalid(
            "interval_ms doit être >= 50".to_owned(),
        )));
    }

    let hal = Hal::from_roots(&opts.sys_root, &opts.proc_root);

    #[cfg(feature = "apply")]
    if opts.apply_flag {
        return apply::run_apply(
            &opts,
            &profile_name,
            &profile,
            &hal,
            interval_ms,
            &mut sleep_fn,
            emit,
        );
    }

    // État initial : amorcé sur la valeur de courbe de la première mesure (comportement
    // stationnaire immédiat en --once, puis piloté par l'hystérésis aux cycles suivants).
    let th0 = hal.thermal();
    let inputs0 = FanInputs {
        package_c: th0.package_c,
        core_max_c: th0.core_max_c,
        pch_c: th0.pch_c,
    };
    let seed_duty = match inputs0.cpu_temp() {
        Some(t) => steady_state_target(&profile.fan, t, inputs0.pch_c),
        None => profile
            .fan
            .fail_safe_duty_pct
            .clamp(profile.fan.min_duty_pct, profile.fan.max_duty_pct),
    };
    let mut state = FanState {
        duty_pct: seed_duty,
        critical_mode: false,
    };

    let mut tick: u64 = 0;
    loop {
        let th = hal.thermal();
        let pw = hal.power();
        let cf = hal.cpu_freq();

        let fd = evaluate_fan(
            &profile.fan,
            state,
            FanInputs {
                package_c: th.package_c,
                core_max_c: th.core_max_c,
                pch_c: th.pch_c,
            },
        );
        state.duty_pct = fd.duty_pct;
        state.critical_mode = fd.critical_mode;

        let gd = evaluate_governor(&profile.governor, pw.power_source, state.critical_mode, &cf);

        let fan0 = th.fans.first();
        let report = DryRunReport {
            mode: "dry-run",
            dry_run: true,
            tick,
            profile: profile_name.clone(),
            power_source: pw.power_source,
            sensors: SensorsReport {
                package_c: th.package_c,
                core_max_c: th.core_max_c,
                pch_c: th.pch_c,
                fan_rpm: fan0.and_then(|f| f.rpm),
                fan_min_rpm: fan0.and_then(|f| f.min_rpm),
                fan_max_rpm: fan0.and_then(|f| f.max_rpm),
                current_governor: cf.governor.clone(),
                available_governors: cf.available_governors.clone(),
            },
            decision: DecisionReport {
                fan_duty_pct: fd.duty_pct,
                fan_target_rpm_estimate: rpm_estimate(fan0, fd.duty_pct),
                fan_critical_mode: fd.critical_mode,
                fan_fail_safe: fd.fail_safe,
                fan_reasons: fd.reasons,
                governor: gd.selected,
                governor_requested: gd.requested,
                governor_fallback: gd.fallback_used,
                governor_validated: gd.validated,
                no_turbo_recommended: gd.no_turbo_recommended,
                governor_reasons: gd.reasons,
            },
        };

        let line = if opts.json {
            serde_json::to_string(&report).map_err(|e| DaemonError::Serialize(e.to_string()))?
        } else {
            format_human(&report)
        };
        emit(&line);

        if opts.once || opts.max_ticks.is_some_and(|m| tick + 1 >= m) {
            break;
        }
        tick = tick.wrapping_add(1);
        sleep_fn(Duration::from_millis(interval_ms));
    }

    Ok(())
}

pub fn main_entry() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(args) {
        Ok(ParseOutcome::Help(text)) => {
            print!("{text}");
            0
        }
        Ok(ParseOutcome::Run(opts)) => {
            match run(opts, std::thread::sleep, &mut |l| println!("{l}")) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("symd : {e}");
                    e.exit_code()
                }
            }
        }
        Err(e) => {
            eprintln!("symd : {e}");
            e.exit_code()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolate_piecewise_and_clamped() {
        let c = [(40.0, 20.0), (60.0, 40.0), (80.0, 100.0)];
        assert!((interpolate(&c, 30.0) - 20.0).abs() < 1e-9);
        assert!((interpolate(&c, 90.0) - 100.0).abs() < 1e-9);
        assert!((interpolate(&c, 50.0) - 30.0).abs() < 1e-9);
        assert!((interpolate(&c, 70.0) - 70.0).abs() < 1e-9);
    }

    #[test]
    fn fan_config_validation_catches_bad_curves() {
        let mut c = FanCurveConfig::default();
        assert!(c.validate().is_ok());

        c.curve = vec![(50.0, 20.0)];
        assert!(c.validate().is_err());

        c.curve = vec![(50.0, 20.0), (50.0, 30.0)];
        assert!(c.validate().is_err());

        c.curve = vec![(50.0, 40.0), (60.0, 30.0)];
        assert!(c.validate().is_err());

        c.curve = vec![(50.0, 20.0), (60.0, 120.0)];
        assert!(c.validate().is_err());

        c = FanCurveConfig::default();
        c.critical_exit_temp_c = 96.0;
        assert!(c.validate().is_err());
    }

    #[test]
    fn toml_partial_profile_uses_defaults_for_unset_fields() {
        let text = r#"
dry_run = true
default_profile = "custom"

[profiles.custom.fan]
max_duty_pct = 60.0
"#;
        let cfg = parse_config_str(text).expect("parse");
        let (name, p) = cfg.resolve_profile(None).expect("resolve");
        assert_eq!(name, "custom");
        assert!((p.fan.max_duty_pct - 60.0).abs() < 1e-9);
        assert_eq!(p.fan.curve, FanCurveConfig::default().curve);
        assert_eq!(p.governor.battery, "powersave");
    }

    #[test]
    fn toml_unknown_field_and_dry_run_typo_rejected() {
        assert!(parse_config_str("dryrun = false\n").is_err());
        assert!(parse_config_str("dry_run = false\n[profiles.balanced.fan]\nfoo = 1\n").is_err());
    }

    #[test]
    fn parse_args_handles_equals_and_rejects_bad_values() {
        let out = parse_args([
            "--dry-run",
            "--once",
            "--profile=quiet",
            "--sys-root=/tmp/x",
            "--max-ticks",
            "3",
        ])
        .expect("parse");
        let ParseOutcome::Run(opts) = out else {
            panic!("expected Run");
        };
        assert_eq!(opts.profile.as_deref(), Some("quiet"));
        assert_eq!(opts.sys_root, PathBuf::from("/tmp/x"));
        assert_eq!(opts.max_ticks, Some(3));
        assert!(opts.dry_run_flag && opts.once);

        assert!(parse_args(["--max-ticks", "0"]).is_err());
        assert!(parse_args(["--interval-ms", "10"]).is_err());
        assert!(parse_args(["--profile"]).is_err());
        assert!(parse_args(["--unknown"]).is_err());
        assert!(matches!(
            parse_args(["-h"]).expect("help"),
            ParseOutcome::Help(_)
        ));
    }
}
