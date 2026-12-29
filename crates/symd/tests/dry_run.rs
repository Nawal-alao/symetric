use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use sym_hal::fixtures::{self, FIXTURE_CORETEMP_DIR};
use symd::{DaemonError, RunOptions, parse_args, parse_config_str, run};

fn fixture_options(sys: &Path, procfs: &Path) -> RunOptions {
    RunOptions {
        sys_root: sys.to_path_buf(),
        proc_root: procfs.to_path_buf(),
        once: true,
        json: true,
        dry_run_flag: true,
        ..RunOptions::default()
    }
}

fn run_json_lines(opts: RunOptions) -> (Result<(), DaemonError>, Vec<Value>) {
    let mut lines = Vec::new();
    let res = run(opts, |_| {}, &mut |s| lines.push(s.to_owned()));
    let parsed = lines
        .iter()
        .map(|l| serde_json::from_str::<Value>(l).expect("ligne JSON valide"))
        .collect();
    (res, parsed)
}

fn write_simple_test_config(path: &Path) {
    // Courbe linéaire simple : (40°C -> 20%) à (80°C -> 80%), pente 1.5 %/°C.
    let toml = r#"
dry_run = true
default_profile = "linear"

[profiles.linear.fan]
min_duty_pct = 20.0
max_duty_pct = 100.0
curve = [[40.0, 20.0], [80.0, 80.0]]
hysteresis_up_pct = 2.0
hysteresis_down_pct = 8.0
max_step_up_pct = 10.0
max_step_down_pct = 5.0
critical_temp_c = 95.0
critical_exit_temp_c = 85.0
pch_high_temp_c = 80.0
pch_high_min_duty_pct = 70.0
pch_critical_temp_c = 92.0
fail_safe_duty_pct = 75.0

[profiles.linear.governor]
ac = "schedutil"
battery = "powersave"
critical = "powersave"
"#;
    fs::write(path, toml).expect("write config");
}

#[test]
fn refuses_apply_and_conflicting_dry_run() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    let procfs = tmp.path().join("proc");

    let mut opts = fixture_options(&sys, &procfs);
    opts.dry_run_flag = false;
    opts.apply_flag = true;
    let mut emitted = 0usize;
    if cfg!(feature = "apply") {
        // Avec la feature `apply` compilée, `--apply` sur un faux /sys hermétique fonctionne
        // et restaure pwm1_enable=2 en sortie (testé en détail dans tests/apply.rs).
        run(opts.clone(), |_| {}, &mut |_| emitted += 1).expect("apply sur faux /sys accepté");
        assert!(emitted > 0);
        emitted = 0;
    } else {
        let err = run(opts.clone(), |_| {}, &mut |_| emitted += 1).expect_err("apply refusé");
        assert_eq!(err.exit_code(), 3);
    }

    opts.dry_run_flag = true;
    opts.apply_flag = true;
    let err = run(opts, |_| {}, &mut |_| emitted += 1).expect_err("conflit refusé");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(
        emitted, 0,
        "aucune sortie ne doit être émise en cas de refus"
    );
}

#[test]
fn refuses_config_dry_run_false_even_with_cli_dry_run_flag() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let cfg_path = tmp.path().join("bad.toml");
    fs::write(&cfg_path, "dry_run = false\n").expect("write toml");

    let mut opts = fixture_options(&tmp.path().join("sys"), &tmp.path().join("proc"));
    opts.config_path = Some(cfg_path);
    opts.dry_run_flag = true;
    let mut emitted = 0usize;
    let err = run(opts, |_| {}, &mut |_| emitted += 1).expect_err("dry_run=false doit être refusé");
    assert!(matches!(err, DaemonError::DryRunDisabled));
    assert_eq!(err.exit_code(), 3);
    assert_eq!(emitted, 0);
}

