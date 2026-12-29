# Mode `apply` de `symd` (Lot 4 — feature-gated, non activé par défaut)

## Résumé des garanties

Par défaut (build release CI sans argument de feature) :
- `symd` ne contient **aucun code d'écriture sysfs** (`#[cfg(feature = "apply")]`).
- `--apply` retourne **toujours le code `3`** (`ApplyRefused`) ; `--apply --dry-run` retourne **`2`**.
- `dry_run = false` dans le TOML retourne **`3`** hors `--apply` explicite compilé avec `apply`.

Même compilé avec `--features symd/apply`, l'écriture dans le **vrai** `/sys` exige **tout** ceci :
1. `apply_flag == true` (`--apply`) et `dry_run_flag == false` ;
2. `--confirm-real-sys` (`opts.confirm_real_sys == true`) ;
3. UID effectif `euid == 0` (root) ;
4. Présence et lecture valide de l'interface `applesmc` : `fan1_target`, `pwm1_enable`,
   `fan1_min`, `fan1_max` (`fan1_min < fan1_max`) ;
5. `pwm1_enable` **initialement à `2`** (auto SMC). Si un autre outil pilote déjà le ventilateur
   (`pwm1_enable != 2`), `symd` **refuse de démarrer** plutôt que de lui voler la main.

Dans les tests hermétiques (`--sys-root` pointant vers un `tempdir` ou une copie de fixture),
les conditions 3 et 5 de root ne s'appliquent pas : tout est testé sans privilège et sans toucher
au vrai `/sys`. De plus, toute écriture vérifie par `canonicalize()` que le dossier parent résolu
reste sous la racine `sys_root` autorisée (anti-évasion par lien symbolique), et déduplique les
policies cpufreq partagées par leur chemin canonique.

## Étude matérielle réelle MacBookPro12,1 (relevés en lecture seule)

Relevé sur la machine cible (kernel Arch courant, module `applesmc`, pilote `intel_cpufreq`) :

