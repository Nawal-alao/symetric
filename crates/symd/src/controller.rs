use crate::config::{FanCurveConfig, GovernorConfig};
use serde::Serialize;
use sym_hal::{CpuFreqInfo, PowerSource};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanState {
    pub duty_pct: f64,
    pub critical_mode: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanInputs {
    pub package_c: Option<f64>,
    pub core_max_c: Option<f64>,
    pub pch_c: Option<f64>,
}

impl FanInputs {
    pub fn cpu_temp(&self) -> Option<f64> {
        [self.package_c, self.core_max_c]
            .into_iter()
            .flatten()
            .filter(|t| t.is_finite())
            .reduce(f64::max)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FanDecision {
    pub duty_pct: f64,
    pub critical_mode: bool,
    pub fail_safe: bool,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GovernorDecision {
    pub requested: Option<String>,
    pub selected: Option<String>,
    pub fallback_used: bool,
    pub validated: bool,
    pub no_turbo_recommended: Option<u8>,
    pub reasons: Vec<String>,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Interpolation linéaire par morceaux sur une courbe triée de points `(température °C, duty %)`.
/// En dessous du premier point on retourne le premier duty, au-dessus du dernier le dernier duty.
pub fn interpolate(curve: &[(f64, f64)], temp_c: f64) -> f64 {
    let Some(&(_, first_d)) = curve.first() else {
        return 0.0;
    };
    let Some(&(_, last_d)) = curve.last() else {
        return 0.0;
    };
    if curve.len() < 2 || temp_c <= curve[0].0 {
        return first_d;
    }
    if temp_c >= curve[curve.len() - 1].0 {
        return last_d;
    }
    for w in curve.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        if temp_c <= x1 {
            if (x1 - x0).abs() < f64::EPSILON {
                return y1;
            }
            return y0 + (y1 - y0) * (temp_c - x0) / (x1 - x0);
        }
    }
    last_d
}

/// Consigne de régime établi (courbe + plancher PCH, sans hystérésis ni slew-rate).
/// Sert aussi à l'amorçage initial de `symd` au démarrage.
pub fn steady_state_target(cfg: &FanCurveConfig, cpu_temp_c: f64, pch_c: Option<f64>) -> f64 {
    let mut target = interpolate(&cfg.curve, cpu_temp_c).clamp(cfg.min_duty_pct, cfg.max_duty_pct);
    if pch_c.is_some_and(|t| t.is_finite() && t >= cfg.pch_high_temp_c) {
        target = target.max(cfg.pch_high_min_duty_pct);
    }
    target
}

/// Évalue la consigne de ventilation à un instant donné (fonction pure, sans effet de bord).
///
/// Ordre de priorité :
/// 1. Garde-fou critique (CPU ou PCH) : 100 % immédiat, sans limitation de vitesse de variation,
///    verrouillé jusqu'à redescente sous les seuils de sortie (hystérésis de sortie critique).
/// 2. Fail-safe si aucune température CPU valide n'est disponible : consigne de secours immédiate.
/// 3. Courbe interpolée + plancher de protection PCH + hystérésis asymétrique (zone morte de
///    descente > zone morte de montée) + limitation de vitesse (descente plus lente que montée).
pub fn evaluate_fan(cfg: &FanCurveConfig, prev: FanState, input: FanInputs) -> FanDecision {
    let cpu_t = input.cpu_temp();
    let pch_t = input.pch_c.filter(|t| t.is_finite());
    let pch_crit_now = pch_t.is_some_and(|t| t >= cfg.pch_critical_temp_c);
    let mut reasons = Vec::new();

    let mut critical = prev.critical_mode;
    if critical {
        // On ne sort du mode critique que si le capteur CPU est présent et refroidi.
        let cpu_ok = cpu_t.is_some_and(|t| t < cfg.critical_exit_temp_c);
        let pch_ok = pch_t.is_none_or(|t| t < cfg.pch_critical_temp_c - 3.0);
        if cpu_ok && pch_ok {
            critical = false;
            reasons.push(format!(
                "Sortie du mode critique par hystérésis (CPU < {:.1} °C et PCH refroidi)",
                cfg.critical_exit_temp_c
            ));
        }
    } else {
        let cpu_crit = cpu_t.is_some_and(|t| t >= cfg.critical_temp_c);
        if cpu_crit || pch_crit_now {
            critical = true;
            if cpu_crit {
                reasons.push(format!(
                    "Température CPU critique atteinte (>= {:.1} °C)",
                    cfg.critical_temp_c
                ));
            }
            if pch_crit_now {
                reasons.push(format!(
                    "Température PCH critique atteinte (>= {:.1} °C)",
                    cfg.pch_critical_temp_c
                ));
            }
        }
    }

    if critical {
        reasons.push("Garde-fou critique actif : ventilation forcée à 100 % immédiate".to_owned());
        return FanDecision {
            duty_pct: 100.0,
            critical_mode: true,
            fail_safe: false,
            reasons,
        };
    }

    let pch_guard = pch_t.is_some_and(|t| t >= cfg.pch_high_temp_c);

    // Cas dégradé : pas de température CPU fiable.
    let Some(t) = cpu_t else {
        let mut duty = cfg
            .fail_safe_duty_pct
            .clamp(cfg.min_duty_pct, cfg.max_duty_pct);
        if pch_guard {
            duty = duty.max(cfg.pch_high_min_duty_pct);
        }
        reasons.push(
            "Capteur CPU absent ou invalide : application immédiate de la consigne fail-safe"
                .to_owned(),
        );
        return FanDecision {
            duty_pct: round2(duty),
            critical_mode: false,
            fail_safe: true,
            reasons,
        };
    };

    let target = steady_state_target(cfg, t, pch_t);
    if pch_guard {
        reasons.push(format!(
            "Protection PCH (PCH >= {:.1} °C) : plancher de ventilation {:.1} %",
            cfg.pch_high_temp_c, cfg.pch_high_min_duty_pct
        ));
    }

    let prev_duty = prev.duty_pct.clamp(cfg.min_duty_pct, cfg.max_duty_pct);
    let diff = target - prev_duty;
    let duty = if diff.partial_cmp(&0.0) == Some(core::cmp::Ordering::Greater) {
        if diff.partial_cmp(&cfg.hysteresis_up_pct) == Some(core::cmp::Ordering::Less) {
            reasons.push(format!(
                "Zone morte montée : écart {:.2} % < hysteresis_up_pct ({:.1} %), maintien de {:.1} %",
                diff, cfg.hysteresis_up_pct, prev_duty
            ));
            prev_duty
        } else {
            let step = diff.min(cfg.max_step_up_pct);
            reasons.push(format!(
                "Montée ventilation : +{:.1} % vers cible {:.1} % (à {:.1} °C)",
                step, target, t
            ));
            (prev_duty + step).min(target)
        }
    } else if diff.partial_cmp(&0.0) == Some(core::cmp::Ordering::Less) {
        let drop = -diff;
        if drop < cfg.hysteresis_down_pct {
            reasons.push(format!(
                "Hystérésis asymétrique (descente) : chute {:.2} % < {:.1} %, maintien de {:.1} %",
                drop, cfg.hysteresis_down_pct, prev_duty
            ));
            prev_duty
        } else {
            let step = drop.min(cfg.max_step_down_pct);
            reasons.push(format!(
                "Descente ventilation limitée à -{:.1} %/cycle (cible {:.1} %)",
                step, target
            ));
            (prev_duty - step).max(target)
        }
    } else {
        reasons.push(format!(
            "Consigne stable à {:.1} % (température {:.1} °C sur courbe)",
            prev_duty, t
        ));
        prev_duty
    };

    FanDecision {
        duty_pct: round2(duty.clamp(cfg.min_duty_pct, cfg.max_duty_pct)),
        critical_mode: false,
        fail_safe: false,
        reasons,
    }
}

/// Choisit un gouverneur CPU valide dans `scaling_available_governors`.
/// Ne propose jamais `userspace` en repli automatique s'il existe une alternative.
pub fn evaluate_governor(
    cfg: &GovernorConfig,
    power_source: PowerSource,
    critical_mode: bool,
    cpufreq: &CpuFreqInfo,
) -> GovernorDecision {
    let mut reasons = Vec::new();
    let has_cpufreq = cpufreq.driver.is_some()
        || cpufreq.governor.is_some()
        || !cpufreq.available_governors.is_empty();

    let no_turbo_recommended = if cpufreq.no_turbo.is_some() {
        let disable = (critical_mode && cfg.disable_turbo_on_critical)
            || (power_source == PowerSource::Battery && cfg.disable_turbo_on_battery);
        if disable {
            reasons.push(
                "Conseil intel_pstate : no_turbo=1 (désactivation du turbo conseillée)".to_owned(),
            );
        }
        Some(if disable { 1 } else { 0 })
    } else {
        None
    };

    if !has_cpufreq {
        reasons.push("Aucune interface cpufreq détectée : aucun gouverneur proposé".to_owned());
        return GovernorDecision {
            requested: None,
            selected: None,
            fallback_used: false,
            validated: false,
            no_turbo_recommended,
            reasons,
        };
    }

    let desired = if critical_mode {
        reasons.push("Priorité sécurité thermique : gouverneur critique sélectionné".to_owned());
        cfg.critical.clone()
    } else {
        match power_source {
            PowerSource::Ac => cfg.ac.clone(),
            PowerSource::Battery => cfg.battery.clone(),
            PowerSource::Unknown => {
                reasons.push(
                    "Source d'alimentation inconnue : profil secteur (ac) utilisé par défaut"
                        .to_owned(),
                );
                cfg.ac.clone()
            }
        }
    };

    let available = &cpufreq.available_governors;
    let (selected, fallback_used, validated) = if available.is_empty() {
        reasons.push(
            "scaling_available_governors absent ou vide : impossible de valider le gouverneur"
                .to_owned(),
        );
        (Some(desired.clone()), false, false)
    } else if available.iter().any(|g| g == &desired) {
        (Some(desired.clone()), false, true)
    } else {
        let candidates = [
            "schedutil",
            "powersave",
            "conservative",
            "ondemand",
            "performance",
        ];
        let fallback = candidates
            .iter()
            .find(|c| available.iter().any(|g| g == *c))
            .map(|c| (*c).to_owned())
            .or_else(|| {
                available
                    .iter()
                    .find(|g| g.as_str() != "userspace")
                    .or_else(|| available.first())
                    .cloned()
            });
        match fallback {
            Some(fb) => {
                reasons.push(format!(
                    "Gouverneur souhaité '{desired}' non supporté (disponibles : {}) -> repli sur '{fb}'",
                    available.join(" ")
                ));
                (Some(fb), true, true)
            }
            None => (None, false, false),
        }
    };

    GovernorDecision {
        requested: Some(desired),
        selected,
        fallback_used,
        validated,
        no_turbo_recommended,
        reasons,
    }
}