#[test]
fn dry_run_never_writes_sysfs_and_selects_governor_by_power_source() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    let procfs = tmp.path().join("proc");
    let governor_file = sys.join("devices/system/cpu/cpu0/cpufreq/scaling_governor");

    // Secteur branché -> schedutil.
    let (res, lines) = run_json_lines(fixture_options(&sys, &procfs));
    res.expect("run AC");
    assert_eq!(lines.len(), 1);
    let r = &lines[0];
    assert_eq!(r["mode"], "dry-run");
    assert_eq!(r["dry_run"], true);
    assert_eq!(r["power_source"], "ac");
    assert_eq!(r["sensors"]["package_c"], 65.0);
    assert_eq!(r["decision"]["governor"], "schedutil");
    assert_eq!(r["decision"]["governor_validated"], true);
    assert_eq!(r["decision"]["fan_duty_pct"], 45.38);

    // Sous-chaînes exactes également utilisées par les smoke-tests CI (binaire release).
    let raw = serde_json::to_string(r).expect("json");
    for needle in [
        "\"mode\":\"dry-run\"",
        "\"dry_run\":true",
        "\"power_source\":\"ac\"",
        "\"governor\":\"schedutil\"",
        "\"fan_duty_pct\":45.38",
    ] {
        assert!(
            raw.contains(needle),
            "sous-chaîne absente du JSON symd : {needle}"
        );
    }

    // Passage sur batterie -> propose powersave, mais NE MODIFIE PAS scaling_governor.
    fixtures::set_ac_online(&sys, false);
    let (res, lines) = run_json_lines(fixture_options(&sys, &procfs));
    res.expect("run BAT");
    let r = &lines[0];
    assert_eq!(r["power_source"], "battery");
    assert_eq!(r["decision"]["governor"], "powersave");
    assert_eq!(
        fs::read_to_string(&governor_file)
            .expect("read governor")
            .trim(),
        "schedutil",
        "le dry-run ne doit jamais écrire dans le faux sysfs non plus !"
    );
}

#[test]
fn asymmetric_hysteresis_and_slew_rates_across_ticks() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    let cfg_path = tmp.path().join("linear.toml");
    write_simple_test_config(&cfg_path);

    let opts = RunOptions {
        sys_root: sys.clone(),
        proc_root: tmp.path().join("proc"),
        config_path: Some(cfg_path),
        max_ticks: Some(5),
        once: false,
        json: true,
        interval_override_ms: Some(50),
        ..RunOptions::default()
    };

    // Séquence de températures APRÈS chaque sommeil (4 transitions pour 5 ticks).
    // T0 initial = 50 °C -> courbe 35 % (amorçage).
    fixtures::set_package_temp_c(&sys, 50.0);
    fixtures::set_core_temps_c(&sys, 47.0, 46.0);
    let script = [51.0, 60.0, 52.0, 45.0];
    let mut step = 0usize;
    let mut lines = Vec::new();
    run(
        opts,
        move |_| {
            let t = script[step];
            fixtures::set_package_temp_c(&sys, t);
            // Maintenir les cœurs à T - 3 °C pour que core_max ne perturbe pas le calcul.
            fixtures::set_core_temps_c(&sys, t - 3.0, t - 4.0);
            step += 1;
        },
        &mut |s| lines.push(s.to_owned()),
    )
    .expect("multi-tick run");

    assert_eq!(lines.len(), 5);
    let vals: Vec<Value> = lines
        .iter()
        .map(|l| serde_json::from_str(l).expect("json"))
        .collect();
    let duty = |i: usize| vals[i]["decision"]["fan_duty_pct"].as_f64().expect("duty");

    assert!((duty(0) - 35.0).abs() < 1e-6, "tick0 = {}", duty(0));
    // 51 °C -> cible 36.5 %, écart +1.5 < hysteresis_up_pct (2.0) => maintien 35.0.
    assert!(
        (duty(1) - 35.0).abs() < 1e-6,
        "tick1 montée bloquée = {}",
        duty(1)
    );
    // 60 °C -> cible 50.0 %, écart +15 mais max_step_up_pct = 10 => 35 + 10 = 45.0.
    assert!((duty(2) - 45.0).abs() < 1e-6, "tick2 slew up = {}", duty(2));
    // 52 °C -> cible 38.0 %, chute 7.0 < hysteresis_down_pct (8.0) => maintien 45.0.
    assert!(
        (duty(3) - 45.0).abs() < 1e-6,
        "tick3 descente retardée = {}",
        duty(3)
    );
    // 45 °C -> cible 27.5 %, chute 17.5 > 8.0 mais max_step_down_pct = 5 => 45 - 5 = 40.0.
    assert!(
        (duty(4) - 40.0).abs() < 1e-6,
        "tick4 slew down = {}",
        duty(4)
    );
}

