use crate::sysfs::{named_subdirs, parse_uevent, read_trim, round1};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PowerSource {
    Ac,
    Battery,
    #[default]
    Unknown,
}

impl std::fmt::Display for PowerSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::Ac => "ac",
            Self::Battery => "battery",
            Self::Unknown => "unknown",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatteryInfo {
    pub name: String,
    pub status: Option<String>,
    pub capacity_pct: Option<u32>,
    pub health_pct: Option<f64>,
    pub cycle_count: Option<u64>,
    pub energy_now_wh: Option<f64>,
    pub energy_full_wh: Option<f64>,
    pub energy_full_design_wh: Option<f64>,
    pub model_name: Option<String>,
    pub manufacturer: Option<String>,
    pub temp_c: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PowerInfo {
    pub power_source: PowerSource,
    pub ac_online: Option<bool>,
    pub ac_adapters: Vec<String>,
    pub batteries: Vec<BatteryInfo>,
    /// Batteries de périphériques (`scope=Device`, ex. souris Logitech) volontairement exclues.
    pub excluded_device_batteries: Vec<String>,
}

/// Lit un attribut batterie/alimentation : fichier sysfs prioritaire, sinon fallback `uevent`.
fn attr(dir: &Path, uevent: &BTreeMap<String, String>, name: &str) -> Option<String> {
    if let Some(v) = read_trim(&dir.join(name)) {
        return Some(v);
    }
    let key = format!("POWER_SUPPLY_{}", name.to_uppercase());
    uevent.get(&key).cloned()
}

fn u64_attr(dir: &Path, uevent: &BTreeMap<String, String>, name: &str) -> Option<u64> {
    attr(dir, uevent, name)?.trim().parse::<u64>().ok()
}

fn pair_pct(now_or_full: Option<u64>, full_or_design: Option<u64>) -> Option<f64> {
    let (num, den) = (now_or_full?, full_or_design?);
    if den == 0 {
        return None;
    }
    Some(round1(num as f64 / den as f64 * 100.0))
}

fn energy_wh(
    energy_uwh: Option<u64>,
    charge_uah: Option<u64>,
    voltage_uv: Option<u64>,
) -> Option<f64> {
    if let Some(e) = energy_uwh {
        return Some(round1(e as f64 / 1_000_000.0));
    }
    let (c, v) = (charge_uah?, voltage_uv?);
    Some(round1(c as f64 * v as f64 / 1e12))
}

fn read_battery(dir: &Path, name: &str, uevent: &BTreeMap<String, String>) -> BatteryInfo {
    let energy_now = u64_attr(dir, uevent, "energy_now");
    let energy_full = u64_attr(dir, uevent, "energy_full");
    let energy_design = u64_attr(dir, uevent, "energy_full_design");
    let charge_now = u64_attr(dir, uevent, "charge_now");
    let charge_full = u64_attr(dir, uevent, "charge_full");
    let charge_design = u64_attr(dir, uevent, "charge_full_design");
    let voltage_now = u64_attr(dir, uevent, "voltage_now");

    let health_pct =
        pair_pct(energy_full, energy_design).or_else(|| pair_pct(charge_full, charge_design));

    let capacity_pct = u64_attr(dir, uevent, "capacity")
        .map(|v| v as u32)
        .or_else(|| {
            let ratio =
                pair_pct(energy_now, energy_full).or_else(|| pair_pct(charge_now, charge_full))?;
            Some(ratio.round() as u32)
        });

    BatteryInfo {
        name: name.to_owned(),
        status: attr(dir, uevent, "status"),
        capacity_pct,
        health_pct,
        cycle_count: u64_attr(dir, uevent, "cycle_count"),
        energy_now_wh: energy_wh(energy_now, charge_now, voltage_now),
        energy_full_wh: energy_wh(energy_full, charge_full, voltage_now),
        energy_full_design_wh: energy_wh(energy_design, charge_design, voltage_now),
        model_name: attr(dir, uevent, "model_name"),
        manufacturer: attr(dir, uevent, "manufacturer"),
        temp_c: attr(dir, uevent, "temp")
            .and_then(|s| s.parse::<i64>().ok())
            .map(|t| t as f64 / 10.0),
    }
}

fn uevent_map(dir: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(dir.join("uevent"))
        .map(|s| parse_uevent(&s))
        .unwrap_or_default()
}

pub fn read_power(sys_root: &Path) -> PowerInfo {
    let supplies: Vec<(String, PathBuf)> = named_subdirs(&sys_root.join("class/power_supply"));
    let mut ac_adapters = Vec::new();
    let mut mains_states: Vec<bool> = Vec::new();
    let mut batteries = Vec::new();
    let mut excluded_device_batteries = Vec::new();

    for (name, dir) in supplies {
        let uevent = uevent_map(&dir);
        let kind = attr(&dir, &uevent, "type").unwrap_or_default();
        match kind.as_str() {
            "Mains" => {
                ac_adapters.push(name.clone());
                let online = attr(&dir, &uevent, "online").as_deref() == Some("1");
                mains_states.push(online);
            }
            "Battery" => {
                let scope = attr(&dir, &uevent, "scope");
                if scope.as_deref() == Some("Device") {
                    excluded_device_batteries.push(name);
                    continue;
                }
                batteries.push(read_battery(&dir, &name, &uevent));
            }
            _ => {}
        }
    }

    let ac_online = if mains_states.iter().any(|&s| s) {
        Some(true)
    } else if !mains_states.is_empty() {
        Some(false)
    } else {
        None
    };

    let power_source = match ac_online {
        Some(true) => PowerSource::Ac,
        Some(false) => PowerSource::Battery,
        None => PowerSource::Unknown,
    };

    PowerInfo {
        power_source,
        ac_online,
        ac_adapters,
        batteries,
        excluded_device_batteries,
    }
}
