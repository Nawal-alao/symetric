//! Mode `apply` (feature Cargo `apply` — désactivée par défaut).
//!
//! Garanties structurelles :
//! - Ce module n'est compilé que si la feature `apply` est activée à la compilation.
//! - `--apply` seul ne suffit jamais sur le **vrai** `/sys` : il faut aussi `euid == 0` (root)
//!   ET le drapeau explicite `--confirm-real-sys`. Les tests utilisent un faux `/sys` (tempdir).
//! - Le contrôle manuel du ventilateur passe par `fan1_target` (RPM cible) + `pwm1_enable`
//!   (`1` = manuel, `2` = auto SMC) — l'interface `pwm1` n'existe pas sur ce noyau applesmc.
//! - Toute sortie (normale, erreur, panique déroulée) passe par `Drop` de `FanManualGuard`
//!   qui réécrit systématiquement `pwm1_enable = 2` (auto SMC).
//! - Le SMC matériel garde l'autorité ultime : si `package_c >= package_crit_c`, on relâche
//!   immédiatement la main au SMC (`pwm1_enable = 2`) et on s'arrête sans lutter contre lui.
//! - Ne touche JAMAIS à `energy_performance_preference` (absent sur `intel_cpufreq` actuel).

use crate::{
    DaemonError, FanInputs, FanState, Hal, ProfileConfig, SensorsReport, evaluate_fan,
    evaluate_governor, steady_state_target,
};
use serde::Serialize;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use sym_hal::FanInfo;

/// Valeur `pwm1_enable` de retour au contrôle automatique du SMC Apple.
const PWM_ENABLE_AUTO_SMC: u32 = 2;
/// Valeur `pwm1_enable` du contrôle manuel (consigne `fan1_target`).
const PWM_ENABLE_MANUAL: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PolicyGovernorOutcome {
    pub policy: String,
    pub target: Option<String>,
    pub current_before: Option<String>,
    pub after: Option<String>,
    pub written: bool,
    pub verified: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApplyOutcome {
    pub governors: Vec<PolicyGovernorOutcome>,
    pub no_turbo_target: Option<u8>,
    pub no_turbo_written: bool,
    pub no_turbo_after: Option<bool>,
    pub fan_target_rpm: Option<u32>,
    pub fan_target_after: Option<u32>,
    pub fan_rpm_after: Option<u32>,
    pub pwm_enable_after: Option<u32>,
    pub fan_manual_active: bool,
    pub fan_released_to_auto: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApplyReport {
    pub mode: &'static str,
    pub dry_run: bool,
    pub tick: u64,
    pub profile: String,
    pub power_source: sym_hal::PowerSource,
    pub sensors: SensorsReport,
    pub decision: crate::DecisionReport,
    pub apply: ApplyOutcome,
}

fn read_trim(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let t = raw.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_owned())
    }
}

fn read_u32(path: &Path) -> Option<u32> {
    read_trim(path)?.parse::<u32>().ok()
}

fn write_sysfs(path: &Path, value: &str, root_canon: &Path) -> io::Result<()> {
    // Vérifie que le dossier parent résolu reste bien sous la racine autorisée (anti-évasion symlink).
    if let Some(parent) = path.parent() {
        let canon_parent = fs::canonicalize(parent)?;
        if !canon_parent.starts_with(root_canon) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "chemin sysfs {} hors de la racine autorisée {}",
                    canon_parent.display(),
                    root_canon.display()
                ),
            ));
        }
    }
    fs::write(path, value.as_bytes())
}

/// Indique si `sys_root` pointe (directement ou par symlink) vers le vrai `/sys`.
pub fn is_real_sysfs(sys_root: &Path) -> bool {
    match fs::canonicalize(sys_root) {
        Ok(canon) => canon.starts_with("/sys"),
        Err(_) => false,
    }
}

fn effective_uid() -> Option<u32> {
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                if let Some(euid) = rest.split_whitespace().nth(1) {
                    if let Ok(v) = euid.parse::<u32>() {
                        return Some(v);
                    }
                }
            }
        }
    }
    fs::metadata("/proc/self").ok().map(|m| m.uid())
}

/// Garde RAII du contrôle manuel du ventilateur : garantit `pwm1_enable = 2` à la libération.
struct FanManualGuard {
    pwm_enable_path: PathBuf,
    target_path: PathBuf,
    root_canon: PathBuf,
    manual_active: bool,
}

