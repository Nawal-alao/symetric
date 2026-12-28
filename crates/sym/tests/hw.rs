use serde_json::Value;
use std::fs;
use sym::{CliError, run};
use sym_hal::fixtures;

fn hw_args(sys: &std::path::Path, procfs: &std::path::Path, extra: &[&str]) -> Vec<String> {
    let mut v = vec![
        "hw".to_owned(),
        "--sys-root".to_owned(),
        sys.display().to_string(),
        "--proc-root".to_owned(),
        procfs.display().to_string(),
    ];
    v.extend(extra.iter().map(|s| (*s).to_owned()));
    v
}

#[test]
fn hw_json_is_compact_valid_and_hermetic() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    let procfs = tmp.path().join("proc");

    let out = run(hw_args(&sys, &procfs, &["--json"])).expect("sym hw --json");
    assert!(
        !out.contains('\n'),
        "le JSON doit être compact (une seule ligne)"
    );
    let v: Value = serde_json::from_str(&out).expect("JSON valide");

    assert_eq!(v["dmi"]["product_name"], "MacBookPro12,1");
    assert_eq!(v["cpu"]["topology"]["logical_cpus"], 4);
    assert_eq!(v["cpu"]["topology"]["physical_cores"], 2);
    assert_eq!(v["thermal"]["package_c"], 65.0);
    assert_eq!(v["thermal"]["pch_c"], 66.5);
    assert_eq!(v["thermal"]["fans"][0]["chip"], "applesmc");
    assert_eq!(v["thermal"]["fans"][0]["rpm"], 6100);
    assert_eq!(v["power"]["power_source"], "ac");
    assert_eq!(
        v["power"]["batteries"].as_array().expect("batteries").len(),
        1
    );
    assert_eq!(v["power"]["batteries"][0]["name"], "BAT0");
    assert_eq!(
        v["power"]["excluded_device_batteries"][0],
        "hidpp_battery_0"
    );

    // Le contenu vient de la fausse /sys, jamais de la machine hôte.
    assert_eq!(v["cpu"]["freq"]["governor"], "schedutil");

    // Sous-chaînes exactes également utilisées par les smoke-tests CI (binaire release).
    for needle in [
        "\"product_name\":\"MacBookPro12,1\"",
        "\"logical_cpus\":4,\"physical_cores\":2",
        "\"package_c\":65.0",
        "\"name\":\"BAT0\"",
        "\"excluded_device_batteries\":[\"hidpp_battery_0\"]",
        "\"governor\":\"schedutil\"",
    ] {
        assert!(
            out.contains(needle),
            "sous-chaîne absente du JSON : {needle}"
        );
    }
}

#[test]
fn hw_human_french_text_and_na_fallback() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let sys = tmp.path().join("sys");
    let procfs = tmp.path().join("proc");

    let out = run(hw_args(&sys, &procfs, &[])).expect("sym hw texte");
    assert!(out.contains("sym hw — MacBookPro12,1"));
    assert!(out.contains("2 cœurs physiques / 4 threads"));
    assert!(out.contains("65.0 °C"));
    assert!(out.contains("santé 57.0 %"));
    assert!(out.contains("Ignorées (périphériques) : hidpp_battery_0"));
    assert!(!out.contains("Batterie hidpp_battery_0"));

    // On casse des capteurs : le texte doit afficher n/d, le JSON null, sans panic.
    fs::remove_dir_all(sys.join("class/hwmon")).expect("rm hwmon");
    fs::remove_dir_all(sys.join("class/thermal")).expect("rm thermal");
    fs::remove_dir_all(sys.join("class/power_supply")).expect("rm psu");
    fs::remove_file(procfs.join("meminfo")).expect("rm meminfo");

    let txt = run(hw_args(&sys, &procfs, &[])).expect("sym hw dégradé");
    assert!(txt.contains("n/d"));
    assert!(txt.contains("Ventilateur   : n/d"));
    assert!(txt.contains("Batterie syst.: absente / non détectée"));
    assert!(txt.contains("RAM           : n/d"));

    let js = run(hw_args(&sys, &procfs, &["--json"])).expect("json dégradé");
    let v: Value = serde_json::from_str(&js).expect("json valide");
    assert!(v["thermal"]["package_c"].is_null());
    assert!(v["memory"].is_null());
    assert_eq!(v["power"]["power_source"], "unknown");
}

#[test]
fn committed_static_fixtures_match_rust_generator_exactly() {
    let repo_fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/macbookpro12_1");
    assert!(
        repo_fixture.join("sys/class/dmi/id/product_name").is_file(),
        "fixture statique commitée absente : {}",
        repo_fixture.display()
    );
    let static_hal = sym_hal::Hal::from_roots(repo_fixture.join("sys"), repo_fixture.join("proc"));

    let tmp = tempfile::tempdir().expect("tempdir");
    fixtures::write_macbook_fixture(tmp.path());
    let gen_hal = sym_hal::Hal::from_roots(tmp.path().join("sys"), tmp.path().join("proc"));

    // Comparaison profonde de tout l'instantané : la fixture commitée (utilisée par les
    // smoke-tests CI sur binaires release) ne peut pas dériver silencieusement du générateur.
    assert_eq!(static_hal.snapshot(), gen_hal.snapshot());
}

#[test]
fn usage_errors_and_help_have_expected_exit_codes() {
    assert_eq!(CliError::Usage("x".into()).exit_code(), 2);

    let help = run(["--help"]).expect("help");
    assert!(help.contains("Usage : sym <COMMANDE>"));

    let err = run(Vec::<String>::new()).expect_err("pas de commande");
    assert_eq!(err.exit_code(), 2);

    let err = run(["unknown-cmd"]).expect_err("commande inconnue");
    assert_eq!(err.exit_code(), 2);

    let err = run(["hw", "--bogus"]).expect_err("option inconnue");
    assert_eq!(err.exit_code(), 2);

    let err = run(["hw", "--sys-root"]).expect_err("valeur manquante");
    assert_eq!(err.exit_code(), 2);
}
