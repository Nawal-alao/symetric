//! `sym-hal` — Couche d'abstraction matérielle de **symetric**.
//!
//! Garanties de conception :
//! - **100 % lecture seule** : ce crate ne contient AUCUN appel `fs::write`, `OpenOptions`
//!   en écriture, ni `remove_file` hors générateur de fixtures de test.
//! - Les puces `hwmon` sont identifiées par leur fichier `name`, JAMAIS par leur numéro
//!   (`hwmon0` n'est pas toujours `coretemp`).
//! - Les batteries de périphériques (`scope = Device`, ex. souris) sont exclues des
//!   batteries système.
//! - Tous les chemins passent par `HalPaths` : les tests et le smoke-test CI utilisent
//!   une fausse arborescence `/sys` et `/proc`, jamais les capteurs de la machine hôte.

mod cpu;
mod lighting;
mod memory;
mod power;
mod sysfs;
mod thermal;

#[cfg(any(test, feature = "test-fixtures"))]
pub mod fixtures;

pub use cpu::{CpuFreqInfo, CpuInfo, CpuTopology, FreqStats, ThrottleStats};
pub use lighting::{BacklightInfo, LightingInfo};
pub use memory::MemoryInfo;
pub use power::{BatteryInfo, PowerInfo, PowerSource};
pub use thermal::{CoreTemp, FanInfo, HwmonChipInfo, ThermalInfo};

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DmiInfo {
    pub product_name: Option<String>,
    pub sys_vendor: Option<String>,
    pub bios_version: Option<String>,
}

use serde::Serialize;

