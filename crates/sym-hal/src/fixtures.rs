//! Générateurs de fausses arborescences `/sys` et `/proc` pour les tests.
//!
//! Disponible uniquement avec `#[cfg(test)]` ou la feature `test-fixtures`
//! (activée en `dev-dependencies` par `symd` et `sym`, jamais en build release).
//!
//! Les numéros `hwmon` sont volontairement mélangés pour vérifier que le code
//! identifie les puces par `name` et non par numéro.

use std::fs;
use std::io;
use std::path::Path;

pub const FIXTURE_CORETEMP_DIR: &str = "hwmon7";
pub const FIXTURE_APPLESMC_DIR: &str = "hwmon3";
pub const FIXTURE_PCH_DIR: &str = "hwmon9";

fn write_file(path: &Path, content: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)
}

fn w(path: &Path, content: &str) {
    write_file(path, content).expect("écriture fixture");
}

/// Écrit une fausse machine MacBookPro12,1 complète sous `root/sys` et `root/proc`.
pub fn write_macbook_fixture(root: &Path) {
    let sys = root.join("sys");
    let procfs = root.join("proc");

    // DMI
    w(&sys.join("class/dmi/id/product_name"), "MacBookPro12,1\n");
    w(&sys.join("class/dmi/id/sys_vendor"), "Apple Inc.\n");
    w(
        &sys.join("class/dmi/id/bios_version"),
        "MBP121.88Z.0178.B00\n",
    );

    // CPU : 2 cœurs physiques, 4 threads (cpu0+cpu2 = core 0, cpu1+cpu3 = core 1).
    let cur_freqs = [2_700_000u64, 2_800_000, 2_900_000, 3_100_000];
    let eff_freqs = [2_600_000u64, 2_650_000, 2_700_000, 2_750_000];
    for cpu in 0..4u32 {
        let base = sys.join(format!("devices/system/cpu/cpu{cpu}"));
        let core_id = if cpu == 1 || cpu == 3 { 1 } else { 0 };
        w(&base.join("topology/core_id"), &format!("{core_id}\n"));
        w(&base.join("topology/physical_package_id"), "0\n");
        w(
            &base.join("cpufreq/scaling_cur_freq"),
            &format!("{}\n", cur_freqs[cpu as usize]),
        );
        w(
            &base.join("cpufreq/cpuinfo_avg_freq"),
            &format!("{}\n", eff_freqs[cpu as usize]),
        );
        w(
            &base.join("thermal_throttle/package_throttle_total_time_ms"),
            "2802\n",
        );
        w(
            &base.join("thermal_throttle/package_throttle_count"),
            "2802\n",
        );
        w(
            &base.join("thermal_throttle/core_throttle_total_time_ms"),
            &format!("{}\n", 1200 * (cpu + 1)),
        );
    }

    let gov0 = sys.join("devices/system/cpu/cpu0/cpufreq");
    w(&gov0.join("scaling_driver"), "intel_cpufreq\n");
    w(&gov0.join("scaling_governor"), "schedutil\n");
    w(
        &gov0.join("scaling_available_governors"),
        "conservative ondemand userspace powersave performance schedutil\n",
    );
    w(&gov0.join("cpuinfo_min_freq"), "500000\n");
    w(&gov0.join("cpuinfo_max_freq"), "3100000\n");
    w(&gov0.join("scaling_min_freq"), "500000\n");
    w(&gov0.join("scaling_max_freq"), "3100000\n");
    w(
        &gov0.join("energy_performance_preference"),
        "balance_performance\n",
    );

    w(&sys.join("devices/system/cpu/intel_pstate/no_turbo"), "0\n");
    w(
        &sys.join("devices/system/cpu/intel_pstate/max_perf_pct"),
        "100\n",
    );

    w(
        &procfs.join("cpuinfo"),
        "processor\t: 0\nmodel name\t: Intel(R) Core(TM) i5-5257U CPU @ 2.70GHz\n\
         processor\t: 1\nmodel name\t: Intel(R) Core(TM) i5-5257U CPU @ 2.70GHz\n",
    );

    // hwmon mélangés : hwmon3 = applesmc, hwmon7 = coretemp, hwmon9 = PCH, autres = batteries.
    w(&sys.join("class/hwmon/hwmon0/name"), "BAT0\n");
    w(&sys.join("class/hwmon/hwmon1/name"), "ADP1\n");
    w(&sys.join("class/hwmon/hwmon4/name"), "hidpp_battery_0\n");

    let smc = sys.join(format!("class/hwmon/{FIXTURE_APPLESMC_DIR}"));
    w(&smc.join("name"), "applesmc\n");
    w(&smc.join("fan1_input"), "6100\n");
    w(&smc.join("fan1_label"), "Right Side\n");
    w(&smc.join("fan1_min"), "1299\n");
    w(&smc.join("fan1_max"), "6199\n");
    w(&smc.join("fan1_target"), "6150\n");
    w(&smc.join("pwm1_enable"), "2\n");

    let ct = sys.join(format!("class/hwmon/{FIXTURE_CORETEMP_DIR}"));
    w(&ct.join("name"), "coretemp\n");
    w(&ct.join("temp1_label"), "Package id 0\n");
    w(&ct.join("temp1_input"), "65000\n");
    w(&ct.join("temp1_crit"), "100000\n");
    w(&ct.join("temp2_label"), "Core 0\n");
    w(&ct.join("temp2_input"), "62000\n");
    w(&ct.join("temp3_label"), "Core 1\n");
    w(&ct.join("temp3_input"), "64000\n");

    let pch = sys.join(format!("class/hwmon/{FIXTURE_PCH_DIR}"));
    w(&pch.join("name"), "pch_wildcat_point\n");
    w(&pch.join("temp1_input"), "66500\n");

    // Zones thermiques présentes aussi (ne doivent PAS écraser coretemp).
    w(
        &sys.join("class/thermal/thermal_zone0/type"),
        "x86_pkg_temp\n",
    );
    w(&sys.join("class/thermal/thermal_zone0/temp"), "88000\n");

    // Alimentation : secteur branché, batterie système BAT0 sans scope, souris scope=Device.
    w(&sys.join("class/power_supply/ADP1/type"), "Mains\n");
    w(&sys.join("class/power_supply/ADP1/online"), "1\n");

    let bat = sys.join("class/power_supply/BAT0");
    w(&bat.join("type"), "Battery\n");
    w(&bat.join("status"), "Discharging\n");
    w(&bat.join("capacity"), "82\n");
    w(&bat.join("cycle_count"), "1767\n");
    w(&bat.join("model_name"), "bq20z451\n");
    w(&bat.join("manufacturer"), "SMP\n");
    w(&bat.join("temp"), "295\n");
    w(&bat.join("charge_now"), "3100000\n");
    w(&bat.join("charge_full"), "3740000\n");
    w(&bat.join("charge_full_design"), "6559000\n");
    w(&bat.join("voltage_now"), "11660000\n");

    let mouse = sys.join("class/power_supply/hidpp_battery_0");
    w(&mouse.join("type"), "Battery\n");
    w(&mouse.join("scope"), "Device\n");
    w(&mouse.join("capacity"), "77\n");
    w(&mouse.join("status"), "Discharging\n");

    // Éclairage.
    w(
        &sys.join("class/backlight/intel_backlight/brightness"),
        "700\n",
    );
    w(
        &sys.join("class/backlight/intel_backlight/max_brightness"),
        "1388\n",
    );
    w(
        &sys.join("class/leds/smc::kbd_backlight/brightness"),
        "50\n",
    );
    w(
        &sys.join("class/leds/smc::kbd_backlight/max_brightness"),
        "255\n",
    );

    // zram et mémoire.
    w(
        &sys.join("block/zram0/mm_stat"),
        "651360000 312475648 320000000 0 400000000 0 0 0\n",
    );
    w(
        &procfs.join("meminfo"),
        "MemTotal:        8015000 kB\nMemFree:         1200000 kB\nMemAvailable:    3656000 kB\n\
         Buffers:          150000 kB\nCached:          3200000 kB\nSwapCached:            0 kB\n\
         SwapTotal:       8015000 kB\nSwapFree:        7900000 kB\n",
    );
    w(
        &procfs.join("pressure/memory"),
        "some avg10=0.00 avg60=0.00 avg300=0.00 total=12345\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=123\n",
    );
}