| Élément | État réel mesuré | Conséquence pour `symd --apply` |
| --- | --- | --- |
| `applesmc` hwmon | `hwmon4` ici (`name` = `applesmc`) — numéro **non fixe** | Toujours chercher par `name == "applesmc"`, jamais `hwmon3`/`hwmon4` en dur |
| Nombre de ventilateurs | **Un seul** (`fan1_label` = `Right Side`, `fan1_input` = ~3343 tr/min) | `fan1` uniquement (pas de `fan2`) |
| `pwm1` | **Absent** | Ne jamais écrire `pwm1` |
| `pwm1_enable` | `0644`, valeur `2` (auto SMC) | `1` = manuel, `2` = auto SMC (restauré à la sortie) |
| `fan1_target` | `0644`, RPM cible (ex. `3356`) | Interface de consigne : RPM entier |
| `fan1_min` / `fan1_max` | `1299` / `6199` tr/min | Bornes dures de la consigne RPM (`fan_duty_to_rpm`) |
| `fan1_safe` | Fichier `0444` présent, mais **lecture impossible : `EINVAL`** | Quirk `applesmc` (clé SMC absente sur ce modèle) : **ne pas lire** `fan1_safe` |
| `cpu*/cpufreq` | `cpu0`..`cpu3` ont chacun leur `cpufreq/` (`affected_cpus` = 1 seul CPU) | Itérer **toutes** les policies (`discover_policies`) + relire `scaling_governor` |
| `energy_performance_preference` | **Absent** | Jamais touché ni supposé présent (vérifié par test d'intégration) |
| `intel_pstate/no_turbo` | Présent (`0` / `1`) | Écrit uniquement s'il existe (`is_file()`), puis relu |

## Architecture du mode `apply` (`crates/symd/src/apply.rs`)

### 1. Gouverneurs par policy
- Découverte de tous les `devices/system/cpu/cpu<N>/cpufreq` triés numériquement, dédupliqués
  par canonicalisation (au cas où plusieurs CPU partageraient une policy).
- Validation contre `scaling_available_governors` **de chaque policy** (peut différer d'une policy à l'autre).
- Écriture seulement si la valeur diffère, puis **relecture** (`after`) et indicateur `verified`.
- Si le driver ignore la consigne, `verified = false` et un avertissement explicite est émis
  (jamais de faux succès).

### 2. Turbo (`intel_pstate/no_turbo`)
- Écrit `0` ou `1` selon `no_turbo_recommended` uniquement si le fichier existe.
- Relecture systématique (`no_turbo_after`) et avertissement si non conforme.

### 3. Ventilateur (`fan1_target` + `pwm1_enable`)
- Conversion `duty_pct` -> RPM linéaire dans `[fan1_min, fan1_max]` (`fan_duty_to_rpm`), bornée.
- `FanManualGuard::enter_manual` : écrit **d'abord** `fan1_target` (cible RPM déjà prête),
  puis `pwm1_enable = 1`, puis **relit** `pwm1_enable` (doit valoir `1`, sinon erreur -> Drop).
- `FanManualGuard` implémente `Drop` : **à toute sortie** (fin de boucle, `--once`, erreur `?`,
  panic déroulé), `pwm1_enable` est réécrit à **`2` (auto SMC)**. Un `--once` ne laisse donc
  jamais le ventilateur en manuel.

### 4. Non-ingérence avec le SMC matériel
Le SMC Apple dispose de ses propres seuils de protection thermique matérielle indépendants du système :
- `symd` surveille `package_c` vs `package_crit_c` (`temp1_crit` de `coretemp`, seuil critique matériel).
- Dès que `package_c >= package_crit_c`, `symd` :
  1. écrit immédiatement `pwm1_enable = 2` (rend la main au SMC) ;
  2. n'écrit **aucune** nouvelle cible manuelle ;
  3. émet un rapport explicite (`fan_released_to_auto: true`) puis **s'arrête** (`exit 0`).

## Filets de sécurité multicouches (défense en profondeur)

| Couche | Mécanisme | Protège contre |
| --- | --- | --- |
| Compilation | feature Cargo `apply` OFF par défaut, code d'écriture absent du binaire CI | Activation accidentelle du mode apply |
| Runtime | `--apply` + `--confirm-real-sys` + `euid==0` pour le vrai `/sys` | Lancement manuel maladroit ou service mal configuré |
| Processus | `Drop` de `FanManualGuard` -> `pwm1_enable=2` | Erreur IO, retour anticipé, `--once`, panic (unwind) |
| systemd (arrêt/crash) | `ExecStopPost=/usr/lib/symetric/restore-fan-auto.sh` | Sortie normale, crash, SIGTERM, arrêt de service |
| systemd (figement) | `WatchdogSec=15s` + envoi `WATCHDOG=1` (`NOTIFY_SOCKET`) à chaque cycle | Boucle infinie / blocage dans `symd` (tué par systemd -> `ExecStopPost` s'exécute) |
| Externe (hors processus) | `symd-fan-watchdog.timer` (toutes les 10 s) + `/run/symd/heartbeat` + script `symd-fan-watchdog.sh` | SIGKILL brutal, conteneur figé, mount namespace cassé, oubli d'`ExecStopPost` |
| Matériel | SMC Apple autonome | Protection thermique ultime indépendante du CPU/OS |

## Fichiers de déploiement (dans le dépôt — **non installés automatiquement**)

- `config/systemd/symd.service` : unité système (`ExecStart=/usr/bin/symd --apply --confirm-real-sys`,
  `WatchdogSec=15s`, `RuntimeDirectory=symd`, durcissement compatible `/sys` — attention :
  `ProtectSystem=full` et `ProtectKernelTunables` laissé à `no`, sinon `/sys` serait en lecture seule).
- `config/systemd/symd-fan-watchdog.service` + `.timer` : watchdog externe toutes les 10 s.
- `config/polkit/50-symetric.rules` : autorise le groupe Unix `symetric` à gérer **uniquement**
  `symd.service`, `symd-fan-watchdog.service` et `symd-fan-watchdog.timer` via `systemctl`
  (pas de `symd` lancé en root interactif, pas de shell root).
- `scripts/restore-fan-auto.sh` : remet `pwm1_enable=2` sur tous les `hwmon*` dont `name` = `applesmc`.
- `scripts/symd-fan-watchdog.sh` : vérifie fraîcheur du heartbeat (ou état inactif du service)
  et force `pwm1_enable=2` en cas de doute.

## Comment tester sans root (sûr à 100 %)

```bash
# Tests unitaires + intégration hermétiques sur faux /sys (tempdir) :
cargo test -p symd --features symd/apply
cargo clippy -p symd --all-targets --features symd/apply -- -D warnings

# Exécution manuelle du binaire avec feature apply sur une COPIE de fixture :
cargo build --release --features symd/apply
mkdir -p /tmp/opencode/apply-demo && cp -r tests/fixtures/macbookpro12_1 /tmp/opencode/apply-demo/fix
./target/release/symd --apply --once --json --profile performance \
  --sys-root /tmp/opencode/apply-demo/fix/sys \
  --proc-root /tmp/opencode/apply-demo/fix/proc
# Vérifier que la garde a restauré l'auto SMC à la sortie :
cat /tmp/opencode/apply-demo/fix/sys/class/hwmon/hwmon3/pwm1_enable   # -> 2
```

## Protocole de test réel contrôlé (UNIQUEMENT avec accord explicite de l'utilisateur)

À ce stade, **aucun test d'écriture sur le vrai `/sys` n'a été effectué**. Avant tout essai réel :
1. S'assurer que la machine est sur secteur, posée sur une surface plane, et qu'aucun autre outil
   de contrôle des ventilateurs (ex. autre instance de `symd`, script manuel) ne tourne.
2. Ouvrir un terminal de supervision `watch -n 0.5 'cat /sys/class/hwmon/hwmon*/temp1_input ...'`
   (ou `sensors`) pour observer `package_c`, `core_max`, `PCH` et `fan1_input` en direct.
3. Lancer un essai **bref et borné** en root :
   `sudo /usr/bin/symd --apply --confirm-real-sys --max-ticks 5 --interval-ms 1000 --profile balanced`
   (profil `balanced` : ventilateur déjà proche de la consigne SMC, montée/descente limitée par slew-rate).
4. À la fin des 5 cycles (~5 s), vérifier immédiatement :
   `cat /sys/class/hwmon/hwmon4/pwm1_enable` -> **doit afficher `2`**.
5. En cas de doute à tout moment : lancer `sudo sh scripts/restore-fan-auto.sh` (effet immédiat),
   ou tuer le processus (`Drop` ou `ExecStopPost` remet `pwm1_enable=2`).