impl DmiInfo {
    pub fn is_macbookpro12_1(&self) -> bool {
        self.product_name.as_deref() == Some("MacBookPro12,1")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HardwareSnapshot {
    pub dmi: DmiInfo,
    pub cpu: CpuInfo,
    pub thermal: ThermalInfo,
    pub power: PowerInfo,
    pub lighting: LightingInfo,
    pub memory: Option<MemoryInfo>,
    pub hwmon_chips: Vec<HwmonChipInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HalPaths {
    pub sys_root: PathBuf,
    pub proc_root: PathBuf,
}

impl Default for HalPaths {
    fn default() -> Self {
        Self {
            sys_root: PathBuf::from("/sys"),
            proc_root: PathBuf::from("/proc"),
        }
    }
}

/// Point d'entrée principal de lecture matérielle.
#[derive(Debug, Clone)]
pub struct Hal {
    paths: HalPaths,
}

impl Default for Hal {
    fn default() -> Self {
        Self::system()
    }
}

impl Hal {
    pub fn system() -> Self {
        Self::new(HalPaths::default())
    }

    pub fn new(paths: HalPaths) -> Self {
        Self { paths }
    }

    pub fn from_roots(sys_root: impl Into<PathBuf>, proc_root: impl Into<PathBuf>) -> Self {
        Self::new(HalPaths {
            sys_root: sys_root.into(),
            proc_root: proc_root.into(),
        })
    }

    pub fn paths(&self) -> &HalPaths {
        &self.paths
    }

    fn sys(&self) -> &Path {
        &self.paths.sys_root
    }

    fn procfs(&self) -> &Path {
        &self.paths.proc_root
    }

    pub fn dmi(&self) -> DmiInfo {
        let base = self.sys().join("class/dmi/id");
        DmiInfo {
            product_name: sysfs::read_trim(&base.join("product_name")),
            sys_vendor: sysfs::read_trim(&base.join("sys_vendor")),
            bios_version: sysfs::read_trim(&base.join("bios_version")),
        }
    }

    pub fn thermal(&self) -> ThermalInfo {
        thermal::read_thermal(self.sys())
    }

    pub fn power(&self) -> PowerInfo {
        power::read_power(self.sys())
    }

    pub fn cpu_freq(&self) -> CpuFreqInfo {
        cpu::read_cpu_freq(self.sys())
    }

    pub fn cpu(&self) -> CpuInfo {
        cpu::read_cpu_info(self.sys(), self.procfs())
    }

    pub fn memory(&self) -> Option<MemoryInfo> {
        memory::read_memory(self.sys(), self.procfs())
    }

    pub fn snapshot(&self) -> HardwareSnapshot {
        HardwareSnapshot {
            dmi: self.dmi(),
            cpu: self.cpu(),
            thermal: self.thermal(),
            power: self.power(),
            lighting: lighting::read_lighting(self.sys()),
            memory: self.memory(),
            hwmon_chips: thermal::list_hwmon(self.sys()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn fake_sys_reads_everything_by_name_not_hwmon_number() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fixtures::write_macbook_fixture(tmp.path());
        let hal = Hal::from_roots(tmp.path().join("sys"), tmp.path().join("proc"));
        let snap = hal.snapshot();

        assert!(snap.dmi.is_macbookpro12_1());
        assert_eq!(snap.cpu.topology.logical_cpus, 4);
        assert_eq!(snap.cpu.topology.physical_cores, 2);
        assert_eq!(snap.cpu.topology.threads_per_core, 2);
        assert_eq!(
            snap.cpu.model_name.as_deref(),
            Some("Intel(R) Core(TM) i5-5257U CPU @ 2.70GHz")
        );

        // Coretemp est volontairement en hwmon7, applesmc en hwmon3, pch en hwmon9.
        assert_eq!(snap.thermal.cpu_temp_source, "coretemp");
        assert_eq!(snap.thermal.package_c, Some(65.0));
        assert_eq!(snap.thermal.core_max_c, Some(64.0));
        assert_eq!(snap.thermal.cores.len(), 2);
        assert_eq!(snap.thermal.package_crit_c, Some(100.0));
        assert_eq!(snap.thermal.pch_c, Some(66.5));
        assert_eq!(snap.thermal.pch_chip.as_deref(), Some("pch_wildcat_point"));

        assert_eq!(snap.thermal.fans.len(), 1);
        let fan = &snap.thermal.fans[0];
        assert_eq!(fan.chip, "applesmc");
        assert_eq!(fan.rpm, Some(6100));
        assert_eq!(fan.min_rpm, Some(1299));
        assert_eq!(fan.max_rpm, Some(6199));
        assert_eq!(fan.pwm_enable, Some(2));

        // Fréquences demandée vs effective distinctes.
        let req = snap.cpu.freq.requested.expect("requested freq");
        let eff = snap.cpu.freq.effective.expect("effective freq");
        assert_eq!(req.min_mhz, 2700);
        assert_eq!(req.avg_mhz, 2875);
        assert_eq!(eff.avg_mhz, 2675);
        assert_eq!(snap.cpu.freq.no_turbo, Some(false));
        assert_eq!(snap.cpu.freq.available_governors.len(), 6);

        // Batterie souris exclue, vraie batterie lue avec santé calculée depuis charge_*.
        assert_eq!(snap.power.power_source, PowerSource::Ac);
        assert_eq!(snap.power.batteries.len(), 1);
        assert_eq!(
            snap.power.excluded_device_batteries,
            vec!["hidpp_battery_0"]
        );
        let bat = &snap.power.batteries[0];
        assert_eq!(bat.name, "BAT0");
        assert_eq!(bat.capacity_pct, Some(82));
        assert_eq!(bat.health_pct, Some(57.0));
        assert_eq!(bat.cycle_count, Some(1767));

        // Rétroéclairage et LED clavier.
        assert_eq!(
            snap.lighting.backlight.as_ref().map(|b| b.max_brightness),
            Some(1388)
        );
        assert_eq!(snap.lighting.keyboard_brightness_pct, Some(19.6));

        // Mémoire et zram.
        let mem = snap.memory.expect("meminfo");
        assert!(
            mem.used_mib.partial_cmp(&0.0) == Some(core::cmp::Ordering::Greater)
                && mem.used_mib.partial_cmp(&mem.total_mib) == Some(core::cmp::Ordering::Less)
        );
        assert!(mem.zram_orig_mib.is_some());

        // Pas de code d'écriture /sys dans les sources de production de sym-hal.
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for entry in fs::read_dir(&src_dir).expect("src dir").flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("rs") {
                continue;
            }
            if p.file_name().and_then(|s| s.to_str()) == Some("lib.rs") {
                continue; // lib.rs contient ce test
            }
            if p.file_name().and_then(|s| s.to_str()) == Some("fixtures.rs") {
                continue; // générateur de fixtures uniquement (feature test-fixtures)
            }
            let code = fs::read_to_string(&p).expect("read rs");
            assert!(
                !code.contains("fs::write") && !code.contains("OpenOptions"),
                "écriture suspecte détectée dans {}",
                p.display()
            );
        }
    }

    #[test]
    fn battery_falls_back_to_uevent_and_energy_fields() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fixtures::write_macbook_fixture(tmp.path());
        let sys = tmp.path().join("sys");
        let bat_dir = sys.join("class/power_supply/BAT0");
        for name in [
            "capacity",
            "charge_full",
            "charge_full_design",
            "status",
            "cycle_count",
        ] {
            fs::remove_file(bat_dir.join(name)).expect("remove attr");
        }
        fs::write(
            bat_dir.join("uevent"),
            "POWER_SUPPLY_TYPE=Battery\nPOWER_SUPPLY_CAPACITY=41\nPOWER_SUPPLY_STATUS=Discharging\n\
             POWER_SUPPLY_ENERGY_FULL=38000000\nPOWER_SUPPLY_ENERGY_FULL_DESIGN=76000000\n\
             POWER_SUPPLY_ENERGY_NOW=15000000\nPOWER_SUPPLY_CYCLE_COUNT=900\n",
        )
        .expect("write uevent");
        // Périphérique sans fichier scope mais avec scope dans uevent : doit être exclu aussi.
        fs::write(
            sys.join("class/power_supply/hidpp_battery_0/uevent"),
            "POWER_SUPPLY_TYPE=Battery\nPOWER_SUPPLY_SCOPE=Device\n",
        )
        .expect("write mouse uevent");
        fs::remove_file(sys.join("class/power_supply/hidpp_battery_0/scope")).expect("rm scope");

        let hal = Hal::from_roots(&sys, tmp.path().join("proc"));
        let power = hal.power();
        assert_eq!(power.batteries.len(), 1);
        assert_eq!(power.excluded_device_batteries, vec!["hidpp_battery_0"]);
        let bat = &power.batteries[0];
        assert_eq!(bat.capacity_pct, Some(41));
        assert_eq!(bat.health_pct, Some(50.0));
        assert_eq!(bat.energy_full_wh, Some(38.0));
        assert_eq!(bat.energy_now_wh, Some(15.0));
        assert_eq!(bat.cycle_count, Some(900));
    }

    #[test]
    fn thermal_zone_fallback_and_missing_sensors_are_safe() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let sys = tmp.path().join("sys");
        let procfs = tmp.path().join("proc");
        fs::create_dir_all(sys.join("class/thermal/thermal_zone0")).expect("mkdir tz");
        fs::write(
            sys.join("class/thermal/thermal_zone0/type"),
            "x86_pkg_temp\n",
        )
        .expect("type");
        fs::write(sys.join("class/thermal/thermal_zone0/temp"), "54321\n").expect("temp");
        fs::create_dir_all(&procfs).expect("proc");

        let hal = Hal::from_roots(&sys, &procfs);
        let t = hal.thermal();
        assert_eq!(t.package_c, Some(54.321));
        assert_eq!(t.cpu_temp_source, "thermal_zone:x86_pkg_temp");
        assert_eq!(t.pch_c, None);
        assert!(t.fans.is_empty());
        assert_eq!(hal.power().power_source, PowerSource::Unknown);
        assert!(hal.memory().is_none());

        // Valeurs illisibles : pas de panique, valeurs à None.
        fs::write(sys.join("class/thermal/thermal_zone0/temp"), "garbage\n").expect("bad temp");
        assert_eq!(hal.thermal().package_c, None);
    }

    #[test]
    fn battery_without_scope_is_system_battery_and_battery_source_selected() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fixtures::write_macbook_fixture(tmp.path());
        let sys = tmp.path().join("sys");
        fixtures::set_ac_online(&sys, false);
        let hal = Hal::from_roots(&sys, tmp.path().join("proc"));
        assert_eq!(hal.power().power_source, PowerSource::Battery);
        assert_eq!(hal.power().batteries.len(), 1);
    }

    #[test]
    fn lexical_vs_numeric_sorting_of_cpus() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let sys = tmp.path().join("sys");
        for (cpu, khz) in [(0u32, 1_000_000u64), (2, 2_000_000), (10, 3_000_000)] {
            let dir = sys.join(format!("devices/system/cpu/cpu{cpu}/cpufreq"));
            fs::create_dir_all(&dir).expect("mkdir");
            fs::write(dir.join("scaling_cur_freq"), format!("{khz}")).expect("freq");
            fs::create_dir_all(sys.join(format!("devices/system/cpu/cpu{cpu}/topology")))
                .expect("mkdir topology");
            fs::write(
                sys.join(format!("devices/system/cpu/cpu{cpu}/topology/core_id")),
                cpu.to_string(),
            )
            .expect("core_id");
        }
        let hal = Hal::from_roots(&sys, tmp.path().join("proc"));
        assert_eq!(hal.cpu_freq().requested.map(|f| f.min_mhz), Some(1000));
        assert_eq!(hal.cpu_freq().requested.map(|f| f.max_mhz), Some(3000));
        assert_eq!(hal.cpu().topology.logical_cpus, 3);
        assert_eq!(hal.cpu().topology.physical_cores, 3);
    }
}