pub fn set_ac_online(sys_root: &Path, online: bool) {
    w(
        &sys_root.join("class/power_supply/ADP1/online"),
        if online { "1\n" } else { "0\n" },
    );
}

pub fn set_package_temp_c(sys_root: &Path, temp_c: f64) {
    let milli = (temp_c * 1000.0).round() as i64;
    w(
        &sys_root.join(format!("class/hwmon/{FIXTURE_CORETEMP_DIR}/temp1_input")),
        &format!("{milli}\n"),
    );
}

pub fn set_core_temps_c(sys_root: &Path, core0_c: f64, core1_c: f64) {
    let m0 = (core0_c * 1000.0).round() as i64;
    let m1 = (core1_c * 1000.0).round() as i64;
    let base = sys_root.join(format!("class/hwmon/{FIXTURE_CORETEMP_DIR}"));
    w(&base.join("temp2_input"), &format!("{m0}\n"));
    w(&base.join("temp3_input"), &format!("{m1}\n"));
}

pub fn set_pch_temp_c(sys_root: &Path, temp_c: f64) {
    let milli = (temp_c * 1000.0).round() as i64;
    w(
        &sys_root.join(format!("class/hwmon/{FIXTURE_PCH_DIR}/temp1_input")),
        &format!("{milli}\n"),
    );
}
