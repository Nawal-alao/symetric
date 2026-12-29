//! Tests hermétiques du mode `apply` (compilés uniquement avec `--features apply`).
//!
//! Tous ces tests travaillent sur un faux `/sys` dans un `tempdir` : aucun accès root,
//! aucune écriture sur le vrai `/sys` de la machine.

#![cfg(feature = "apply")]

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use sym_hal::fixtures::{self, FIXTURE_APPLESMC_DIR};
use symd::{DaemonError, RunOptions, parse_args, run};

fn read_str(p: &Path) -> String {
    fs::read_to_string(p)
        .expect("lecture fichier faux sysfs")
        .trim()
        .to_owned()
}

fn smc_dir(sys: &Path) -> PathBuf {
    sys.join("class/hwmon").join(FIXTURE_APPLESMC_DIR)
}

fn apply_opts(sys: &Path, procfs: &Path) -> RunOptions {
    RunOptions {
        sys_root: sys.to_path_buf(),
        proc_root: procfs.to_path_buf(),
        once: true,
        json: true,
        dry_run_flag: false,
        apply_flag: true,
        ..RunOptions::default()
    }
}

fn setup_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    let procfs = tmp.path().join("proc");
    (tmp, sys, procfs)
}

#[test]
fn real_sys_requires_confirm_flag_and_root() {
    let tmp = tempfile::tempdir().expect("tempdir");
    // sys_root = "/sys" (le vrai !) sans --confirm-real-sys -> refus immédiat, 0 écriture.
    let opts = apply_opts(Path::new("/sys"), &tmp.path().join("proc"));
    let mut out = Vec::new();
    let err = run(opts, |_| {}, &mut |l| out.push(l.to_owned())).expect_err("refusé");
    assert_eq!(err.exit_code(), 3);
    assert!(matches!(err, DaemonError::ApplyRefused));
    assert!(out.is_empty());
}

#[test]
fn confirm_real_sys_flag_parsed_and_rejected_inline_value() {
    let ParseOutcome::Run(opts) = parse_args(["--apply", "--confirm-real-sys"]).expect("parse")
    else {
        panic!("expected Run");
    };
    assert!(opts.apply_flag && opts.confirm_real_sys && !opts.dry_run_flag);
    assert!(parse_args(["--confirm-real-sys=1"]).is_err());
}

use symd::ParseOutcome;

#[test]
fn apply_writes_every_policy_reads_back_and_never_touches_epp() {
    let (_tmp, sys, procfs) = setup_fixture();
    // Ajouter cpu1, cpu2, cpu3 avec leurs propres policies (comme sur intel_cpufreq Broadwell).
    for i in 1..4u32 {
        let d = sys.join(format!("devices/system/cpu/cpu{i}/cpufreq"));
        fs::create_dir_all(&d).expect("mkdir policy");
        fs::write(d.join("scaling_driver"), "intel_cpufreq\n").expect("write");
        fs::write(d.join("scaling_governor"), "schedutil\n").expect("write");
        fs::write(
            d.join("scaling_available_governors"),
            "conservative ondemand userspace powersave performance schedutil\n",
        )
        .expect("write");
    }
    // cpu2 n'annonce PAS 'performance' dans scaling_available_governors -> doit être ignoré honnêtement.
    fs::write(
        sys.join("devices/system/cpu/cpu2/cpufreq/scaling_available_governors"),
        "conservative ondemand powersave schedutil\n",
    )
    .expect("write");

    let epp_path = sys.join("devices/system/cpu/cpu0/cpufreq/energy_performance_preference");
    assert_eq!(read_str(&epp_path), "balance_performance");

    let mut opts = apply_opts(&sys, &procfs);
    opts.profile = Some("performance".to_owned()); // gouverneur AC = "performance"

    // On vérifie l'état DURANT le tick 0 via un rapport JSON, puis la restauration après retour.
    let mut lines = Vec::new();
    run(opts, |_| {}, &mut |l| lines.push(l.to_owned())).expect("apply OK");
    assert_eq!(lines.len(), 1);
    let v: Value = serde_json::from_str(&lines[0]).expect("json valide");
    assert_eq!(v["mode"], "apply");
    assert_eq!(v["dry_run"], false);

    // Toutes les policies sont rapportées ; cpu0/cpu1/cpu3 appliquées et vérifiées, cpu2 refusée proprement.
    let govs = v["apply"]["governors"]
        .as_array()
        .expect("tableau governors");
    assert_eq!(govs.len(), 4);
    for g in govs {
        let policy = g["policy"].as_str().unwrap_or_default();
        if policy == "cpu2/cpufreq" {
            assert_eq!(g["written"], false);
            assert_eq!(g["after"], "schedutil");
        } else {
            assert_eq!(g["after"], "performance");
            assert_eq!(g["verified"], true);
        }
    }

    // EPP n'a jamais été touché.
    assert_eq!(read_str(&epp_path), "balance_performance");

    // En sortie de run(), la garde Drop a systématiquement restauré pwm1_enable = 2 (auto SMC).
    assert_eq!(read_str(&smc_dir(&sys).join("pwm1_enable")), "2");
    assert_eq!(v["apply"]["pwm_enable_after"], 1);
    assert_eq!(v["apply"]["fan_manual_active"], true);

    // Cible RPM bornée [fan1_min, fan1_max].
    let target_after: u32 = read_str(&smc_dir(&sys).join("fan1_target"))
        .parse()
        .unwrap();
    assert!((1299..=6199).contains(&target_after));
}