#[test]
fn critical_guard_latches_and_exits_smoothly() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    let cfg_path = tmp.path().join("linear.toml");
    write_simple_test_config(&cfg_path);

    let opts = RunOptions {
        sys_root: sys.clone(),
        proc_root: tmp.path().join("proc"),
        config_path: Some(cfg_path),
        max_ticks: Some(4),
        once: false,
        json: true,
        interval_override_ms: Some(50),
        ..RunOptions::default()
    };

    // T0 = 50 °C -> 35 %.
    fixtures::set_package_temp_c(&sys, 50.0);
    fixtures::set_core_temps_c(&sys, 50.0, 50.0);
    // 1: CPU 96 °C (>= 95 critique) -> 100 % immédiat.
    // 2: CPU 90 °C (entre exit 85 et entry 95) -> reste 100 % (verrouillage critique).
    // 3: CPU 80 °C (< 85 sortie) -> sort du mode critique, descente limitée à 5 %/cycle -> 95 %.
    let temps = [96.0, 90.0, 80.0];
    let mut step = 0usize;
    let mut lines = Vec::new();
    run(
        opts,
        move |_| {
            let t = temps[step];
            fixtures::set_package_temp_c(&sys, t);
            fixtures::set_core_temps_c(&sys, t, t);
            step += 1;
        },
        &mut |s| lines.push(s.to_owned()),
    )
    .expect("run critical");

    let vals: Vec<Value> = lines
        .iter()
        .map(|l| serde_json::from_str(l).expect("json"))
        .collect();
    assert_eq!(vals.len(), 4);
    assert_eq!(vals[0]["decision"]["fan_critical_mode"], false);
    assert!((vals[0]["decision"]["fan_duty_pct"].as_f64().expect("d") - 35.0).abs() < 1e-6);

    assert_eq!(vals[1]["decision"]["fan_critical_mode"], true);
    assert_eq!(vals[1]["decision"]["fan_duty_pct"], 100.0);
    assert_eq!(vals[1]["decision"]["governor"], "powersave");

    assert_eq!(vals[2]["decision"]["fan_critical_mode"], true);
    assert_eq!(vals[2]["decision"]["fan_duty_pct"], 100.0);

    assert_eq!(vals[3]["decision"]["fan_critical_mode"], false);
    assert!((vals[3]["decision"]["fan_duty_pct"].as_f64().expect("d") - 95.0).abs() < 1e-6);
}

#[test]
fn pch_critical_alone_triggers_100_percent_and_pch_guard_sets_floor() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");

    // CPU frais (50 °C), PCH à 93 °C >= pch_critical_temp_c (92).
    fixtures::set_package_temp_c(&sys, 50.0);
    fixtures::set_core_temps_c(&sys, 50.0, 50.0);
    fixtures::set_pch_temp_c(&sys, 93.0);
    let (res, lines) = run_json_lines(fixture_options(&sys, &tmp.path().join("proc")));
    res.expect("pch critical");
    assert_eq!(lines[0]["decision"]["fan_critical_mode"], true);
    assert_eq!(lines[0]["decision"]["fan_duty_pct"], 100.0);

    // PCH à 82 °C (>= pch_high_temp_c 80 mais < 92) : CPU 50 °C -> plancher PCH.
    fixtures::set_pch_temp_c(&sys, 82.0);
    let (res, lines) = run_json_lines(fixture_options(&sys, &tmp.path().join("proc")));
    res.expect("pch floor");
    assert_eq!(lines[0]["decision"]["fan_critical_mode"], false);
    let duty = lines[0]["decision"]["fan_duty_pct"].as_f64().expect("duty");
    assert!(duty >= 70.0, "plancher PCH 70% attendu, obtenu {duty}");
}