impl FanManualGuard {
    fn new(hmon_dir: &Path, root_canon: &Path) -> Self {
        Self {
            pwm_enable_path: hmon_dir.join("pwm1_enable"),
            target_path: hmon_dir.join("fan1_target"),
            root_canon: root_canon.to_path_buf(),
            manual_active: false,
        }
    }

    fn enter_manual(&mut self, rpm: u32) -> io::Result<()> {
        // 1) Poser la cible RPM avant de passer en manuel (évite tout trou à consigne basse).
        write_sysfs(&self.target_path, &rpm.to_string(), &self.root_canon)?;
        write_sysfs(
            &self.pwm_enable_path,
            &PWM_ENABLE_MANUAL.to_string(),
            &self.root_canon,
        )?;
        let mode_after = read_u32(&self.pwm_enable_path);
        if mode_after != Some(PWM_ENABLE_MANUAL) {
            return Err(io::Error::other(format!(
                "pwm1_enable relu = {mode_after:?}, attendu {PWM_ENABLE_MANUAL}"
            )));
        }
        self.manual_active = true;
        Ok(())
    }

    fn set_target(&self, rpm: u32) -> io::Result<()> {
        write_sysfs(&self.target_path, &rpm.to_string(), &self.root_canon)
    }

    fn release_to_auto(&mut self) -> io::Result<()> {
        write_sysfs(
            &self.pwm_enable_path,
            &PWM_ENABLE_AUTO_SMC.to_string(),
            &self.root_canon,
        )?;
        self.manual_active = false;
        Ok(())
    }
}

impl Drop for FanManualGuard {
    fn drop(&mut self) {
        // Même si `manual_active` est faux, on s'assure en best-effort que le SMC reprend la main.
        if self.pwm_enable_path.exists() {
            let _ = write_sysfs(
                &self.pwm_enable_path,
                &PWM_ENABLE_AUTO_SMC.to_string(),
                &self.root_canon,
            );
        }
        self.manual_active = false;
    }
}

fn find_applesmc_dir(sys_root: &Path) -> Option<PathBuf> {
    let hwmon_root = sys_root.join("class/hwmon");
    let mut entries: Vec<_> = fs::read_dir(hwmon_root).ok()?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        if read_trim(&dir.join("name")).as_deref() == Some("applesmc") {
            return Some(dir);
        }
    }
    None
}

fn numeric_dirs(parent: &Path, prefix: &str) -> Vec<(u32, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(suffix) = name.strip_prefix(prefix) else {
                continue;
            };
            if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(n) = suffix.parse::<u32>() {
                    if entry.path().is_dir() {
                        out.push((n, entry.path()));
                    }
                }
            }
        }
    }
    out.sort_by_key(|(n, _)| *n);
    out
}

/// Découvre toutes les policies cpufreq distinctes (`cpuN/cpufreq`), en dédupliquant
/// les répertoires partagés via canonicalisation (`affected_cpus`).
fn discover_policies(sys_root: &Path) -> Vec<(String, PathBuf)> {
    let cpu_root = sys_root.join("devices/system/cpu");
    let mut seen = BTreeSet::new();
    let mut policies = Vec::new();
    for (_, cpu_dir) in numeric_dirs(&cpu_root, "cpu") {
        let cp = cpu_dir.join("cpufreq");
        if !cp.is_dir() {
            continue;
        }
        let canon = fs::canonicalize(&cp).unwrap_or_else(|_| cp.clone());
        if seen.insert(canon) {
            let label = cpu_dir
                .file_name()
                .map(|s| format!("{}/cpufreq", s.to_string_lossy()))
                .unwrap_or_else(|| cp.display().to_string());
            policies.push((label, cp));
        }
    }
    policies
}

/// Convertit une consigne `duty_pct` en RPM cible bornée `[fan_min, fan_max]`.
pub fn fan_duty_to_rpm(min_rpm: u32, max_rpm: u32, duty_pct: f64) -> Option<u32> {
    if max_rpm <= min_rpm || !duty_pct.is_finite() {
        return None;
    }
    let pct = duty_pct.clamp(0.0, 100.0);
    let est = min_rpm as f64 + (max_rpm - min_rpm) as f64 * (pct / 100.0);
    Some(est.round().clamp(min_rpm as f64, max_rpm as f64) as u32)
}

