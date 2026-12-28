use crate::sysfs::{indexed_subdirs, read_trim, read_u32, read_u64};
use serde::Serialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CpuTopology {
    pub logical_cpus: u32,
    pub physical_cores: u32,
    pub threads_per_core: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FreqStats {
    pub min_mhz: u64,
    pub avg_mhz: u64,
    pub max_mhz: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CpuFreqInfo {
    pub driver: Option<String>,
    pub governor: Option<String>,
    pub available_governors: Vec<String>,
    pub cpuinfo_min_khz: Option<u64>,
    pub cpuinfo_max_khz: Option<u64>,
    pub scaling_min_khz: Option<u64>,
    pub scaling_max_khz: Option<u64>,
    /// Fréquence demandée au pilote (`scaling_cur_freq`).
    pub requested: Option<FreqStats>,
    /// Fréquence effective mesurée par compteurs matériels (`cpuinfo_avg_freq`).
    pub effective: Option<FreqStats>,
    pub no_turbo: Option<bool>,
    pub max_perf_pct: Option<u32>,
    pub energy_performance_preference: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub struct ThrottleStats {
    pub package_throttle_total_time_ms: Option<u64>,
    pub package_throttle_count: Option<u64>,
    pub core_throttle_total_time_ms_max: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CpuInfo {
    pub model_name: Option<String>,
    pub topology: CpuTopology,
    pub freq: CpuFreqInfo,
    pub throttle: ThrottleStats,
}

pub(crate) fn cpu_dirs(sys_root: &Path) -> Vec<(u32, PathBuf)> {
    indexed_subdirs(&sys_root.join("devices/system/cpu"), "cpu")
}

pub fn read_topology(sys_root: &Path) -> CpuTopology {
    let dirs = cpu_dirs(sys_root);
    let logical = dirs.len() as u32;
    let mut physical_set = BTreeSet::new();
    for (idx, dir) in &dirs {
        let pkg = read_u64(&dir.join("topology/physical_package_id")).unwrap_or(0);
        let core = read_u64(&dir.join("topology/core_id")).unwrap_or(u64::from(*idx));
        physical_set.insert((pkg, core));
    }
    let physical = if physical_set.is_empty() {
        logical
    } else {
        physical_set.len() as u32
    };
    let threads_per_core = if physical > 0 { logical / physical } else { 0 };
    CpuTopology {
        logical_cpus: logical,
        physical_cores: physical,
        threads_per_core,
    }
}

fn model_name(proc_root: &Path) -> Option<String> {
    let content = fs::read_to_string(proc_root.join("cpuinfo")).ok()?;
    for line in content.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        if key.trim() == "model name" && !val.trim().is_empty() {
            return Some(val.trim().to_owned());
        }
    }
    None
}

fn freq_stats(khz_values: &[u64]) -> Option<FreqStats> {
    let vals: Vec<u64> = khz_values.iter().copied().filter(|v| *v > 0).collect();
    if vals.is_empty() {
        return None;
    }
    let min = *vals.iter().min()?;
    let max = *vals.iter().max()?;
    let sum: u64 = vals.iter().sum();
    let avg = sum / vals.len() as u64;
    Some(FreqStats {
        min_mhz: (min + 500) / 1000,
        avg_mhz: (avg + 500) / 1000,
        max_mhz: (max + 500) / 1000,
    })
}

pub fn read_cpu_freq(sys_root: &Path) -> CpuFreqInfo {
    let dirs = cpu_dirs(sys_root);
    let policy_dir = dirs
        .iter()
        .map(|(_, d)| d.join("cpufreq"))
        .find(|p| p.is_dir());

    let mut freq = CpuFreqInfo {
        driver: None,
        governor: None,
        available_governors: Vec::new(),
        cpuinfo_min_khz: None,
        cpuinfo_max_khz: None,
        scaling_min_khz: None,
        scaling_max_khz: None,
        requested: None,
        effective: None,
        no_turbo: read_u32(&sys_root.join("devices/system/cpu/intel_pstate/no_turbo"))
            .map(|v| v != 0),
        max_perf_pct: read_u32(&sys_root.join("devices/system/cpu/intel_pstate/max_perf_pct")),
        energy_performance_preference: None,
    };

    if let Some(dir) = policy_dir {
        freq.driver = read_trim(&dir.join("scaling_driver"));
        freq.governor = read_trim(&dir.join("scaling_governor"));
        freq.available_governors = read_trim(&dir.join("scaling_available_governors"))
            .map(|s| s.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
        freq.cpuinfo_min_khz = read_u64(&dir.join("cpuinfo_min_freq"));
        freq.cpuinfo_max_khz = read_u64(&dir.join("cpuinfo_max_freq"));
        freq.scaling_min_khz = read_u64(&dir.join("scaling_min_freq"));
        freq.scaling_max_khz = read_u64(&dir.join("scaling_max_freq"));
        freq.energy_performance_preference = read_trim(&dir.join("energy_performance_preference"));
    }

    let requested_khz: Vec<u64> = dirs
        .iter()
        .filter_map(|(_, d)| read_u64(&d.join("cpufreq/scaling_cur_freq")))
        .collect();
    let effective_khz: Vec<u64> = dirs
        .iter()
        .filter_map(|(_, d)| read_u64(&d.join("cpufreq/cpuinfo_avg_freq")))
        .collect();
    freq.requested = freq_stats(&requested_khz);
    freq.effective = freq_stats(&effective_khz);
    freq
}

fn read_throttle(sys_root: &Path) -> ThrottleStats {
    let dirs = cpu_dirs(sys_root);
    let base = dirs
        .iter()
        .map(|(_, d)| d.join("thermal_throttle"))
        .find(|p| p.is_dir());
    let core_max = dirs
        .iter()
        .filter_map(|(_, d)| read_u64(&d.join("thermal_throttle/core_throttle_total_time_ms")))
        .max();
    match base {
        Some(b) => ThrottleStats {
            package_throttle_total_time_ms: read_u64(&b.join("package_throttle_total_time_ms")),
            package_throttle_count: read_u64(&b.join("package_throttle_count")),
            core_throttle_total_time_ms_max: core_max,
        },
        None => ThrottleStats {
            core_throttle_total_time_ms_max: core_max,
            ..ThrottleStats::default()
        },
    }
}

pub fn read_cpu_info(sys_root: &Path, proc_root: &Path) -> CpuInfo {
    CpuInfo {
        model_name: model_name(proc_root),
        topology: read_topology(sys_root),
        freq: read_cpu_freq(sys_root),
        throttle: read_throttle(sys_root),
    }
}
