//! `sym` — CLI unifiée de **symetric**.
//!
//! Commandes de la phase non-GUI :
//! - `sym hw`          : résumé matériel lisible (températures, ventilateur, CPU, batterie système, RAM)
//! - `sym hw --json`   : même instantané au format JSON compact
//!
//! Toutes les lectures passent par `sym-hal` (100 % lecture seule). `--sys-root` et `--proc-root`
//! permettent de pointer vers une fausse arborescence (tests et CI hermétique).

use std::path::PathBuf;
use sym_hal::{Hal, HardwareSnapshot};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    Usage(String),
    Json(String),
}

impl CliError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) => 2,
            Self::Json(_) => 1,
        }
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage(m) => write!(f, "{m}"),
            Self::Json(m) => write!(f, "sérialisation JSON impossible : {m}"),
        }
    }
}

impl std::error::Error for CliError {}

pub fn help_text() -> String {
    "sym — interface en ligne de commande de symetric\n\
     \n\
     Usage : sym <COMMANDE> [OPTIONS]\n\
     \n\
     Commandes :\n\
     \x20 hw        Affiche l'état matériel (CPU, thermique, ventilateur, alimentation, RAM)\n\
     \x20 help      Affiche cette aide\n\
     \n\
     Options globales :\n\
     \x20 -h, --help   Affiche cette aide\n\
     \n\
     Options de 'sym hw' :\n\
     \x20 --json               Sortie JSON compacte\n\
     \x20 --sys-root PATH      Racine /sys alternative (défaut : /sys)\n\
     \x20 --proc-root PATH     Racine /proc alternative (défaut : /proc)\n\
     \n\
     Codes retour : 0 = OK, 2 = erreur d'usage, 1 = erreur interne.\n"
        .to_owned()
}

fn hw_help_text() -> String {
    "Usage : sym hw [--json] [--sys-root PATH] [--proc-root PATH]\n".to_owned()
}

fn fmt_c(v: Option<f64>) -> String {
    v.map_or_else(|| "n/d".to_owned(), |t| format!("{t:.1} °C"))
}

fn fmt_pct(v: Option<f64>) -> String {
    v.map_or_else(|| "n/d".to_owned(), |p| format!("{p:.1} %"))
}

fn fmt_u64(v: Option<u64>, unit: &str) -> String {
    v.map_or_else(|| "n/d".to_owned(), |n| format!("{n}{unit}"))
}

fn fmt_str(v: Option<&str>) -> String {
    v.unwrap_or("n/d").to_owned()
}

fn fmt_freq(stats: Option<sym_hal::FreqStats>) -> String {
    match stats {
        Some(s) => format!(
            "{} / {} / {} MHz (min/moy/max)",
            s.min_mhz, s.avg_mhz, s.max_mhz
        ),
        None => "n/d".to_owned(),
    }
}

/// Formate un instantané matériel en texte lisible (français).
pub fn format_human(snap: &HardwareSnapshot) -> String {
    let mut out = String::new();
    let model = snap
        .dmi
        .product_name
        .as_deref()
        .unwrap_or("machine inconnue");
    out.push_str(&format!("=== sym hw — {model} ===\n"));

    out.push_str(&format!(
        "CPU           : {} ({} cœurs physiques / {} threads)\n",
        snap.cpu.model_name.as_deref().unwrap_or("n/d"),
        snap.cpu.topology.physical_cores,
        snap.cpu.topology.logical_cpus
    ));
    out.push_str(&format!(
        "Gouverneur    : {} (pilote {}) | gouverneurs dispo : {}\n",
        fmt_str(snap.cpu.freq.governor.as_deref()),
        fmt_str(snap.cpu.freq.driver.as_deref()),
        if snap.cpu.freq.available_governors.is_empty() {
            "n/d".to_owned()
        } else {
            snap.cpu.freq.available_governors.join(" ")
        }
    ));
    out.push_str(&format!(
        "Fréq. demandée : {}\n",
        fmt_freq(snap.cpu.freq.requested)
    ));
    out.push_str(&format!(
        "Fréq. effective: {} | no_turbo={} | max_perf_pct={}\n",
        fmt_freq(snap.cpu.freq.effective),
        snap.cpu
            .freq
            .no_turbo
            .map_or("n/d".to_owned(), |b| u8::from(b).to_string()),
        snap.cpu
            .freq
            .max_perf_pct
            .map_or("n/d".to_owned(), |v| v.to_string())
    ));
    out.push_str(&format!(
        "Throttle pkg  : {} ms (compteur cumulé)\n",
        snap.cpu
            .throttle
            .package_throttle_total_time_ms
            .map_or("n/d".to_owned(), |v| v.to_string())
    ));

    out.push_str(&format!(
        "Thermique     : package {} ({}) | cœur max {} | PCH {} | critique {}\n",
        fmt_c(snap.thermal.package_c),
        snap.thermal.cpu_temp_source,
        fmt_c(snap.thermal.core_max_c),
        fmt_c(snap.thermal.pch_c),
        fmt_c(snap.thermal.package_crit_c)
    ));
    if snap.thermal.fans.is_empty() {
        out.push_str("Ventilateur   : n/d\n");
    } else {
        for fan in &snap.thermal.fans {
            out.push_str(&format!(
                "Ventilateur   : {} ({}) = {} tr/min (min {} / max {}, cible {} tr/min)\n",
                fan.chip,
                fan.fan_id,
                fan.rpm.map_or("n/d".to_owned(), |v| v.to_string()),
                fan.min_rpm.map_or("n/d".to_owned(), |v| v.to_string()),
                fan.max_rpm.map_or("n/d".to_owned(), |v| v.to_string()),
                fan.target_rpm.map_or("n/d".to_owned(), |v| v.to_string())
            ));
        }
    }

    let source_label = match snap.power.power_source {
        sym_hal::PowerSource::Ac => "secteur (AC)",
        sym_hal::PowerSource::Battery => "batterie",
        sym_hal::PowerSource::Unknown => "inconnue",
    };
    out.push_str(&format!(
        "Alimentation  : {source_label} (adaptateurs détectés : {})\n",
        if snap.power.ac_adapters.is_empty() {
            "aucun".to_owned()
        } else {
            snap.power.ac_adapters.join(", ")
        }
    ));
    if snap.power.batteries.is_empty() {
        out.push_str("Batterie syst.: absente / non détectée\n");
    }
    for bat in &snap.power.batteries {
        out.push_str(&format!(
            "Batterie {}    : {} | charge {} (capacité) | santé {} | cycles {} | temp {}\n",
            bat.name,
            fmt_str(bat.status.as_deref()),
            bat.capacity_pct
                .map_or("n/d".to_owned(), |v| format!("{v} %")),
            fmt_pct(bat.health_pct),
            fmt_u64(bat.cycle_count, ""),
            fmt_c(bat.temp_c)
        ));
    }
    if !snap.power.excluded_device_batteries.is_empty() {
        out.push_str(&format!(
            "Ignorées (périphériques) : {}\n",
            snap.power.excluded_device_batteries.join(", ")
        ));
    }

    match &snap.lighting.backlight {
        Some(bl) => out.push_str(&format!(
            "Luminosité    : {} % ({} / {})\n",
            fmt_pct(bl.percent),
            bl.brightness,
            bl.max_brightness
        )),
        None => out.push_str("Luminosité    : n/d\n"),
    }

    match &snap.memory {
        Some(m) => {
            out.push_str(&format!(
                "RAM           : {} / {} MiB utilisés (cache {} MiB) | swap {} / {} MiB\n",
                m.used_mib, m.total_mib, m.cached_mib, m.swap_total_mib, m.swap_free_mib
            ));
            match (m.zram_orig_mib, m.zram_comp_mib) {
                (Some(orig), Some(comp)) => out.push_str(&format!(
                    "zram          : {orig:.1} MiB bruts -> {comp:.1} MiB compressés\n"
                )),
                _ => out.push_str("zram          : n/d\n"),
            }
        }
        None => out.push_str("RAM           : n/d\n"),
    }

    out
}