#[test]
fn missing_cpu_sensor_triggers_fail_safe() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    // Supprimer coretemp inputs ET thermal_zone pour ne laisser aucune température CPU.
    for f in ["temp1_input", "temp2_input", "temp3_input"] {
        fs::remove_file(sys.join(format!("class/hwmon/{FIXTURE_CORETEMP_DIR}/{f}")))
            .expect("rm temp");
    }
    fs::remove_dir_all(sys.join("class/thermal")).expect("rm thermal_zone");

    let (res, lines) = run_json_lines(fixture_options(&sys, &tmp.path().join("proc")));
    res.expect("fail-safe run");
    assert_eq!(lines[0]["decision"]["fan_fail_safe"], true);
    assert_eq!(lines[0]["decision"]["fan_duty_pct"], 75.0);
}

#[test]
fn governor_fallback_validated_against_available_governors() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    fixtures::set_ac_online(&sys, false); // batterie -> souhaite powersave

    // Disponibles sans powersave ni schedutil : fallback candidates doit choisir performance, pas userspace.
    fs::write(
        sys.join("devices/system/cpu/cpu0/cpufreq/scaling_available_governors"),
        "userspace performance\n",
    )
    .expect("write governors");
    let (res, lines) = run_json_lines(fixture_options(&sys, &tmp.path().join("proc")));
    res.expect("fallback run");
    let r = &lines[0];
    assert_eq!(r["decision"]["governor_requested"], "powersave");
    assert_eq!(r["decision"]["governor"], "performance");
    assert_eq!(r["decision"]["governor_fallback"], true);
    assert_eq!(r["decision"]["governor_validated"], true);
}

#[test]
fn unknown_profile_and_bad_config_are_exit_code_2() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    let procfs = tmp.path().join("proc");

    let mut opts = fixture_options(&sys, &procfs);
    opts.profile = Some("inexistant".to_owned());
    let mut out = Vec::new();
    let err = run(opts, |_| {}, &mut |s| out.push(s.to_owned())).expect_err("profil inconnu");
    assert_eq!(err.exit_code(), 2);
    assert!(err.to_string().contains("battery_saver"));

    // Typo dryrun=false : refusé par deny_unknown_fields (ne passe jamais en douce).
    assert!(parse_config_str("dryrun = false\n").is_err());

    // Parse CLI en erreur : code retour 2.
    let err = parse_args(["--apply", "--dry-run"]);
    assert!(err.is_ok()); // le conflit est vérifié dans run (comportement testé plus haut)
}

#[test]
fn human_output_works_and_builtin_profiles_are_valid() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let mut opts = fixture_options(&tmp.path().join("sys"), &tmp.path().join("proc"));
    opts.json = false;
    for profile in ["balanced", "quiet", "performance", "battery_saver"] {
        opts.profile = Some(profile.to_owned());
        let mut lines = Vec::new();
        run(opts.clone(), |_| {}, &mut |s| lines.push(s.to_owned())).expect("run profile");
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("DRY-RUN"));
        assert!(lines[0].contains("Ventilation proposée"));
    }
}