fn apply_governors(
    sys_canon: &Path,
    target: Option<&str>,
    warnings: &mut Vec<String>,
) -> Vec<PolicyGovernorOutcome> {
    let policies = discover_policies(sys_canon);
    let mut out = Vec::with_capacity(policies.len());
    for (label, dir) in policies {
        let gov_path = dir.join("scaling_governor");
        let current_before = read_trim(&gov_path);
        let avail_path = dir.join("scaling_available_governors");
        let avail: Vec<String> = read_trim(&avail_path)
            .map(|s| s.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();

        let Some(t) = target else {
            out.push(PolicyGovernorOutcome {
                policy: label,
                target: None,
                current_before,
                after: read_trim(&gov_path),
                written: false,
                verified: false,
                note: "aucun gouverneur cible validé — non modifié".to_owned(),
            });
            continue;
        };

        if !avail.is_empty() && !avail.iter().any(|a| a == t) {
            warnings.push(format!(
                "{label}: gouverneur '{t}' absent de scaling_available_governors — non écrit"
            ));
            out.push(PolicyGovernorOutcome {
                policy: label,
                target: Some(t.to_owned()),
                current_before: current_before.clone(),
                after: current_before.clone(),
                written: false,
                verified: false,
                note: "gouverneur non supporté par cette policy".to_owned(),
            });
            continue;
        }

        let mut written = false;
        let mut note = String::new();
        if current_before.as_deref() != Some(t) {
            match write_sysfs(&gov_path, &format!("{t}\n"), sys_canon) {
                Ok(()) => written = true,
                Err(e) => {
                    note = format!("échec écriture scaling_governor : {e}");
                    warnings.push(format!("{label}: {note}"));
                }
            }
        } else {
            note = "déjà à la valeur cible".to_owned();
        }

        let after = read_trim(&gov_path);
        let verified = after.as_deref() == Some(t);
        if !verified && note.is_empty() {
            note = "le driver n'a pas appliqué la valeur demandée (relu différent)".to_owned();
            warnings.push(format!(
                "{label}: gouverneur demandé '{t}' mais relu '{after:?}'"
            ));
        }
        out.push(PolicyGovernorOutcome {
            policy: label,
            target: Some(t.to_owned()),
            current_before,
            after,
            written,
            verified,
            note,
        });
    }
    out
}

fn apply_no_turbo(
    sys_canon: &Path,
    target: Option<u8>,
    warnings: &mut Vec<String>,
) -> (Option<u8>, bool, Option<bool>) {
    let path = sys_canon.join("devices/system/cpu/intel_pstate/no_turbo");
    // Règle stricte : n'écrire que si le fichier existe (jamais de EPP supposé).
    if !path.is_file() {
        return (target, false, None);
    }
    let Some(nt) = target else {
        return (None, false, read_u32(&path).map(|v| v != 0));
    };
    let current = read_u32(&path);
    let mut written = false;
    if current != Some(u32::from(nt)) {
        match write_sysfs(&path, &format!("{nt}\n"), sys_canon) {
            Ok(()) => written = true,
            Err(e) => warnings.push(format!("no_turbo: échec écriture : {e}")),
        }
    }
    let after = read_u32(&path).map(|v| v != 0);
    if after != Some(nt != 0) {
        warnings.push(format!(
            "no_turbo: valeur demandée {nt} mais relue {after:?} (driver a ignoré ?)"
        ));
    }
    (Some(nt), written, after)
}

fn notify_systemd_watchdog(is_real_sys: bool) {
    if !is_real_sys {
        return;
    }
    // Notification WATCHDOG=1 (best-effort, jamais bloquante pour le daemon).
    if let Ok(sock) = std::env::var("NOTIFY_SOCKET") {
        if sock.starts_with('/') {
            if let Ok(ds) = std::os::unix::net::UnixDatagram::unbound() {
                let _ = ds.send_to(b"WATCHDOG=1", &sock);
            }
        }
    }
    // Fichier heartbeat lu par symd-fan-watchdog.timer (filet de sécurité externe).
    let hb_dir = Path::new("/run/symd");
    if fs::create_dir_all(hb_dir).is_ok() {
        let _ = fs::write(
            hb_dir.join("heartbeat"),
            format!("{}\n", std::process::id()),
        );
    }
}

pub fn run_apply<F>(
    opts: &crate::RunOptions,
    profile_name: &str,
    profile: &ProfileConfig,
    hal: &Hal,
    interval_ms: u64,
    sleep_fn: &mut F,
    emit: &mut dyn FnMut(&str),
) -> Result<(), DaemonError>
where
    F: FnMut(Duration),
{
    let sys_canon = fs::canonicalize(&opts.sys_root).map_err(|e| {
        DaemonError::ApplyFailed(format!(
            "sys_root {} inaccessible : {e}",
            opts.sys_root.display()
        ))
    })?;
    let real_sys = is_real_sysfs(&opts.sys_root);
    if real_sys {
        if !opts.confirm_real_sys {
            return Err(DaemonError::ApplyRefused);
        }
        if effective_uid() != Some(0) {
            return Err(DaemonError::ApplyRefused);
        }
    }

    // Vérifie la présence de l'interface ventilateur applesmc AVANT toute écriture CPU.
    let smc_dir = find_applesmc_dir(&opts.sys_root).ok_or(DaemonError::ApplyRefused)?;
    let fan_min_rpm = read_u32(&smc_dir.join("fan1_min"));
    let fan_max_rpm = read_u32(&smc_dir.join("fan1_max"));
    let pwm_path = smc_dir.join("pwm1_enable");
    let target_path = smc_dir.join("fan1_target");
    let (Some(fmin), Some(fmax), true, true) = (
        fan_min_rpm,
        fan_max_rpm,
        pwm_path.is_file(),
        target_path.is_file(),
    ) else {
        return Err(DaemonError::ApplyRefused);
    };
    if fmax <= fmin {
        return Err(DaemonError::ApplyRefused);
    }
    let original_pwm = read_u32(&pwm_path).ok_or(DaemonError::ApplyRefused)?;
    if original_pwm != PWM_ENABLE_AUTO_SMC {
        // Si le ventilateur est déjà en manuel (ou mode inconnu) au démarrage, on refuse
        // plutôt que de prendre le risque de court-circuiter une autre instance/outil.
        return Err(DaemonError::ApplyRefused);
    }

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

    // La garde vit jusqu'à la fin de la fonction : Drop réécrit TOUJOURS pwm1_enable = 2.
    let mut guard = FanManualGuard::new(&smc_dir, &sys_canon);
    let mut tick: u64 = 0;

    loop {
        let th = hal.thermal();
        let pw = hal.power();
        let cf = hal.cpu_freq();

        let fan0 = th
            .fans
            .iter()
            .find(|f| f.chip == "applesmc" && f.fan_id == "fan1")
            .or_else(|| th.fans.first());

        // Non-ingérence SMC matériel : au-delà du seuil critique matériel, retour immédiat auto SMC.
        let hw_critical = match (th.package_c, th.package_crit_c) {
            (Some(pkg), Some(crit)) => pkg
                .partial_cmp(&crit)
                .is_some_and(|o| o != std::cmp::Ordering::Less),
            _ => false,
        };

        let mut warnings = Vec::new();

        if hw_critical {
            guard.release_to_auto().map_err(|e| {
                DaemonError::ApplyFailed(format!(
                    "impossible de restaurer pwm1_enable=2 en mode critique matériel : {e}"
                ))
            })?;
            warnings.push(
                "température package >= seuil critique matériel : contrôle rendu au SMC (pwm1_enable=2), arrêt de symd"
                    .to_owned(),
            );
            let fd = evaluate_fan(
                &profile.fan,
                state,
                FanInputs {
                    package_c: th.package_c,
                    core_max_c: th.core_max_c,
                    pch_c: th.pch_c,
                },
            );
            let gd = evaluate_governor(&profile.governor, pw.power_source, fd.critical_mode, &cf);
            let governors = apply_governors(&sys_canon, gd.selected.as_deref(), &mut warnings);
            let (nt_target, nt_written, nt_after) =
                apply_no_turbo(&sys_canon, gd.no_turbo_recommended, &mut warnings);
            let report = ApplyReport {
                mode: "apply",
                dry_run: false,
                tick,
                profile: profile_name.to_owned(),
                power_source: pw.power_source,
                sensors: SensorsReport {
                    package_c: th.package_c,
                    core_max_c: th.core_max_c,
                    pch_c: th.pch_c,
                    fan_rpm: fan0.and_then(|f: &FanInfo| f.rpm),
                    fan_min_rpm: fan0.and_then(|f| f.min_rpm),
                    fan_max_rpm: fan0.and_then(|f| f.max_rpm),
                    current_governor: cf.governor.clone(),
                    available_governors: cf.available_governors.clone(),
                },
                decision: crate::DecisionReport {
                    fan_duty_pct: fd.duty_pct,
                    fan_target_rpm_estimate: fan_duty_to_rpm(fmin, fmax, fd.duty_pct),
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
                apply: ApplyOutcome {
                    governors,
                    no_turbo_target: nt_target,
                    no_turbo_written: nt_written,
                    no_turbo_after: nt_after,
                    fan_target_rpm: None,
                    fan_target_after: read_u32(&target_path),
                    fan_rpm_after: read_u32(&smc_dir.join("fan1_input")),
                    pwm_enable_after: read_u32(&pwm_path),
                    fan_manual_active: false,
                    fan_released_to_auto: true,
                    warnings,
                },
            };
            let line = if opts.json {
                serde_json::to_string(&report).map_err(|e| DaemonError::Serialize(e.to_string()))?
            } else {
                format_apply_human(&report)
            };
            emit(&line);
            // Drop de guard réécrit encore une fois 2 (idempotent).
            return Ok(());
        }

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

        let target_rpm = fan_duty_to_rpm(fmin, fmax, fd.duty_pct).ok_or_else(|| {
            DaemonError::ApplyFailed("impossible de calculer fan_target_rpm borné".to_owned())
        })?;

        // Applique d'abord le ventilateur : toute erreur ici remonte, et Drop restaure pwm1_enable=2.
        if guard.manual_active {
            guard.set_target(target_rpm).map_err(|e| {
                DaemonError::ApplyFailed(format!(
                    "échec écriture fan1_target={target_rpm} : {e} (restauration auto SMC en Drop)"
                ))
            })?;
        } else {
            guard.enter_manual(target_rpm).map_err(|e| {
                DaemonError::ApplyFailed(format!(
                    "échec passage en manuel du ventilateur (pwm1_enable={PWM_ENABLE_MANUAL}) : {e}"
                ))
            })?;
        }

        let gd = evaluate_governor(&profile.governor, pw.power_source, state.critical_mode, &cf);

        let governors = apply_governors(&sys_canon, gd.selected.as_deref(), &mut warnings);
        let (nt_target, nt_written, nt_after) =
            apply_no_turbo(&sys_canon, gd.no_turbo_recommended, &mut warnings);

        let pwm_after = read_u32(&pwm_path);
        if pwm_after != Some(PWM_ENABLE_MANUAL) {
            warnings.push(format!(
                "pwm1_enable relu = {pwm_after:?} (attendu {PWM_ENABLE_MANUAL}) — le SMC a peut-être repris la main"
            ));
        }

        let report = ApplyReport {
            mode: "apply",
            dry_run: false,
            tick,
            profile: profile_name.to_owned(),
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
            decision: crate::DecisionReport {
                fan_duty_pct: fd.duty_pct,
                fan_target_rpm_estimate: Some(target_rpm),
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
            apply: ApplyOutcome {
                governors,
                no_turbo_target: nt_target,
                no_turbo_written: nt_written,
                no_turbo_after: nt_after,
                fan_target_rpm: Some(target_rpm),
                fan_target_after: read_u32(&target_path),
                fan_rpm_after: read_u32(&smc_dir.join("fan1_input")),
                pwm_enable_after: pwm_after,
                fan_manual_active: guard.manual_active,
                fan_released_to_auto: false,
                warnings,
            },
        };

        let line = if opts.json {
            serde_json::to_string(&report).map_err(|e| DaemonError::Serialize(e.to_string()))?
        } else {
            format_apply_human(&report)
        };
        emit(&line);
        notify_systemd_watchdog(real_sys);

        if opts.once || opts.max_ticks.is_some_and(|m| tick + 1 >= m) {
            break;
        }
        tick = tick.wrapping_add(1);
        sleep_fn(Duration::from_millis(interval_ms));
    }

    Ok(())
}

pub fn format_apply_human(r: &ApplyReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "=== symd [APPLY — écritures /sys actives] cycle {} | profil '{}' | source: {} ===\n",
        r.tick, r.profile, r.power_source
    ));
    out.push_str(&format!(
        "Ventilateur : consigne {} tr/min (relu {:?}), mode pwm1_enable relu {:?} (manuel actif : {})\n",
        r.apply
            .fan_target_rpm
            .map_or_else(|| "n/d".to_owned(), |v| v.to_string()),
        r.apply.fan_target_after,
        r.apply.pwm_enable_after,
        r.apply.fan_manual_active
    ));
    for g in &r.apply.governors {
        out.push_str(&format!(
            "Gouverneur {} : cible {:?} -> relu {:?} (vérifié : {})\n",
            g.policy, g.target, g.after, g.verified
        ));
    }
    out.push_str(&format!(
        "Turbo (no_turbo) : cible {:?}, relu {:?}\n",
        r.apply.no_turbo_target, r.apply.no_turbo_after
    ));
    if r.apply.fan_released_to_auto {
        out.push_str("RETOUR AUTO SMC : mode manuel relâché (pwm1_enable=2).\n");
    }
    for w in &r.apply.warnings {
        out.push_str(&format!("AVERTISSEMENT : {w}\n"));
    }
    out
}
