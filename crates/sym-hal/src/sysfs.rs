//! Petits utilitaires de lecture seule pour sysfs / procfs.
//! Aucune fonction de ce module n'écrit sur le disque.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn read_trim(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub(crate) fn read_u64(path: &Path) -> Option<u64> {
    read_trim(path)?.parse::<u64>().ok()
}

pub(crate) fn read_u32(path: &Path) -> Option<u32> {
    read_trim(path)?.parse::<u32>().ok()
}

pub(crate) fn read_i64(path: &Path) -> Option<i64> {
    read_trim(path)?.parse::<i64>().ok()
}

/// Liste les sous-dossiers dont le nom est `<prefix><entier>` triés par l'entier numérique
/// (et non lexicographiquement : cpu2 avant cpu10, hwmon2 avant hwmon10).
pub(crate) fn indexed_subdirs(parent: &Path, prefix: &str) -> Vec<(u32, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(num) = numeric_suffix(name, prefix) else {
                continue;
            };
            if entry.path().is_dir() {
                out.push((num, entry.path()));
            }
        }
    }
    out.sort_by_key(|(n, _)| *n);
    out
}

/// Liste les fichiers `<prefix><entier><suffix>` triés par l'entier numérique.
pub(crate) fn indexed_files(parent: &Path, prefix: &str, suffix: &str) -> Vec<(u32, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(mid) = name
                .strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(suffix))
            else {
                continue;
            };
            let digits_only = !mid.is_empty() && mid.bytes().all(|b| b.is_ascii_digit());
            if let (true, Ok(n)) = (digits_only, mid.parse::<u32>()) {
                out.push((n, entry.path()));
            }
        }
    }
    out.sort_by_key(|(n, _)| *n);
    out
}

fn numeric_suffix(name: &str, prefix: &str) -> Option<u32> {
    let rest = name.strip_prefix(prefix)?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<u32>().ok()
}

/// Liste tous les sous-dossiers triés par nom (`(nom, chemin)`).
pub(crate) fn named_subdirs(parent: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() {
                out.push((name, entry.path()));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub(crate) fn parse_uevent(content: &str) -> BTreeMap<String, String> {
    content
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

pub(crate) fn millideg_to_c(millic: i64) -> f64 {
    millic as f64 / 1000.0
}

pub(crate) fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