#[test]
fn quiet_profile_json_contains_exact_profile_name_substring() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let mut opts = fixture_options(&tmp.path().join("sys"), &tmp.path().join("proc"));
    opts.profile = Some("quiet".to_owned());
    opts.max_ticks = Some(3);
    opts.once = false;
    opts.interval_override_ms = Some(50);
    let mut lines = Vec::new();
    run(opts, |_| {}, &mut |s| lines.push(s.to_owned())).expect("run quiet x3");
    assert_eq!(lines.len(), 3);
    for l in &lines {
        assert!(
            l.contains("\"profile\":\"quiet\""),
            "ligne sans profile quiet : {l}"
        );
    }
}

#[test]
fn default_sleep_is_not_invoked_on_once() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let opts = fixture_options(&tmp.path().join("sys"), &tmp.path().join("proc"));
    let mut sleeps = 0usize;
    run(opts, |_| sleeps += 1, &mut |_| {}).expect("once");
    assert_eq!(sleeps, 0);
}

#[test]
fn critical_mode_never_releases_if_sensor_lost_and_repo_toml_valid() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    let cfg_path = tmp.path().join("linear.toml");
    write_simple_test_config(&cfg_path);

    let opts = RunOptions {
        sys_root: sys.clone(),
        proc_root: tmp.path().join("proc"),
        config_path: Some(cfg_path),
        max_ticks: Some(2),
        once: false,
        json: true,
        interval_override_ms: Some(50),
        ..RunOptions::default()
    };
    let mut lines = Vec::new();
    let sys_for_sleep = sys.clone();
    run(
        opts,
        move |_| {
            let sys = &sys_for_sleep;
            // Pendant le sommeil, on monte à 97 °C.
            fixtures::set_package_temp_c(sys, 97.0);
            fixtures::set_core_temps_c(sys, 97.0, 97.0);
        },
        &mut |s| lines.push(s.to_owned()),
    )
    .expect("run");
    assert_eq!(lines.len(), 2);

    // Cas encore plus strict : tick 0 critique, puis perte capteur au sommeil 1.
    let opts2 = RunOptions {
        sys_root: sys.clone(),
        proc_root: tmp.path().join("proc"),
        max_ticks: Some(3),
        once: false,
        json: true,
        interval_override_ms: Some(50),
        ..RunOptions::default()
    };
    fixtures::set_package_temp_c(&sys, 97.0);
    fixtures::set_core_temps_c(&sys, 97.0, 97.0);
    let mut step = 0;
    let mut lines2 = Vec::new();
    run(
        opts2,
        move |_| {
            if step == 0 {
                for f in ["temp1_input", "temp2_input", "temp3_input"] {
                    let _ = fs::remove_file(
                        sys.join(format!("class/hwmon/{FIXTURE_CORETEMP_DIR}/{f}")),
                    );
                }
                fs::remove_dir_all(sys.join("class/thermal")).ok();
            }
            step += 1;
        },
        &mut |s| lines2.push(s.to_owned()),
    )
    .expect("run lost sensor");
    let v: Vec<Value> = lines2
        .iter()
        .map(|l| serde_json::from_str(l).expect("json"))
        .collect();
    assert_eq!(v[0]["decision"]["fan_critical_mode"], true);
    assert_eq!(v[1]["decision"]["fan_critical_mode"], true);
    assert_eq!(v[1]["decision"]["fan_duty_pct"], 100.0);
    assert_eq!(v[2]["decision"]["fan_critical_mode"], true);
    assert_eq!(v[2]["decision"]["fan_duty_pct"], 100.0);

    // Le fichier config/symd.toml livré dans le dépôt doit être valide et strictement dry_run.
    let repo_toml = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../config/symd.toml");
    let cfg = symd::load_config(Some(&repo_toml)).expect("repo config valide");
    assert!(cfg.dry_run);
    cfg.validate_common().expect("common valid");
    for name in symd::BUILTIN_PROFILE_NAMES {
        let (_, p) = cfg.resolve_profile(Some(name)).expect("resolve profil");
        p.validate().expect("profil valide");
    }
}