#[test]
fn apply_turbo_no_turbo_only_when_file_exists_and_battery_saver() {
    let (_tmp, sys, procfs) = setup_fixture();
    fs::write(sys.join("class/power_supply/ADP1/online"), "0\n").expect("write online");
    let no_turbo = sys.join("devices/system/cpu/intel_pstate/no_turbo");
    assert_eq!(read_str(&no_turbo), "0");

    let mut opts = apply_opts(&sys, &procfs);
    opts.profile = Some("battery_saver".to_owned());
    run(opts.clone(), |_| {}, &mut |_| {}).expect("apply OK");
    assert_eq!(read_str(&no_turbo), "1", "no_turbo=1 appliqué sur batterie");

    // Sans fichier no_turbo : jamais recréé ni supposé.
    fs::remove_file(&no_turbo).expect("rm no_turbo");
    let mut lines = Vec::new();
    run(opts, |_| {}, &mut |l| lines.push(l.to_owned())).expect("apply OK sans no_turbo");
    assert!(!no_turbo.exists(), "no_turbo absent ne doit pas être créé");
    let v: Value = serde_json::from_str(&lines[0]).expect("json");
    assert_eq!(v["apply"]["no_turbo_written"], false);
    assert!(v["apply"]["no_turbo_after"].is_null());
}

#[test]
fn apply_fan_stays_manual_between_ticks_and_restores_auto_on_exit() {
    let (_tmp, sys, procfs) = setup_fixture();
    let pwm_path = smc_dir(&sys).join("pwm1_enable");
    let mut opts = apply_opts(&sys, &procfs);
    opts.once = false;
    opts.max_ticks = Some(3);
    opts.interval_override_ms = Some(50);

    let pwm_in_sleep = pwm_path.clone();
    let mut lines = Vec::new();
    run(
        opts,
        move |_| {
            // Entre deux cycles, symd est toujours en contrôle manuel (pwm1_enable=1).
            assert_eq!(
                read_str(&pwm_in_sleep),
                "1",
                "manuel actif pendant la boucle"
            );
        },
        &mut |l| lines.push(l.to_owned()),
    )
    .expect("apply boucle OK");
    assert_eq!(lines.len(), 3, "3 rapports émis pour 3 cycles");

    assert_eq!(
        read_str(&pwm_path),
        "2",
        "retour auto SMC garanti à la sortie"
    );
}

#[test]
fn apply_fan_restores_auto_even_on_mid_loop_write_error() {
    let (_tmp, sys, procfs) = setup_fixture();
    let smc = smc_dir(&sys);
    let target_path = smc.join("fan1_target");
    let pwm_path = smc.join("pwm1_enable");

    let mut opts = apply_opts(&sys, &procfs);
    opts.once = false;
    opts.max_ticks = Some(5);
    opts.interval_override_ms = Some(50);

    let mut lines = Vec::new();
    let res = run(
        opts,
        move |_| {
            // Après le tick 0 (qui passe en manuel avec succès), on casse fan1_target
            // en le remplaçant par un dossier -> fs::write échouera (EISDIR) même en root.
            let _ = fs::remove_file(&target_path);
            let _ = fs::create_dir(&target_path);
        },
        &mut |l| lines.push(l.to_owned()),
    );

    let err = res.expect_err("erreur d'écriture attendue au cycle 1");
    assert_eq!(err.exit_code(), 1);
    assert!(matches!(err, DaemonError::ApplyFailed(_)));
    assert_eq!(lines.len(), 1, "seul le cycle 0 a pu être émis");
    assert_eq!(
        read_str(&pwm_path),
        "2",
        "Drop a restauré pwm1_enable=2 malgré l'erreur de consigne RPM"
    );
}

