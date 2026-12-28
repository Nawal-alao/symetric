use crate::sysfs::{
    indexed_files, indexed_subdirs, millideg_to_c, named_subdirs, read_i64, read_trim, read_u32,
};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CoreTemp {
    pub label: String,
    pub temp_c: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FanInfo {
    pub chip: String,
    pub fan_id: String,
    pub label: Option<String>,
    pub rpm: Option<u32>,
    pub min_rpm: Option<u32>,
    pub max_rpm: Option<u32>,
    pub target_rpm: Option<u32>,
    pub pwm_enable: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalInfo {
    pub package_c: Option<f64>,
    pub core_max_c: Option<f64>,
    pub cores: Vec<CoreTemp>,
    pub package_crit_c: Option<f64>,
    pub pch_c: Option<f64>,
    pub pch_chip: Option<String>,
    pub fans: Vec<FanInfo>,
    /// Origine de la température package ("coretemp", "thermal_zone:<type>" ou "absent").
    pub cpu_temp_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HwmonChipInfo {
    pub hwmon: String,
    pub name: String,
}

/// Renvoie `(chemin_hwmon, nom_dossier, nom_puce)` triés par numéro de hwmon,
/// mais l'identité d'une puce n'est JAMAIS déduite de son numéro : uniquement de `name`.
pub(crate) fn hwmon_chips(sys_root: &Path) -> Vec<(std::path::PathBuf, String, String)> {
    indexed_subdirs(&sys_root.join("class/hwmon"), "hwmon")
        .into_iter()
        .map(|(_, path)| {
            let dir_name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let chip_name = read_trim(&path.join("name")).unwrap_or_else(|| "inconnu".to_owned());
            (path, dir_name, chip_name)
        })
        .collect()
}

pub fn list_hwmon(sys_root: &Path) -> Vec<HwmonChipInfo> {
    hwmon_chips(sys_root)
        .into_iter()
        .map(|(_, hwmon, name)| HwmonChipInfo { hwmon, name })
        .collect()
}

fn thermal_zone_fallback(sys_root: &Path) -> (Option<f64>, String) {
    let base = sys_root.join("class/thermal");
    let mut acpitz: Option<f64> = None;
    for (dir_name, path) in named_subdirs(&base) {
        if !dir_name.starts_with("thermal_zone") {
            continue;
        }
        let kind = read_trim(&path.join("type")).unwrap_or_default();
        let temp = read_i64(&path.join("temp")).map(millideg_to_c);
        if kind == "x86_pkg_temp" {
            if let Some(t) = temp {
                return (Some(t), format!("thermal_zone:{kind}"));
            }
        } else if kind == "acpitz" && acpitz.is_none() {
            acpitz = temp;
        }
    }
    match acpitz {
        Some(t) => (Some(t), "thermal_zone:acpitz".to_owned()),
        None => (None, "absent".to_owned()),
    }
}

pub fn read_thermal(sys_root: &Path) -> ThermalInfo {
    let chips = hwmon_chips(sys_root);
    let mut package_c = None;
    let mut package_crit_c = None;
    let mut cores: Vec<CoreTemp> = Vec::new();
    let mut cpu_temp_source = "absent".to_owned();

    if let Some((ct_dir, _, _)) = chips.iter().find(|(_, _, name)| name == "coretemp") {
        cpu_temp_source = "coretemp".to_owned();
        for (idx, label_path) in indexed_files(ct_dir, "temp", "_label") {
            let label = read_trim(&label_path).unwrap_or_else(|| format!("temp{idx}"));
            let temp_c = read_i64(&ct_dir.join(format!("temp{idx}_input"))).map(millideg_to_c);
            if label == "Package id 0" {
                package_c = temp_c;
                package_crit_c = read_i64(&ct_dir.join(format!("temp{idx}_crit")))
                    .or_else(|| read_i64(&ct_dir.join(format!("temp{idx}_max"))))
                    .map(millideg_to_c);
            } else if label.starts_with("Core ") {
                if let Some(t) = temp_c {
                    cores.push(CoreTemp { label, temp_c: t });
                }
            }
        }
    }

    if package_c.is_none() {
        let (fallback_temp, source) = thermal_zone_fallback(sys_root);
        if let Some(t) = fallback_temp {
            package_c = Some(t);
            cpu_temp_source = source;
        }
    }

    let core_max_c = cores
        .iter()
        .map(|c| c.temp_c)
        .reduce(f64::max)
        .or(package_c);

    // Température PCH : puces pch_* (max si plusieurs puces PCH exposées).
    let mut pch_c: Option<f64> = None;
    let mut pch_chip: Option<String> = None;
    for (dir, _, chip_name) in chips.iter().filter(|(_, _, name)| name.starts_with("pch_")) {
        if let Some(t) = read_i64(&dir.join("temp1_input")).map(millideg_to_c) {
            if pch_c.is_none_or(|cur| t > cur) {
                pch_c = Some(t);
                pch_chip = Some(chip_name.clone());
            }
        }
    }

    // Ventilateurs : découverte de tous les fan<N>_input exposés (sur Mac : applesmc).
    let mut fans = Vec::new();
    for (dir, _, chip_name) in &chips {
        for (idx, _) in indexed_files(dir, "fan", "_input") {
            fans.push(FanInfo {
                chip: chip_name.clone(),
                fan_id: format!("fan{idx}"),
                label: read_trim(&dir.join(format!("fan{idx}_label"))),
                rpm: read_u32(&dir.join(format!("fan{idx}_input"))),
                min_rpm: read_u32(&dir.join(format!("fan{idx}_min"))),
                max_rpm: read_u32(&dir.join(format!("fan{idx}_max"))),
                target_rpm: read_u32(&dir.join(format!("fan{idx}_target"))),
                pwm_enable: read_u32(&dir.join(format!("pwm{idx}_enable"))),
            });
        }
    }

    ThermalInfo {
        package_c,
        core_max_c,
        cores,
        package_crit_c,
        pch_c,
        pch_chip,
        fans,
        cpu_temp_source,
    }
}
