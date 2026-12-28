use crate::sysfs::{read_trim, round1};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemoryInfo {
    pub total_mib: f64,
    pub available_mib: f64,
    pub used_mib: f64,
    pub cached_mib: f64,
    pub swap_total_mib: f64,
    pub swap_free_mib: f64,
    pub zram_orig_mib: Option<f64>,
    pub zram_comp_mib: Option<f64>,
    pub psi_memory_some_avg10: Option<f64>,
}

fn kb_to_mib(kb: u64) -> f64 {
    round1(kb as f64 / 1024.0)
}

pub fn read_memory(sys_root: &Path, proc_root: &Path) -> Option<MemoryInfo> {
    let meminfo = fs::read_to_string(proc_root.join("meminfo")).ok()?;
    let mut fields: BTreeMap<&str, u64> = BTreeMap::new();
    for line in meminfo.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        if let Some(kb) = rest
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok())
        {
            fields.insert(key.trim(), kb);
        }
    }
    let total_kb = *fields.get("MemTotal")?;
    let avail_kb = fields.get("MemAvailable").copied().unwrap_or_else(|| {
        fields.get("MemFree").copied().unwrap_or(0)
            + fields.get("Buffers").copied().unwrap_or(0)
            + fields.get("Cached").copied().unwrap_or(0)
    });
    let used_kb = total_kb.saturating_sub(avail_kb);

    let zram_path = sys_root.join("block/zram0/mm_stat");
    let mut zram_orig = None;
    let mut zram_comp = None;
    if let Some(raw) = read_trim(&zram_path) {
        let mut it = raw.split_whitespace();
        let pair = it
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .zip(it.next().and_then(|s| s.parse::<u64>().ok()));
        if let Some((orig, comp)) = pair {
            zram_orig = Some(round1(orig as f64 / 1_048_576.0));
            zram_comp = Some(round1(comp as f64 / 1_048_576.0));
        }
    }

    let psi_avg10 = fs::read_to_string(proc_root.join("pressure/memory"))
        .ok()
        .and_then(|txt| {
            for line in txt.lines() {
                if !line.starts_with("some ") {
                    continue;
                }
                for tok in line.split_whitespace() {
                    let Some(v) = tok.strip_prefix("avg10=") else {
                        continue;
                    };
                    let Ok(f) = v.parse::<f64>() else {
                        continue;
                    };
                    if f.is_finite() {
                        return Some(f);
                    }
                }
            }
            None
        });

    Some(MemoryInfo {
        total_mib: kb_to_mib(total_kb),
        available_mib: kb_to_mib(avail_kb),
        used_mib: kb_to_mib(used_kb),
        cached_mib: kb_to_mib(fields.get("Cached").copied().unwrap_or(0)),
        swap_total_mib: kb_to_mib(fields.get("SwapTotal").copied().unwrap_or(0)),
        swap_free_mib: kb_to_mib(fields.get("SwapFree").copied().unwrap_or(0)),
        zram_orig_mib: zram_orig,
        zram_comp_mib: zram_comp,
        psi_memory_some_avg10: psi_avg10,
    })
}
