# TODO — symetric

> **Fichier de suivi vivant de l'avancement.** Mis à jour à chaque lot de travail terminé.
> Légende : `[x]` = terminé et vérifié · `[~]` = en cours · `[ ]` = à faire · `[!]` = bloqué (attente accord / prérequis).
> Le plan détaillé (architecture, critères d'acceptation, mesures) est dans [`docs/PLAN.md`](docs/PLAN.md).

**Avancement global estimé (toutes phases jusqu'à la distribution complète)** : **~14 %**
(les fondations mesure + HAL + `symd` dry-run + `sym hw` + CI sont en place ; la majeure partie du travail
restant concerne le mode apply autorisé, la session, le shell Wayland natif, le lock/greeter et l'ISO).

**Avancement des phases non-GUI immédiates (Lots 0 à 3)** : **~92 %**
(il ne reste que la création du dépôt GitHub, le push et l'observation de la CI — bloqués par ta décision public/privé).

---

## Règles permanentes (non négociables)
- [x] Nom exact : `symetric` (`s-y-m-e-t-r-i-c`, un seul `m`) ; CLI `sym` ; daemon `symd`.
- [x] **Police officielle de l'interface** (choix utilisateur « On prends comme font : JetBrains Mono Nerd Font ») : **JetBrains Mono Nerd Font**.
  - Nom de famille à demander au moteur de texte (`cosmic-text` / fontconfig) : `JetBrainsMono Nerd Font` (alias court `JetBrainsMono NF`, famille de repli `monospace`).
  - Icônes Nerd Font incluses dans la font (pas besoin d'une police d'icônes séparée dans `sym-shell` / `sym-lock` / `sym-greeter`).
  - Vérifié sur la machine : famille présente dans fontconfig (`JetBrainsMono Nerd Font`).
  - Paquets : officiel Arch `extra/ttf-jetbrains-mono-nerd` (**231,92 MiB** installé, toutes variantes NL/Propo/grâces) ; variante allégée `ttf-jetbrains-mono-nerd-basic` (repo `omarchy`, **9,82 MiB**, déjà installée chez l'utilisateur, 4 styles Regular/Bold/Italic/BoldItalic).
  - [ ] Pour `symetric` hors Omarchy (Lot 7) : dépendre de `ttf-jetbrains-mono-nerd` par défaut, ou fournir un sous-paquet `symetric-font` n'embarquant que les 4 styles essentiels sous licence OFL (~9,8 MiB au lieu de 231,9 MiB, soit **~95,8 % de disque en moins** pour le même rendu texte+icônes).
- [x] Composites finaux : Hyprland **officiel** (paquet Arch `extra`), pas de fork de compositeur.
- [x] Vision cible : zéro Waybar / Fuzzel / Mako / Quickshell / `wpctl` / `brightnessctl` / `nmcli` / `playerctl` / `grim` (remplacés par nos outils Rust).
- [x] **Aucune modification système** sur la machine actuelle sans accord explicite ; aucune écriture dans `/sys` sur la vraie machine.
- [x] **Compilations sur GitHub Actions**, pas sur le Mac. En local : **uniquement** `cargo fmt`, `cargo check` et `cargo test -p <crate>`. Pas de `cargo build`, `cargo build --release`, `cargo run` ni `cargo clippy` en local.
- [x] Tests 100 % **hermétiques** (fausse arborescence `/sys` dans `tempdir` et fixtures commitées ; jamais les capteurs du Mac ou du runner).
- [x] **Pas de `target-cpu=native`** : cible `MacBookPro12,1` = `-C target-cpu=broadwell`.
- [!] **Avant de créer le dépôt GitHub ou de pousser** : demander public ou privé + présenter le plan et attendre l'accord explicite.

---

## Lot 0 — Diagnostic & mesure de référence (terminé)
- [x] Diagnostic lecture seule d'Omarchy sur MacBookPro12,1 (CPU, thermique, RAM, zram, boot, GPU/VAAPI, LUKS/TRIM).
- [x] `scripts/bench-reference.sh` : charge OpenSSL SHA-256, épinglage optionnel `--pin-cpus` / `--workers`, garde-fous thermiques (codes retour `0` / `3` pré-charge / `4` pendant charge / `2` args), rapport `.txt` + `.json` + `.csv` + `.env` + liens `<label>-latest.*`.
- [x] Tests hermétiques du script de bench sur fausse `/sys` (3 chemins de retour validés, aucun `openssl` résiduel).
- [x] `scripts/bench-compare.sh` : comparaison `avant.env` / `après.env` en deltas % (awk, sans `bc` ni `sudo`).
- [x] Référence réelle 60 s exécutée et archivée dans `benchmarks/baseline-latest.{txt,json,csv,env}` (`baseline-20261228-221552`).
- [x] Mini-benchmarks topologie : découverte que `cpu0`/`cpu2` partagent `core_id=0` et `cpu1`/`cpu3` partagent `core_id=1` (2 cœurs physiques / 4 threads), Hyper-Threading ≈ **+1,3 %** en SHA-256 logiciel (757 MB/s sur 2 cœurs vs 767 MB/s sur 4 threads) -> fausse alerte de throttling levée et corrigée honnêtement (`*_throttle_total_time_ms` n'augmente pas).

## Lot 1 — Monorepo Rust & `sym-hal` (terminé)
- [x] Workspace Cargo (`edition = "2024"`, `resolver = "3"`, `rust-version = "1.85"`), `.gitignore`, `.gitattributes`.
- [x] `crates/sym-hal` : `Hal`, `HalPaths`, `Hal::from_roots(sys, proc)`, `snapshot()` + lectures granulaires `thermal()` / `power()` / `cpu_freq()`.
- [x] Découverte `hwmon` **par `name`** (jamais par numéro), tri numérique `cpuN`/`tempN`.
- [x] Batterie système (`type=Battery` et `scope != Device`, `scope` absent accepté) vs souris Logitech (`hidpp_battery_0` exclue) ; fallback `uevent` ; santé `energy_full*` sinon `charge_full*` ; `energy_wh` estimé depuis `charge_*` × `voltage_now`.
- [x] CPU : vrais cœurs physiques via `topology/core_id`, fréquence demandée (`scaling_cur_freq`) **et** effective (`cpuinfo_avg_freq`), `no_turbo`, `max_perf_pct`, compteurs `thermal_throttle`.
- [x] Thermique : `coretemp` par label (`Package id 0`, `Core N`) + repli `thermal_zone` (`x86_pkg_temp` puis `acpitz`), PCH `pch_*`, ventilateurs par `fan*_input`.
- [x] Feature `test-fixtures` (`sym_hal::fixtures`) compilée uniquement en test/dev-dep, jamais en release.
- [x] Tests unitaires `sym-hal` : **5/5 verts** (numéros hwmon mélangés, souris exclue, `uevent` seul, `thermal_zone` seul, capteurs absents sans panic, tri numérique).
- [x] `cargo check --workspace --locked` : **0 erreur, 0 warning**.

## Lot 2 — `symd` (dry-run uniquement) et `sym hw` (terminé)
- [x] `symd` config TOML (`deny_unknown_fields` pour attraper `dryrun = false`), défauts complets, validation des courbes (croissance stricte des températures, monotonie des duty, bornes `[0,100]`, `critical_exit_temp_c < critical_temp_c`, `interval_ms >= 50`).
- [x] Profils intégrés `balanced`, `quiet`, `performance`, `battery_saver` + profils TOML `[profiles.<nom>]` prioritaires ; erreur listant les profils disponibles si inconnu.
- [x] Contrôleur ventilateur pur : interpolation linéaire par morceaux, **hystérésis asymétrique** (descente > montée), **slew-rate** asymétrique, **garde critique verrouillée** (100 % immédiat, sortie hystérétique à `critical_exit_temp_c`, jamais de sortie si capteur perdu), protection **PCH** (plancher `pch_high_min_duty_pct` et seuil critique PCH), mode **fail-safe** si capteur CPU absent.
- [x] Choix du gouverneur par source (AC / batterie / critique) validé contre `scaling_available_governors` avec repli ordonné (évite `userspace` en repli auto) + flags `governor_fallback` / `governor_validated` + `no_turbo_recommended`.
- [x] Refus absolu de `dry_run = false` même avec `--dry-run` CLI (**code retour 3**) ; refus `--apply` (**code 3**) ; `--dry-run --apply` exclusifs (**code 2**).
- [x] API `run(opts, sleep_fn, emit)` testable sans sommeil réel + CLI `--once`, `--json` (JSON Lines), `--profile`, `--config`, `--max-ticks`, `--interval-ms`, `--sys-root`, `--proc-root`, `--help`.
- [x] `config/symd.toml` livré (`dry_run = true`) + test vérifiant qu'il parse et valide tous ses profils.
- [x] Tests `symd` : **18/18 verts** (5 unitaires + 13 intégration couvrant boucle multi-ticks avec mutation de `temp1_input` dans tempdir, verrou critique, perte capteur, PCH, fail-safe, repli gouverneur, refus dry_run/apply, non-écriture du faux `/sys`).
- [x] `sym` : `lib.rs` (`run(args)`, `main_entry()`, `sym hw` texte FR avec `n/d` pour absent, `sym hw --json` compact) + shim `main.rs` minimal.
- [x] Tests `sym` : **4/4 verts** (JSON compact valide et hermétique, texte FR + repli `n/d`/`null` quand capteurs supprimés, codes retour usage `2`, équivalence profonde entre fixture statique commitée et générateur Rust).
- [x] Audit source : **zéro appel d'écriture** (`fs::write`, `OpenOptions`, etc.) dans le code de production des 3 crates.

## Lot 3 — CI GitHub Actions Arch & artefacts (préparé localement, push en attente)
- [x] Fixtures statiques commitées `tests/fixtures/macbookpro12_1/{sys,proc}` (88 fichiers, identiques au générateur Rust, testé).
- [x] `scripts/ci-target-cpu.sh` : `MacBookPro12,1` -> `-C target-cpu=broadwell`, `generic` -> `-C target-cpu=x86-64`, refuse `native` (toute casse) et modèles inconnus (code 2). `--self-test` exécuté et **OK** en local.
- [x] `.github/workflows/ci.yml` unique, job unique `arch-ci` dans `container: archlinux:latest` :
  - étape `pacman` avant `actions/checkout@v7` (`archlinux-keyring`, `Syu`, `rust git base-devel pkgconf zstd ca-certificates curl`, `safe.directory`, export `CARGO_HOME` interne conteneur via `$GITHUB_ENV`) ;
  - `Swatinem/rust-cache@v2` (`cache-bin: "false"`, compatible `CARGO_HOME` vérifié dans le code de l'action) ;
  - `cargo fmt --all -- --check` -> `cargo clippy --workspace --all-targets --locked -- -D warnings` -> `cargo test --workspace --locked` ;
  - `RUSTFLAGS` (`-C target-cpu=broadwell`) écrit dans `$GITHUB_ENV` uniquement avant `cargo build --release --locked` ;
  - smoke-tests des binaires release sur `tests/fixtures/macbookpro12_1` sans `python3` (`grep`/`wc`, sous-chaînes JSON pré-testées dans les tests Rust locaux) + 7 tests négatifs de codes retour ;
  - `dist/` (`sym`, `symd` strippés, `symd.toml`, `README.md`, `SHA256SUMS` vérifié) publié via `actions/upload-artifact@v7` avec `if-no-files-found: error`.
- [x] Validation locale sans build : YAML parsé (`on` reconnu), 11 blocs `run` validés par `bash -n`, `cargo fmt --all -- --check` OK.
- [x] Tags distants vérifiés par `git ls-remote` : `actions/checkout@v7`, `actions/upload-artifact@v7`, `Swatinem/rust-cache@v2` existent.
- [x] `TODO.md` créé (ce fichier) pour suivre la progression.
- [x] `README.md` et `docs/PLAN.md` écrits (plan complet, mesures honnêtes, architecture par lots).
- [x] Décision visibilité GitHub reçue de l'utilisateur : **dépôt PUBLIC** (`considere public le depot`).
- [x] Commit local initial (`621a1f1`, branche `main`, 127 fichiers, `target/` exclu).
- [x] Décision visibilité GitHub : **public** (« considere public le depot »).
- [x] Création du dépôt public `Nawal-alao/symetric` (`gh repo create`) + obtention du scope OAuth `workflow` via `gh auth refresh --scopes workflow` validé par l'utilisateur.
- [x] Premier `git push -u origin main` réussi (`621a1f1`) -> run CI `52392529928` déclenché.
- [x] Surveiller les runs GitHub Actions, lire les logs si rouge, corriger puis repousser jusqu'au vert complet (`fmt`, `clippy -D warnings`, `test`, `build release broadwell`, smoke-tests, upload artefact) — run `52461955675` vert complet (commit `7c1e5ec`, après correction des `needless_borrow` et `partial_cmp`).
- [x] Vérifier l'artefact publié (`gh run download` dans `/tmp/opencode/symetric-artifact`) : `sha256sum -c SHA256SUMS` OK (`sym`, `symd` OK), binaires ELF x86-64 strippés — non installés.

## Lot 4 — `symd` mode `apply` sécurisé (implémenté derrière feature Cargo `apply` — OFF par défaut, non activé sur le vrai `/sys`)
- [x] **Structure feature-gate** : feature Cargo `apply` ajoutée à `crates/symd/Cargo.toml` (désactivée par défaut, artefact CI toujours sans `apply`). Sans la feature, `--apply` -> code 3 (aucun code d'écriture sysfs compilé). Avec la feature, `--apply` sur le vrai `/sys` exige EN PLUS `--confirm-real-sys` + `euid == 0` + `applesmc` présent en mode auto (`pwm1_enable == 2` initialement).
- [x] Logique complète `apply` dans `crates/symd/src/apply.rs` (module `apply`, compilé uniquement sous `#[cfg(feature = "apply")]`), entièrement testée sur faux `/sys` hermétique (9 tests d'intégration dans `crates/symd/tests/apply.rs` + smoke binaire release sur copie de fixture).
- [x] Gouverneurs : écriture `scaling_governor` sur **toutes** les policies `cpu*/cpufreq` distinctes (dédupliquées par canonicalisation — sur Broadwell `intel_cpufreq` actuel, `cpu0`..`cpu3` ont chacun leur `cpufreq` avec `affected_cpus` = 1 CPU), validation contre `scaling_available_governors` de chaque policy, **relecture** (`after` + `verified`) et avertissement honnête si le driver ignore ou refuse.
- [x] Turbo : écriture `intel_pstate/no_turbo` (`0`/`1`) seulement si le fichier existe (`is_file()`), relecture (`no_turbo_after`). `energy_performance_preference` jamais touché (test d'intégration dédié).
- [x] Ventilateur : sur kernel actuel `applesmc` n'expose **pas `pwm1`** ; utilisation de `fan1_target` (RPM cible, `0644`) + `pwm1_enable` (`1` = manuel, `2` = auto SMC), découverte de `applesmc` par `name` (jamais numéro hwmon fixe).
  - [x] Étude préalable sur fausse interface (`tests/apply.rs` + `docs/APPLY.md`). Relevé matériel réel en lecture seule : un seul ventilateur (`fan1`, `Right Side`), `fan1_min=1299`, `fan1_max=6199`, `fan1_safe` présent mais lecture `EINVAL` (clé SMC absente -> ne pas utiliser).
  - [ ] **Test réel contrôlé et bref sur le vrai `/sys`** (reste à faire **uniquement avec accord explicite de l'utilisateur et en root**, capteurs surveillés, `--max-ticks 5`, protocole détaillé dans `docs/APPLY.md`). Aucun test d'écriture sur le vrai `/sys` n'a été lancé à ce stade.
  - [x] Conversion `duty_pct` -> RPM cible bornée `[fan1_min, fan1_max]` (`fan_duty_to_rpm`).
  - [x] **Watchdog multicouche `pwm1_enable = 2`** : garde RAII `FanManualGuard` (`Drop` restaure `2` sur toute sortie/erreur/panic), `ExecStopPost` (`restore-fan-auto.sh`), `WatchdogSec=15s` systemd + `sd_notify(WATCHDOG=1)` sans dépendance, et `symd-fan-watchdog.timer` externe (10 s) vérifiant `/run/symd/heartbeat` (`symd-fan-watchdog.sh`).
- [x] Unité `systemd` et polkit préparés **dans le dépôt (non installés)** : `config/systemd/symd.service`, `symd-fan-watchdog.{service,timer}`, règle `config/polkit/50-symetric.rules` (groupe `symetric` peut piloter uniquement ces unités via `systemctl` — jamais de `symd` en root interactif).
- [x] Prise en compte de `critical` SMC matériel : si `package_c >= package_crit_c`, `symd` écrit immédiatement `pwm1_enable=2` (rend la main au SMC), n'écrit plus de consigne manuelle et s'arrête proprement (jamais de lutte contre le SMC).

## Lot 5 — Mesures complémentaires & pistes d'optimisation prioritaires
- [ ] Mesurer un boot **propre** RAM au repos (`--skip-load`, sans Chrome/OpenCode lancés) pour séparer l'empreinte OS réelle (dans baseline : 4257,7 MiB dont Chrome ~1,5 Go cumulé, Quickshell ~381 MiB, OpenCode ~582 MiB cumulé).
- [ ] Analyser en lecture seule les **44,965 s du kernel au boot** (69 % des 65,265 s totaux) : `systemd-analyze critical-chain`, `journalctl -b -k -o short-monotonic` horodaté pour repérer les étapes lentes (initramfs, attente device, LUKS, modules Wi-Fi/Bluetooth/Thunderbolt, `applesmc`).
- [ ] Mesurer taille et compression de l'initramfs actuel + contenu (`lsinitcpio` ou équivalent mkinitcpio) ; évaluer un preset ciblé matériel MacBookPro12,1 (sans supprimer de modules critiques de secours).
- [ ] Évaluer firmware (`7,405 s`) + loader (`2,690 s`) : timeout menu, entrées inutiles (sans toucher aux variables EFI critiques).
- [ ] Évaluer TRIM SSD à travers LUKS (`dm-0` a `discard_max_bytes=0`, `fstrim.timer` inactif) : coût/sécurité (`discard` vs `fstrim` périodique) — documenter avant toute décision.
- [ ] Batterie usée (santé **57,0 %**, 1767 cycles) : mesurer autonomie réelle à profil identique (`balanced` vs `battery_saver` avec `no_turbo=1` sur batterie) plutôt que supposer les gains.
- [ ] PCH `pch_wildcat_point` chaud au repos (`66,5 °C`, `72,0 °C` en charge CPU) : comprendre si la chaleur vient du boîtier/SSD/Wi-Fi plutôt que du SoC ; vérifier `fan1_target` et capteurs SMC additionnels exposés par `applesmc` (`temp*_label` nombreux).

## Lot 6 — Session, Greeter, Shell natif, Verrouillage (phases GUI, non commencées)
- [ ] `sym-sessiond` : cycle de vie de session utilisateur, D-Bus `org.symetric.Session`, intégration systemd user / logind, lancement Hyprland officiel avec config générée.
- [ ] `sym-shell` : shell Wayland natif Rust (`wayland-client` + `wayland-protocols` SCTK, `tiny-skia` ou rendu logiciel/GL minimal, `cosmic-text` pour le texte/UTF-8 avec **JetBrains Mono Nerd Font** (`JetBrainsMono Nerd Font`) pour texte + icônes Nerd Font, `calloop`) :
  - barre/panneau supérieur (horloge, batterie via `sym-hal`/D-Bus `symd`, réseau via D-Bus NetworkManager/iwd direct — pas `nmcli`, volume via D-Bus PipeWire/Pulse — pas `wpctl`, luminosité via HAL — pas `brightnessctl`) ;
  - lanceur d'applications (fichiers `.desktop` + cache mémoire, lancement `exec` direct) ;
  - centre de notifications (serveur D-Bus `org.freedesktop.Notifications` maison) ;
  - contrôle média via D-Bus `org.mpris.MediaPlayer2.*` (pas `playerctl`).
- [ ] `sym-lock` : verrouillage d'écran utilisant l'extension Wayland officielle `ext-session-lock-v1` (jamais un simple plein écran détourné) + vérification PAM / logind.
- [ ] `sym-greeter` : écran de connexion minimal basé sur `greetd` (ou greeter Wayland propre sur socket `greetd`), mêmes composants de rendu que `sym-shell`.
- [ ] Règles de configuration Hyprland officielle : keybindings appelant **uniquement** `sym` / nos binaires, `monitor` Retina `2560x1600` échelle `1.6` mesurée.

## Lot 7 — Distribution `symetric` complète (vision finale)
- [ ] Dépôt pacman **signé** (`repo-add` + clé GPG de signature de paquets, `siglevel = Required`) hébergeant nos paquets compilés en CI release Arch (`makepkg` propre en CI).
- [ ] Paquets séparés propres : `sym-hal` (lib interne), `symd`, `sym-cli` (ou paquet unique `symetric-base` contenant `sym` + `symd` + config `/etc/symetric/symd.toml`), `sym-shell`, `sym-lock`, `sym-greeter`, `sym-sessiond`.
- [ ] Profil d'installation / ISO `symetric` (profil `archiso` maison ciblant MacBookPro12,1 et x86_64 récents, kernel officiel ou preset documenté).
- [ ] Suite de benchmarks avant/après systématique (`bench-reference.sh` + `bench-compare.sh`) publiée dans les releases pour prouver les gains au lieu de les affirmer.
