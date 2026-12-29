# Triggered CI run on'$(date +%s)'# symetric

> Distribution personnelle basée sur **Arch Linux**, conçue pour le **MacBookPro12,1**
> (MacBook Pro 13" début 2015, Intel Core i5-5257U Broadwell, 2 cœurs physiques / 4 threads, 8 Go RAM),
> avec des outils et daemons système écrits **100 % en Rust maison**.

[![CI](https://github.com/Nawal-alao/symetric/actions/workflows/ci.yml/badge.svg)](https://github.com/Nawal-alao/symetric/actions/workflows/ci.yml)

## Suivre la progression du projet

- **[`TODO.md`](TODO.md)** : liste de tâches mise à jour à chaque étape (coches, pourcentages par lot, blocages).
- **[`docs/PLAN.md`](docs/PLAN.md)** : plan complet détaillé (architecture cible, mesures, critères d'acceptation, risques).
- **Onglet [Actions](https://github.com/Nawal-alao/symetric/actions)** : exécutions de la CI et téléchargement des binaires release.

## Orthographe et noms officiels

- Nom de la distribution : **`symetric`** (`s-y-m-e-t-r-i-c` — un seul `m`).
- CLI unifiée : **`sym`**.
- Daemon système : **`symd`**.
- Composants prévus : `sym-sessiond`, `sym-shell`, `sym-lock`, `sym-greeter`.
- Police officielle de l'interface : **JetBrains Mono Nerd Font** (famille fontconfig `JetBrainsMono Nerd Font`, alias `JetBrainsMono NF` — texte et icônes Nerd Font dans une seule police ; paquet Arch officiel `extra/ttf-jetbrains-mono-nerd`).
- D-Bus : `org.symetric.*` · Configurations : `/etc/symetric/` et `~/.config/symetric/`.

## Principes non négociables

1. **Hyprland officiel** (paquet Arch `extra`), sans fork du compositeur.
2. **Zéro outil externe classique dans la vision finale** : pas de Waybar, Fuzzel, Mako, Quickshell, ni `wpctl`, `brightnessctl`, `nmcli`, `playerctl`, `grim` — tout est assuré par nos composants Rust via HAL / D-Bus / protocoles Wayland officiels.
3. **Compilation de production sur GitHub Actions** (conteneur `archlinux:latest`), pas sur le Mac :
   - cible release explicite **`MacBookPro12,1` → `-C target-cpu=broadwell`**, jamais `target-cpu=native` ;
   - binaires `sym` et `symd` publiés en **artefact GitHub Actions** (`symetric-linux-x86_64-broadwell`) avec `SHA256SUMS` ;
   - en local sur le Mac : uniquement `cargo fmt`, `cargo check`, `cargo test -p <crate>` (pas de `cargo build --release`, `cargo run` ni `clippy`).
4. **Sécurité système et tests hermétiques** :
   - `sym-hal` est **100 % lecture seule** (aucun appel `fs::write`/`OpenOptions` en production) ;
   - `symd` est **dry-run exclusif par défaut** (et dans l'artefact CI publié) : il **refuse `dry_run = false`** même avec `--dry-run` (code retour `3`) et **refuse `--apply`** (code retour `3`, ou `2` si combiné à `--dry-run`). Le mode `apply` est développé sous **feature Cargo `apply` (désactivée par défaut)** et même compilé, refuse d'écrire dans le vrai `/sys` sans `--confirm-real-sys` + `euid == 0` + interface `applesmc` auto présente (garde `Drop` + watchdogs `pwm1_enable=2`, voir `docs/APPLY.md`) ;
   - découverte des puces `hwmon` **par leur nom** (`coretemp`, `applesmc`, `pch_*`), jamais par numéro `hwmonN` ;
   - batteries de périphériques (`scope=Device`, souris Logitech `hidpp_battery_0`) exclues des batteries système ;
   - tests et smoke-tests CI passent **exclusivement** sur de fausses arborescences `/sys` et `/proc` (options `--sys-root` / `--proc-root`), jamais sur les capteurs du Mac ou du runner.

## État actuel (phase non-GUI)

Ce qui est disponible aujourd'hui dans ce dépôt :

| Composant | État | Description |
|---|---|---|
| `sym-hal` | ✅ | Bibliothèque Rust de lecture matérielle (CPU, topologie `core_id`, fréquences demandée/effective, throttling, températures CPU/cœurs/PCH, ventilateurs, alimentation/batterie avec santé, rétroéclairage, LED clavier, RAM/zram/PSI, DMI). |
| `symd` | ✅ dry-run | Daemon de profils thermiques et CPU : courbe ventilateur interpolée, hystérésis asymétrique (descente > montée), slew-rate asymétrique, garde critique verrouillée, protection PCH, fail-safe si capteur CPU absent, choix de gouverneur validé contre `scaling_available_governors` avec repli sûr. Aucune écriture `/sys`. |
| `sym hw` | ✅ | Affichage humain en français (valeurs absentes = `n/d`) ou JSON compact (`--json`). |
| Benchmarks | ✅ | `scripts/bench-reference.sh` (référence reproductible avec garde-fous thermiques) et `scripts/bench-compare.sh` (deltas % en awk). |
| CI Arch | ✅ Workflow prêt | `.github/workflows/ci.yml` : `fmt` → `clippy -D warnings` → `test` → `build --release` (broadwell) → smoke-tests sur faux `/sys` → artefact. |

### Utilisation des binaires (une fois l'artefact CI téléchargé et vérifié)

Depuis un dossier contenant les fichiers extraits de l'artefact (`sym`, `symd`, `SHA256SUMS`) :

```bash
# Vérifier l'intégrité des binaires téléchargés
sha256sum -c SHA256SUMS

# État matériel humain et JSON (lecture seule)
./sym hw
./sym hw --json

# Simulation du daemon (dry-run exclusif, aucune écriture /sys)
./symd --dry-run --once
./symd --dry-run --once --json
./symd --dry-run --max-ticks 5 --interval-ms 500 --json --profile quiet

# Découvrir les options
./sym --help
./symd --help
```

Pour rejouer les binaires sur le **faux `/sys` commité** (comme le fait la CI, sans lire le vrai matériel) :

```bash
FIX=tests/fixtures/macbookpro12_1
./target/release/sym hw --json --sys-root "$FIX/sys" --proc-root "$FIX/proc"
./target/release/symd --dry-run --once --json --sys-root "$FIX/sys" --proc-root "$FIX/proc"
```

## Benchmarks sur le Mac réel

Script de référence (utilise `openssl` SHA-256, `awk`, lecture `/sys` uniquement, sans `sudo`) :

```bash
# Référence standard (garde-fous : abandon pré-charge si CPU/PCH > 85 °C, arrêt en charge si > 97/95 °C)
./scripts/bench-reference.sh --label ma-mesure --load-seconds 60

# Charger 2 vrais cœurs physiques distincts (cpu0 et cpu1 sur MacBookPro12,1, cf. core_id)
./scripts/bench-reference.sh --label c2p --workers 2 --pin-cpus 0,1

# Comparer deux exécutions (deltas en %, awk sans bc)
./scripts/bench-compare.sh benchmarks/baseline-latest.env benchmarks/ma-mesure.env
```

Chaque exécution produit `.txt`, `.json`, `.csv`, `.env` ainsi que les liens `<label>-latest.*`.

## Référence mesurée sur ce MacBookPro12,1 (28/12/2026)

Fichiers : `benchmarks/baseline-latest.{txt,json,csv,env}`. Kernel `7.3.11-1-omarchy`.
**Condition importante : mesure faite sur batterie** (`Discharging`, 82 %).

| Mesure | Valeur | Ce que ça nous apprend |
|---|---|---|
| Santé batterie | **57,0 %** (1767 cycles, `charge_full` 3740 mAh / design 6559 mAh) | Batterie physiquement usée : l'autonomie est un enjeu majeur, borné par le matériel. |
| Topologie CPU | **2 cœurs physiques / 4 threads** (`core_id` : `cpu0,cpu2` = 0 ; `cpu1,cpu3` = 1) | Il faut raisonner par `core_id`, pas par indice `cpuN`. |
| Hyper-Threading (SHA-256) | 2 cœurs physiques distincts ≈ **757 MB/s** vs 4 threads ≈ **767 MB/s** (**+1,3 %**) | Le SMT apporte très peu sur ce calcul logiciel (ports saturés) ; deux workers sur le **même** cœur physique ne font que ~408 MB/s. |
| Throttling thermique | Compteurs `*_throttle_total_time_ms` **inchangés** en charge ; fréq. demandée **et** effective (`cpuinfo_avg_freq` APERF/MPERF) = **3100 MHz** stables | **Pas de throttling thermique** pendant ce run (une première hypothèse de throttling a été réfutée par la mesure et corrigée). |
| Ventilateur repos / charge | **6198 tr/min** au repos, **6199 tr/min** moyen en charge (max SMC `6199`, `pwm1_enable=2` auto) | Le ventilateur tourne **déjà quasiment à fond au repos** : on ne gagnera pas en refroidissement par courbe de ventilateur sur ce point. |
| Températures | Repos package **65,0 °C**, PCH **66,5 °C** ; charge 60 s moy **84,9 °C** (max **87,0 °C**), PCH moy **72,0 °C** ; `coretemp` crit **100 °C** | Châssis/PCH déjà chauds au repos : piste d'investigation du refroidissement interne et des capteurs SMC. |
| Interface fan kernel actuel | `applesmc` expose `fan1_target` (RPM cible, `0644`) et `pwm1_enable` (`0644`), **pas `pwm1`** | Le mode apply futur passera par une cible RPM bornée et un retour garanti à `pwm1_enable=2` (auto SMC), jamais par un `pwm1` absent. |
| RAM au snapshot | **4257,7 MiB** / 7827,9 MiB utilisés (dispo 3570,2 MiB) | Inclut Chrome, Quickshell (**381 MiB** RSS), OpenCode : ce n'est pas la RAM d'un boot nu. Une mesure session propre est prévue. zram déjà bien réglé (`zstd`, `swappiness=100`, `page-cluster=0`). |
| Boot total | firmware **7,405 s** + loader **2,690 s** + kernel **44,965 s** + userspace **10,203 s** = **65,265 s** | **Le kernel prend 44,965 s (69 % du boot)** : c'est la piste d'optimisation n°1 la plus prometteuse (analyse des horodatages kernel prévue). |

## Règles de développement (local vs CI)

Sur la machine de développement locale (Mac) :

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --all
cargo check --workspace --locked
cargo test -p sym-hal --locked
cargo test -p symd --locked
cargo test -p sym --locked
```

**Interdit en local** : `cargo build`, `cargo build --release`, `cargo run`, `cargo clippy`.
Ces étapes (ainsi que `clippy -D warnings` sur toute la workspace et les smoke-tests des binaires release) tournent uniquement dans `.github/workflows/ci.yml` sur GitHub Actions dans un conteneur Arch Linux.

## Licence

MIT (workspace Rust configuré en `license = "MIT"`).