fn opt_value(
    raw: &[String],
    i: &mut usize,
    inline: Option<String>,
    key: &str,
) -> Result<String, CliError> {
    if let Some(v) = inline {
        return Ok(v);
    }
    *i += 1;
    raw.get(*i)
        .cloned()
        .ok_or_else(|| CliError::Usage(format!("option {key} : valeur attendue manquante")))
}

fn run_hw(raw: &[String]) -> Result<String, CliError> {
    let mut json = false;
    let mut sys_root = PathBuf::from("/sys");
    let mut proc_root = PathBuf::from("/proc");
    let mut i = 0;

    while i < raw.len() {
        let arg = &raw[i];
        if arg == "-h" || arg == "--help" {
            return Ok(hw_help_text());
        }
        let (key, inline) = match arg.strip_prefix("--").and_then(|s| s.split_once('=')) {
            Some((k, v)) => (format!("--{k}"), Some(v.to_owned())),
            None => (arg.clone(), None),
        };
        match key.as_str() {
            "--json" => {
                if inline.is_some() {
                    return Err(CliError::Usage("--json ne prend pas de valeur".to_owned()));
                }
                json = true;
            }
            "--sys-root" => {
                sys_root = PathBuf::from(opt_value(raw, &mut i, inline, "--sys-root")?);
            }
            "--proc-root" => {
                proc_root = PathBuf::from(opt_value(raw, &mut i, inline, "--proc-root")?);
            }
            _ => {
                return Err(CliError::Usage(format!(
                    "sym hw : argument inconnu '{arg}' (voir 'sym hw --help')"
                )));
            }
        }
        i += 1;
    }

    let hal = Hal::from_roots(sys_root, proc_root);
    let snap = hal.snapshot();
    if json {
        serde_json::to_string(&snap).map_err(|e| CliError::Json(e.to_string()))
    } else {
        Ok(format_human(&snap))
    }
}

/// Point d'entrée testable de la CLI (`args` sans le nom du binaire).
pub fn run<I, S>(args: I) -> Result<String, CliError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let raw: Vec<String> = args.into_iter().map(Into::into).collect();
    let Some(first) = raw.first().map(String::as_str) else {
        return Err(CliError::Usage(format!(
            "aucune commande fournie (voir 'sym --help')\n{}",
            help_text()
        )));
    };
    match first {
        "-h" | "--help" | "help" => Ok(help_text()),
        "hw" => run_hw(&raw[1..]),
        other => Err(CliError::Usage(format!(
            "commande inconnue '{other}' (commandes disponibles : hw, help)"
        ))),
    }
}

pub fn main_entry() -> i32 {
    match run(std::env::args().skip(1)) {
        Ok(out) => {
            println!("{out}");
            0
        }
        Err(e) => {
            eprintln!("sym : {e}");
            e.exit_code()
        }
    }
}