#[test]
fn apply_never_fights_hardware_smc_critical() {
    let (_tmp, sys, procfs) = setup_fixture();
    let ct_temp1 = sys.join("class/hwmon").join("hwmon7").join("temp1_input");
    // Vérifier où est coretemp (FIXTURE_CORETEMP_DIR = hwmon7 normalement, retrouver par name).
    let coretemp_input = find_coretemp_input(&sys).unwrap_or(ct_temp1);
    let smc = smc_dir(&sys);
    let pwm_path = smc.join("pwm1_enable");

    // Cas 1 : déjà critique matériel au démarrage -> jamais passé en manuel, rendu auto.
    assert_eq!(read_str(&coretemp_input), "65000");
    fs::write(&coretemp_input, "101000\n").expect("write 101 C");
    let mut opts = apply_opts(&sys, &procfs);
    let mut lines = Vec::new();
    run(opts.clone(), |_| {}, &mut |l| lines.push(l.to_owned())).expect("apply OK");
    assert_eq!(lines.len(), 1);
    let v: Value = serde_json::from_str(&lines[0]).expect("json");
    assert_eq!(v["apply"]["fan_released_to_auto"], true);
    assert_eq!(v["apply"]["fan_manual_active"], false);
    assert_eq!(v["apply"]["pwm_enable_after"], 2);
    assert_eq!(read_str(&pwm_path), "2");

    // Cas 2 : démarre frais (passe en manuel au tick 0), devient critique matériel pendant le sommeil.
    fs::write(&coretemp_input, "65000\n").expect("write 65 C");
    opts.once = false;
    opts.max_ticks = Some(5);
    opts.interval_override_ms = Some(50);
    let mut lines2 = Vec::new();
    run(
        opts,
        |_| {
            fs::write(&coretemp_input, "101000\n").expect("write 101 C");
        },
        &mut |l| lines2.push(l.to_owned()),
    )
    .expect("apply OK après libération critique");
    assert_eq!(lines2.len(), 2, "arrêt propre après tick de secours");
    let v0: Value = serde_json::from_str(&lines2[0]).expect("json 0");
    let v1: Value = serde_json::from_str(&lines2[1]).expect("json 1");
    assert_eq!(v0["apply"]["fan_manual_active"], true);
    assert_eq!(v1["apply"]["fan_released_to_auto"], true);
    assert_eq!(v1["apply"]["pwm_enable_after"], 2);
    assert_eq!(read_str(&pwm_path), "2");
}

fn find_coretemp_input(sys: &Path) -> Option<PathBuf> {
    for entry in fs::read_dir(sys.join("class/hwmon")).ok()?.flatten() {
        let d = entry.path();
        if read_str(&d.join("name")) == "coretemp" {
            return Some(d.join("temp1_input"));
        }
    }
    None
}

#[test]
fn apply_refuses_if_fan_already_manual_or_pwm_missing() {
    let (_tmp, sys, procfs) = setup_fixture();
    let pwm_path = smc_dir(&sys).join("pwm1_enable");

    fs::write(&pwm_path, "1\n").expect("write pwm=1");
    let opts = apply_opts(&sys, &procfs);
    let err = run(opts.clone(), |_| {}, &mut |_| {}).expect_err("refus si déjà manuel");
    assert_eq!(err.exit_code(), 3);
    assert_eq!(
        read_str(&pwm_path),
        "1",
        "pwm1_enable d'origine non touché en cas de refus"
    );

    fs::remove_file(&pwm_path).expect("rm pwm");
    let err = run(opts, |_| {}, &mut |_| {}).expect_err("refus si pwm absent");
    assert_eq!(err.exit_code(), 3);
}

#[test]
fn apply_still_refuses_dry_run_false_in_non_apply_runs() {
    let (_tmp, sys, procfs) = setup_fixture();
    let cfg_path = sys.parent().unwrap().join("bad.toml");
    fs::write(&cfg_path, "dry_run = false\n").expect("write toml");
    let mut opts = apply_opts(&sys, &procfs);
    opts.apply_flag = false;
    opts.dry_run_flag = true;
    opts.config_path = Some(cfg_path);
    let err = run(opts, |_| {}, &mut |_| {}).expect_err("dry_run=false refusé hors apply");
    assert_eq!(err.exit_code(), 3);
}
