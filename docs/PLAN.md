# Plan complet — symetric

> **Comment suivre la progression :**
> - [`TODO.md`](../TODO.md) (à la racine) = liste de tâches cochée au fil de l'eau, la plus proche du quotidien.
> - Ce document = vision, architecture, décisions justifiées par la mesure, et critères d'acceptation de chaque lot.
> - Orthographe officielle : **`symetric`** (`s-y-m-e-t-r-i-c`, un seul `m`). Binaires : **`sym`** (CLI), **`symd`** (daemon système).

---

## 1. Vision et contraintes fondatrices

**`symetric`** est un projet de distribution Linux basée sur **Arch**, conçue d'abord pour le **MacBookPro12,1**
(13" début 2015, Intel Core i5-5257U Broadwell, 2 cœurs physiques / 4 threads, 8 Go de RAM DDR3, SSD PCIe,
écran Retina 2560×1600, chipset Intel Iris Graphics 6100, SMC Apple), avec :

1. **Des outils et daemons système écrits en Rust, 100 % maison** (`sym`, `symd`, `sym-sessiond`, `sym-shell`, `sym-lock`, `sym-greeter`).
2. **Un compositeur standard et officiel : Hyprland du dépôt officiel Arch `extra`** (pas de fork de compositeur Wayland à maintenir seul : on capitalise sur Hyprland et on construit notre session/shell/outils autour).
3. **Zéro dépendance aux outils habituels dans l'expérience finale** : pas de Waybar, Fuzzel, Mako, Quickshell, ni appels externes à `wpctl`, `brightnessctl`, `nmcli`, `playerctl`, `grim`. Nos daemons et clients parlent directement à **sysfs/hwmon** (via `sym-hal`), à **D-Bus** (NetworkManager/iwd, PulseAudio/PipeWire, UPower si présent ou HAL direct, MPRIS, Notifications, logind) et aux **protocoles Wayland officiels / wlr** (`zwlr_layer_shell_v1`, `ext_session_lock_v1`, `wlr-screencopy` si retenu pour les captures).
4. **Des gains prouvés par des mesures, jamais supposés.** Toute optimisation doit être comparée à une référence mesurée sur le même matériel (`scripts/bench-reference.sh` + `scripts/bench-compare.sh`).
5. **Honnêteté technique radicale** : quand une mesure contredit une hypothèse (ex. throttling supposé qui n'en est pas, ventilateur déjà à fond au repos, `pwm1` inexistant sur ce kernel), on corrige le plan publiquement au lieu de forcer le narratif.
6. **Sécurité système non négociable pendant le développement** :
   - Aucune modification du système hôte sans accord explicite de l'utilisateur.
   - Aucune écriture dans la vraie `/sys` en phase actuelle (`sym-hal` 100 % lecture seule ; `symd` dry-run exclusif qui refuse `dry_run = false` même avec `--dry-run`).
   - Compilations de production sur **GitHub Actions** (conteneur Arch Linux), pas sur le Mac. En local sur le Mac : seulement `cargo fmt`, `cargo check` et `cargo test -p <crate>`.
   - Tests et smoke-tests CI **100 % hermétiques** (faux `/sys` et `/proc` injectés via `--sys-root` / `--proc-root`).
   - Jamais de `-C target-cpu=native` : compilation release pour le CPU cible réel **Broadwell** (`-C target-cpu=broadwell`).

---

## 2. État d'avancement global par lot (miroir de `TODO.md`)

| Lot | Contenu | État | Avancement | Détail |
|-----|---------|------|------------|--------|
| **Lot 0** | Diagnostic & mesure de référence | ✅ Terminé | 100 % | Scripts testés, référence 60 s archivée, findings SMT vérifiés |
| **Lot 1** | Monorepo Rust & `sym-hal` | ✅ Terminé | 100 % | HAL lecture seule complète, 5/5 tests verts, 0 warning |
| **Lot 2** | `symd` (dry-run) & `sym hw` | ✅ Terminé | 100 % | 18/18 tests `symd`, 4/4 tests `sym`, refus `dry_run=false` / `--apply` |
| **Lot 3** | CI GitHub Actions Arch & artefacts | 🟡 Prête localement — **attend accord GitHub** | ~85 % | Workflow complet validé statiquement ; reste public/privé, push, run vert |
| **Lot 4** | `symd` mode `apply` sécurisé (root, systemd, watchdog SMC) | ⬜ À faire | 0 % | Écriture réelle limitée et supervisée (gouverneur, `no_turbo`, `fan1_target`) |
| **Lot 5** | Mesures complémentaires & optimisations système | 🟡 Amorcé (pistes mesurées) | ~20 % | Kernel boot 45 s, RAM à froid sans Chrome, TRIM LUKS, batterie 57 %, PCH |
| **Lot 6** | Session, Greeter, Shell natif, Verrouillage | ⬜ À faire | 0 % | `sym-sessiond`, `sym-shell`, `sym-lock` (`ext-session-lock-v1`), `sym-greeter` |
| **Lot 7** | Distribution complète (paquets signés, ISO, releases) | ⬜ À faire | 0 % | Dépôt pacman signé, profil archiso, benchmarks avant/après publiés |

**Progression globale vers la distribution `symetric` complète : ~14 %.**
**Progression sur le périmètre non-GUI immédiat demandé (Lots 0–3) : ~92 %** — seul le push GitHub (bloqué par ta décision) sépare ce périmètre de la complétion à 100 %.

---

## 3. Ce que les mesures réelles ont établi sur ce MacBookPro12,1 (et ce qu'elles invalident)

### 3.1 Référence `baseline` (28/12/2026, kernel `7.3.11-1-omarchy`)
Fichiers conservés dans `benchmarks/baseline-latest.{txt,json,csv,env}` (horodatés `baseline-20261228-221552.*`).

| Métrique | Valeur mesurée | Lecture honnête |
|---|---|---|
| Alimentation pendant le bench | **Batterie** (`Discharging`, 82 %) | La référence est **sur batterie**, pas sur secteur : toute comparaison future doit se faire dans le **même état d'alimentation** (`bench-compare.sh` affiche `POWER_SOURCE`). |
| Batterie santé / cycles | **57,0 %** / **1767 cycles** | Capacité pleine réelle `3 740 000` µAh vs conception `6 559 000` µAh : la batterie est fortement usée. Les optimisations d'autonomie (turbo sur batterie, gouverneur, veille) ont un fort intérêt, mais l'autonomie absolue reste plafonnée par l'usure physique. |
| Gouverneur / pilote | `schedutil` (`intel_cpufreq`), `no_turbo=0`, `max_perf_pct=100` | `intel_cpufreq` = mode passif d'Intel P-State : `scaling_governor` est exposé, mais **`energy_performance_preference` n'existe pas** dans `cpu0/cpufreq` sur ce kernel. Nos structures HAL utilisent `Option` et retournent `None` proprement. |
| Ventilateur au repos | **6198 tr/min** (min `1299`, max `6199`) | **Contre-intuitif et mesuré** : le ventilateur tourne déjà quasiment à **100 % de son max au repos** (`pwm1_enable = 2`, pilotage automatique SMC). On ne peut donc pas promettre un gain thermique spectaculaire en « accélérant le ventilateur » : il l'est déjà ! |
| Températures repos | Package **65,0 °C**, PCH **66,5 °C** | Package à 65 °C au repos avec ventilateur à 6198 tr/min indique un **châssis/enceinte chaud** ou une dissipation limitée (pâte thermique de 11 ans ? capteur SMC ambiant interne élevé ?). À investiguer en lecture seule avec les labels SMC `temp*_label`. |
| Charge CPU 60 s (4 workers SHA-256 OpenSSL 16 Ko) | Débit total **767 146 kB/s** (~767 MB/s) | Métrique de travail utile reproductible (et non une boucle synthétique creuse). |
| Températures en charge | Package min/moy/max/fin = **65,0 / 84,9 / 87,0 / 87,0 °C** ; PCH moy **72,0 °C** ; ventilateur moy **6199 tr/min** | Stabilisation thermique autour de 85–87 °C, ventilateur déjà au plafond (`6199`). Le seuil critique `coretemp` (`temp1_crit`) vaut **100 °C**. |
| Fréquences demandée & effective | `scaling_cur_freq` = **3100 MHz** (min/moy/max) ; `cpuinfo_avg_freq` (APERF/MPERF) = **3100 MHz** | Fréquence pleine turbo maintenue sans chute. |
| Compteurs `thermal_throttle` | `package_throttle_total_time_ms` et `core_throttle_total_time_ms` **n'augmentent pas** en charge | **Aucun throttling thermique CPU pendant ce test.** Première interprétation (« throttling caché ») réfutée par la mesure `core_id` ci-dessous et corrigée ouvertement. |
| Topologie réelle & Hyper-Threading | `core_id` : `cpu0`=0, `cpu1`=1, `cpu2`=0, `cpu3`=1 -> **2 cœurs physiques, 4 threads SMT** | Mini-benchs ciblés (`taskset`) : 2 workers sur le même `core_id` ≈ 204 MB/s chacun (~408 MB/s) ; 2 workers sur `core_id` distincts (`cpu0`+`cpu1`) = **380,5 + 376,8 ≈ 757 MB/s** ≈ **767 MB/s** à 4 threads. **L'Hyper-Threading n'apporte que ~1,3 % sur SHA-256 logiciel** (ports d'exécution saturés sur 2 threads d'un même cœur). Tout placement de charge doit se baser sur `topology/core_id`, jamais sur l'indice `cpuN` seul. |
| RAM « au repos » au moment du snapshot | **4257,7 MiB utilisés** / 7827,9 MiB (dispo 3570,2 MiB) ; zram orig 620,8 MiB / comp 298,5 MiB (`zstd`, `swappiness=100`, `page-cluster=0`) ; PSI mem `avg10=0.00` | **Ce n'est pas un boot minimal** : Chrome (~1,5 Go sur plusieurs processus), `quickshell` (**381,4 MiB**), OpenCode (~582 MiB) tournaient déjà. On retient **Quickshell ≈ 381 MiB RSS** comme cible de remplacement concrète pour `sym-shell`, mais il faut refaire une mesure **session nue sans Chrome** avant de chiffrer la RAM économisable par l'OS seul. Aucune pression mémoire PSI actuellement. |
| Temps de démarrage (`systemd-analyze`) | firmware **7,405 s** + loader **2,690 s** + kernel **44,965 s** + userspace **10,203 s** = **65,265 s** | **Le plus gros levier mesuré est le kernel : 44,965 s (69 % du boot total !)** alors que userspace systemd ne prend que 10,2 s. Cible prioritaire Lot 5 : comprendre où partent ces ~45 s (attentes matériel, initramfs, modules, probes lents). |
| Stockage / TRIM | LUKS actif, `dm-0` `discard_max_bytes=0`, `fstrim.timer` inactif | Le TRIM ne passe pas le conteneur LUKS (choix de sécurité par défaut d'Arch). À documenter et évaluer (impact durée de vie SSD vs sécurité de l'effacement crypto) — aucune modif sans accord. |
| Affichage / GPU / entrées | Retina `2560×1600` échelle `1.6`, VAAPI H.264 seulement, `intel_backlight` max `1388`, LED clavier `smc::kbd_backlight` | Points d'appui exacts pour `sym-shell` et `sym hw` (déjà lus par `sym-hal` : `backlight`, `keyboard_led`, `fans`, `batteries`). |

### 3.2 Interface réelle `applesmc` (vérifiée par `ls -l`, lecture seule)
Sur `hwmon` correspondant à `name = "applesmc"` (`hwmon4` actuellement, mais ce numéro change d'un boot à l'autre -> découverte **toujours par `name`** dans `sym-hal`) :

| Fichier | Permissions | Valeur actuelle | Conséquence pour `symd` |
|---|---|---|---|
| `fan1_input` | `0444` (lecture) | `6199` | RPM réel lu par HAL. |
| `fan1_min` | `0644` | `1299` | Borne basse RPM. |
| `fan1_max` | `0444` (lecture) | `6199` | Borne haute RPM. |
| `fan1_safe` | `0444` | présent | Seuil RPM plancher imposé par le SMC. |
| `fan1_target` | **`0644` (écriture root)** | présent | **Cible en tr/min (RPM)** — c'est ici que se projette `fan_target_rpm_estimate` si un jour le mode apply ventilateur est autorisé et testé. |
| `pwm1_enable` | **`0644` (écriture root)** | `2` | `2` = automatique SMC (actuel), `1` = manuel. Tout futur contrôle manuel **doit** revenir à `2` à l'arrêt ou en cas d'erreur (watchdog `ExecStopPost` systemd). |
| `pwm1` | **ABSENT** | — | Pas de consigne en % `0–255` exposée par ce kernel : impossible d'écrire un `pwm1` directement. D'où le calcul RPM de `symd`. |
| `fan1_manual` | **ABSENT** | — | Ancienne interface non présente sur ce kernel. |

**Conclusion planifiée** : le moteur de courbe de ventilateur de `symd` (hystérésis asymétrique, slew-rate, critique verrouillé, PCH, fail-safe) est déjà écrit et testé en unitaire/intégration. Sur cette machine, son mode apply futur devra (Lot 4, après accord explicite et étude contrôlée) convertir `duty_pct` en cible RPM bornée et piloter `fan1_target` + `pwm1_enable=1`, avec retour garanti à `pwm1_enable=2` et respect du fait que le **SMC Apple conserve ses propres protections thermiques matérielles**.

---

## 4. Architecture cible de l'écosystème `symetric`

### 4.1 Vue d'ensemble

```
Utilisateur / raccourcis Hyprland (officiel, paquet extra)
        |
        v
+------------------------------------------------------+
| sym (CLI unique Rust)                                |
|  sym hw [--json]          [FAIT]                     |
|  sym status / power / fan / bright / vol / net / ... [LOT 4+] |
|  sym lock / sym shot / sym launch ...      [LOT 6+]  |
+------------------------+-----------------------------+
                         | appel direct en lecture (HAL)
                         | + D-Bus system/session org.symetric.* (commandes contrôlées)
            +------------+-------------+
            v                          v
+---------------------------+  +----------------------------+
| symd (daemon système Rust)|  | Services D-Bus standards   |
| - lit capteurs via sym-hal|  | NetworkManager / iwd       |
| - courbes ventil + hyst.  |  | PipeWire (socket Pulse)    |
| - gouverneur CPU + no_turbo| | MPRIS players              |
| - santé batterie / AC     |  | logind (inhibit / sleep)   |
| - D-Bus org.symetric.daemon| | freedesktop.Notifications  |
| - dry-run seul aujourd'hui|  +----------------------------+
+-------------+-------------+
              | lit / (plus tard, mode apply supervisé root)
              v
        /sys, /proc (via sym-hal, HalPaths)
```

Session graphique (Lot 6) :
```
greetd (systemd) ---> sym-greeter (Wayland natif Rust, même moteur rendu que sym-shell)
                           | identifiants validés via greetd/PAM
                           v
                 sym-sessiond (service utilisateur systemd)
                    |-- lance Hyprland officiel avec config ~/.config/symetric/hyprland.conf
                    |-- lance sym-shell (barre/panneaux/lanceur/notifications via zwlr_layer_shell_v1)
                    |-- lance sym-lock (verrouillage réel via ext_session_lock_v1 + PAM/logind)
                    `-- gère l'inhibition veille / écran off via logind D-Bus
```

### 4.2 Rôles précis des composants maison

| Composant | Statut | Rôle | Interface publique / fichiers |
|---|---|---|---|
| **`sym-hal`** (crate lib) | ✅ Fait | Abstraction matérielle **100 % lecture seule** : CPU (topologie `core_id`, fréquences demandée/effective, throttling), thermique (`coretemp` par nom + `thermal_zone` fallback, PCH, fans), alimentation (`Mains`/`Battery`, filtre `scope=Device`, santé `energy_*` puis `charge_*`, `uevent` fallback), éclairage (`intel_backlight`, `kbd_backlight`), mémoire (`meminfo`, `zram`, PSI). | Rust API `Hal` ; feature `test-fixtures` non compilée en release. |
| **`symd`** (binaire daemon) | ✅ Fait (dry-run) ; apply prévu Lot 4 | Contrôle thermique & énergétique. Config TOML stricte (`deny_unknown_fields`), profils (`balanced`, `quiet`, `performance`, `battery_saver` + TOML), courbe ventilateur interpolée, hystérésis asymétrique, slew-rate, garde critique verrouillée, garde PCH, fail-safe capteur absent, choix gouverneur validé par `scaling_available_governors` avec repli sûr. | `/etc/symetric/symd.toml` ; plus tard socket D-Bus système `org.symetric.daemon`. CLI flags `--dry-run`, `--once`, `--json`, `--profile`, `--config`, `--sys-root`, `--proc-root`, `--max-ticks`, `--interval-ms`. |
| **`sym`** (binaire CLI) | ✅ `sym hw` fait | Interface unique humaine et scriptable (`--json` partout). Évoluera pour piloter `symd` par D-Bus (sans `sudo` interactif grâce à polkit) et remplacer les outils externes (`sym vol`, `sym bright`, `sym net`, `sym media`, `sym shot`, `sym lock`). | Appels utilisateur `sym ...` ; keybindings Hyprland appellent `sym`. |
| **`sym-sessiond`** | ⬜ Lot 6 | Orchestre la session graphique de l'utilisateur (démarrage ordonné, arrêt propre, réaction au changement de profil batterie/secteur via `symd`). | D-Bus `org.symetric.Session` ; service systemd `--user`. |
| **`sym-shell`** | ⬜ Lot 6 | Shell Wayland natif en Rust (`wayland-client`, `wayland-protocols`, `wayland-protocols-wlr`, `cosmic-text`, `tiny-skia` ou rendu adapté GPU Retina) : barre, lanceur, notifications, menus rapides. Cible mémoire : bien en dessous des ~381 MiB RSS observés pour Quickshell (à mesurer en conditions réelles). | Couches Wayland `zwlr_layer_shell_v1` ; D-Bus `org.freedesktop.Notifications` + `org.mpris.MediaPlayer2.*` + NetworkManager + PipeWire/Pulse. |
| **`sym-lock`** | ⬜ Lot 6 | Verrouillage d'écran sécurisé via le protocole officiel **`ext_session_lock_v1`** (supporté par Hyprland) — jamais une fenêtre plein écran contournable — et authentification PAM/logind. | Wayland `ext_session_lock_v1` ; PAM (`pam` crate ou liaison C minimale). |
| **`sym-greeter`** | ⬜ Lot 6 | Écran de connexion avant ouverture de session, exécuté sous `greetd` (composant C minimal et audité — ou greeter démarré via `greetd` IPC Rust), partage le moteur UI/rendu de `sym-shell`. | IPC `greetd` ; lancement session via `sym-sessiond`. |

### 4.3 Conventions partagées
- **Typographie officielle (choix utilisateur acté)** : **JetBrains Mono Nerd Font**.
  - Famille demandée au moteur de texte (`cosmic-text` via fontconfig) : **`JetBrainsMono Nerd Font`** (alias court `JetBrainsMono NF`, repli `monospace`).
  - Une seule police couvre **texte + icônes** (glyphes Nerd Fonts intégrés) dans `sym-shell`, `sym-lock`, `sym-greeter` et `sym` (mode TUI futur) : pas de police d'icônes externe à charger en mémoire.
  - Vérifié sur le système de dev : famille installée et résolue par `fc-list` (`JetBrainsMono Nerd Font` / `JetBrainsMono NF`).
  - Empreinte disque mesurée (`pacman -Si`) : `extra/ttf-jetbrains-mono-nerd` = **231,92 MiB** installés (toutes variantes), contre **9,82 MiB** pour le sous-ensemble basic de 4 styles (Regular/Bold/Italic/BoldItalic). Pour une distribution ciblant un SSD de laptop de 11 ans, on privilégie soit une dépendance standard à `ttf-jetbrains-mono-nerd` (simple, 100 % dépôt officiel Arch `extra`), soit un paquet `symetric-font` minimaliste ne contenant que les 4 styles essentiels sous licence SIL OFL (~9,8 MiB, **-95,8 %** de volume disque pour un rendu identique de la barre et des menus).
- **Bus D-Bus** : `org.symetric.daemon` (`symd`), `org.symetric.Session` (`sym-sessiond`), `org.symetric.Shell` (`sym-shell` — notifications, barre, panneaux).
- **Configurations** :
  - système : `/etc/symetric/symd.toml` (et futurs `/etc/symetric/*.toml`) ;
  - utilisateur : `~/.config/symetric/` (`shell.toml`, `hyprland.conf`, `lock.toml`, `profiles/*.toml`).
- **Codes retour CLI standards** : `0` succès ; `2` erreur d'arguments ou de configuration ; `3` refus de sécurité (ex. `dry_run=false` ou `--apply` dans `symd`) ; `1` erreur interne/IO inattendue. Pour `bench-reference.sh` : `3` garde-fou pré-charge, `4` arrêt thermique en charge (documenté dans son `--help`).
- **JSON compact** sur une ligne (`serde_json::to_string`) pour `--once`, et **JSON Lines** (une ligne JSON par cycle) pour les boucles — facile à consommer en CI (`grep`) comme en Rust (`serde_json`).

### 4.4 Stratégie CI et compilation
- **Local (sur le Mac)** : écriture du code, `cargo fmt --all`, `cargo check --workspace --locked`, `cargo test -p <crate> --locked`. Pas de compilation release, pas de `cargo run`, pas de `clippy` local, aucune écriture système.
- **CI (GitHub Actions, `.github/workflows/ci.yml` unique, conteneur `archlinux:latest`)** :
  1. Préparation `pacman` (avant `actions/checkout`) : `archlinux-keyring`, `Syu`, `rust`, `git`, `base-devel`, `pkgconf`, `zstd`, `ca-certificates`, `curl`.
  2. `actions/checkout@v7` (`persist-credentials: false`).
  3. `Swatinem/rust-cache@v2` (lit `CARGO_HOME` positionné via `$GITHUB_ENV` sur le chemin interne du conteneur).
  4. `cargo fmt --all -- --check` -> `cargo clippy --workspace --all-targets --locked -- -D warnings` -> `cargo test --workspace --locked`.
  5. `RUSTFLAGS` déterminé par `scripts/ci-target-cpu.sh MacBookPro12,1` = `-C target-cpu=broadwell` (auto-testé, refuse `native`), exporté via `$GITHUB_ENV` uniquement avant `cargo build --release --locked`.
  6. Smoke-tests des **binaires release** sur `tests/fixtures/macbookpro12_1/{sys,proc}` : assertions positives `grep` et tests négatifs sur les codes retour exacts (`3` pour `--apply` et `dry_run=false`, `2` pour conflit `--dry-run --apply` et profil inconnu).
  7. Empaquetage `dist/` (`sym`, `symd` strippés, `symd.toml`, `README.md`, `SHA256SUMS` vérifié par `sha256sum -c`) publié par `actions/upload-artifact@v7` (`if-no-files-found: error`, rétention 14 jours).
- **Plus tard (Lot 7)** : un second workflow `release.yml` (tags `v*`) construira les **paquets pacman** (`makepkg` en conteneur Arch propre) et signera le dépôt pacman avec une clé GPG stockée en secret GitHub Actions (jamais en clair), en vérifiant les signatures avant publication.

### 4.5 Garde-fou GitHub (à respecter strictement)
1. Aucun dépôt GitHub créé, aucun push effectué tant que l'utilisateur n'a pas répondu explicitement à **public ou privé** et donné son accord.
2. Un commit **local uniquement** (sans remote, sans push) peut être fait pour figer l'état propre.
3. Compte `gh` déjà authentifié sur la machine : utilisateur **`Nawal-alao`**, scopes `repo` présents (vérifié plus tôt). Nom de dépôt proposé : **`symetric`**.

---

## 5. Détail des lots et critères d'acceptation mesurables

### Lot 0 — Référence & benchmark — ✅ 100 %
Critères satisfaits : 3 chemins de code retour testés sur faux `/sys` ; rapport JSON valide sans python ; comptage correct 2 cœurs physiques / 4 logiques ; mesure réelle 60 s sauvegardée ; comparaison `bench-compare.sh` opérationnelle.

### Lot 1 — `sym-hal` — ✅ 100 %
Critères satisfaits : tests passent avec numéros `hwmon` mélangés (coretemp=`hwmon7`, applesmc=`hwmon3`, pch=`hwmon9`), souris `scope=Device` exclue même si `scope` n'est que dans `uevent`, `scope` absent accepté pour batterie système, fallback `thermal_zone` fonctionnel, aucune panique sur fichiers illisibles/absents, test automatique prouvant l'absence d'appels d'écriture dans les modules de production.

### Lot 2 — `symd` dry-run & `sym hw` — ✅ 100 %
Critères satisfaits : `dry_run = false` refusé avec code 3 même avec `--dry-run` CLI (y compris quand la coquille `dryrun = false` est testée -> refusée par `deny_unknown_fields` en code 2) ; `--apply` refusé (3) et `--dry-run --apply` exclusif (2) ; hystérésis/slew-rate testés numériquement sur 5 cycles mutés dans `tempdir` ; verrou critique maintenu à 90 °C (entre sortie 85 et entrée 95) et non relâché si capteur perdu ; PCH critique CPU froid déclenche 100 % ; plancher PCH non ralenti par slew-rate au 1er cycle ; repli gouverneur valide évite `userspace` ; `symd` dry-run ne modifie même pas le fichier `scaling_governor` du faux `/sys`.

### Lot 3 — CI Arch & artefacts — 🟡 Prête localement, attend accord utilisateur (~85 %)
**Reste à faire une fois ton accord donné :**
1. Créer le dépôt `symetric` via `gh repo create Nawal-alao/symetric --public|--private` (selon ton choix) et y ajouter le remote.
2. Pousser la branche `main` (commit local déjà préparé).
3. Observer le run CI (`gh run watch`), corriger si une étape échoue (notamment `clippy -D warnings` sur la toolchain Arch du jour, plus récente que la 1.100 locale, ou comportement pacman dans le conteneur), jusqu'à obtention d'un run entièrement vert.
4. Télécharger l'artefact `symetric-linux-x86_64-broadwell` dans un dossier temporaire (jamais installé dans le système), vérifier `sha256sum -c SHA256SUMS` et exécuter un test des binaires reçus avec `--sys-root`/`--proc-root` pointant sur les fixtures commitées (et éventuellement une simple lecture de `sym hw` sur le vrai `/sys`, 100 % lecture seule).
**Critère d'acceptation du Lot 3** : run GitHub Actions vert complet + artefact téléchargeable dont la somme SHA-256 est valide.

### Lot 4 — `symd` mode apply sécurisé — ⬜ 0 %
- Architecture : séparer `decide` (pur, actuel) de `apply` (effets de bord bornés) ; ne jamais permettre à l'API pure de toucher à `std::fs::write`.
- Politique d'écriture :
  - gouverneur : toutes les policies cpufreq présentes (relire et vérifier ; vérifier la portée des policies via `affected_cpus` pour ne pas supposer que `cpu0` contrôle tout) ;
  - `no_turbo` : uniquement si le fichier existe, et uniquement si le profil l'autorise et que `disable_turbo_*` est activé ;
  - ventilateur : interface RPM `fan1_target` + `pwm1_enable` uniquement après un test réel bref validé par l'utilisateur ; retour à `pwm1_enable = 2` obligatoire à l'arrêt du service (`ExecStopPost` systemd), en cas de panique de la boucle ou perte capteur prolongée.
- Sécurité d'accès : daemon système root minimal avec socket D-Bus `org.symetric.daemon` + règles **polkit** pour que `sym` (utilisateur normal) puisse changer de profil ou lire l'état sans lancer le daemon en root manuellement.
**Critères d'acceptation mesurables** :
- tests d'intégration `apply` passant sur un faux `/sys` inscriptible dans `tempdir` (vérifiant valeur écrite, relecture, refus d'écrire hors racine configurée, restauration `pwm1_enable=2` sur arrêt d'urgence simulé) ;
- en conditions réelles sur batterie, comparaison `balanced` vs `battery_saver` via `bench-reference.sh` / `bench-compare.sh` montrant le delta de consommation/températures sans déclencher de throttling thermique ni dépasser 95 °C en charge contrôlée.

### Lot 5 — Optimisations système prioritaires guidées par la mesure — 🟡 ~20 %
1. **Boot kernel (44,965 s sur 65,265 s)** — priorité n°1 chiffrée :
   - collecte lecture seule : `systemd-analyze time`, `systemd-analyze critical-chain`, `journalctl -b -k -o short-monotonic`, `journalctl -b -u systemd-modules-load` ;
   - identification des trous temporels (`> 1 s` entre lignes kernel ou initramfs) : drivers USB/Thunderbolt, Wi-Fi/Broadcom `wl` ou brcmfmac (à vérifier matériel Wi-Fi exact du 12,1), Bluetooth, `applesmc`, attente `/dev/disk/by-uuid`, déchiffrement LUKS ou keyfile initramfs, taille/décompression initramfs (`zstd` vs autres) ;
   - livrable possible : preset mkinitcpio ciblé (modules `MODULES` explicites pour ce Mac au lieu d'un hook `autodetect` trop large, ou au contraire vérifier qu'un module essentiel n'est pas chargé tardivement) et/ou kernel custom compilé en CI (`-C target-cpu=broadwell` côté userspace, config kernel Broadwell sans pilotes serveur inutiles) — uniquement si une mesure démontre un gain net et un chemin de retour au kernel Arch officiel reste installé.
   - **Critère mesurable** : `BOOT_KERNEL_S` réduit de façon reproductible (médiane de 3 boots comparés via `bench-reference.sh --skip-load`), sans perte de fonctionnalité Wi-Fi/clavier/SSD.
2. **Firmware + loader (10,095 s cumulés)** : analyser config chargeur (timeout menu boot). Ne toucher à aucune variable EFI de sécurité Apple. Gain mesuré sur `BOOT_LOADER_S`.
3. **RAM de session nue** : mesure `--skip-load` après redémarrage propre sans Chrome ni agent lancé pour établir la vraie base OS ; ensuite comparaison session Omarchy actuelle vs future session `sym-shell` minimale (`RAM_USED_MIB` et RSS de `sym-shell` vs Quickshell).
4. **Batterie et chaleur de fond** : étude des capteurs SMC (`temp*_label` exposés par `applesmc`) pour comprendre le package à 65 °C au repos ; mesure autonomie avec `no_turbo=1` sur batterie (`disable_turbo_on_battery`) et `fan1_min`/plancher PCH cohérent avec l'air chaud du châssis. Rappel : batterie à 57 % de santé -> communiquer des minutes/Wh mesurés, pas des promesses génériques.
5. **TRIM / LUKS / SSD** : documenter l'option `discard` de `/etc/crypttab` (`luks,allow-discards` / `no-read-workqueue` etc. selon kernel) et `fstrim.timer` avec le compromis sécurité/usure SSD, pour décision explicite.

### Lot 6 — Session, Greeter, Shell natif, Lock — ⬜ 0 %
Ordre recommandé pour livrer tôt du testable sur le vrai bureau (sans casser la session Omarchy existante, via une session Hyprland séparée lancée sur un autre TTY) :
1. Socle IPC et configuration utilisateur commune (`serde` + TOML + D-Bus via `zbus` en Rust async ou threads ciblés, à évaluer selon empreinte binaire et simplicité).
2. **`sym-lock` d'abord** (petit périmètre, protocole strict `ext-session-lock-v1`, testé sur session Hyprland de test avant usage quotidien — jamais verrouiller la session principale sans voie de secours testée). Interface PAM et tests sur compte de test / mauvais mot de passe / bon mot de passe.
3. **`sym-shell` en modules progressifs** :
   - Étape A : barre supérieure `zwlr_layer_shell_v1` minimaliste (rendu `tiny-skia` + `cosmic-text` avec **JetBrains Mono Nerd Font** (`JetBrainsMono Nerd Font`) pour texte, accents français, chiffres et glyphes icônes Nerd Font sur Retina échelle `1.6`, mise à l'échelle fractionnelle via `wp_fractional_scale_v1` + `wp_viewporter` — important pour que le texte soit net à 1.6 sur écran 2560×1600 !).
   - Étape B : intégrations D-Bus réelles (batterie/alimentation via `sym-hal` local ou `org.symetric.daemon` ; réseau via `org.freedesktop.NetworkManager` ou `net.connman.iwd` selon service actif détecté sur le bus ; volume via protocole client Pulse/PipeWire natif sans binaire externe ; médias via MPRIS `org.mpris.MediaPlayer2.*` ; luminosité via `sym`/`symd` sur `intel_backlight` — toujours en respectant `max_brightness`).
   - Étape C : lanceur d'applications (parsing `.desktop` selon spec freedesktop : `Name`, `Exec`, `Icon`, `Terminal`, `OnlyShowIn`/`NotShowIn`, suppression des entrées `NoDisplay`, filtrage insensible à la casse et aux accents, lancement direct sans shell intermédiaire non contrôlé) et centre de notifications (`org.freedesktop.Notifications` D-Bus complet : `Notify`, `CloseNotification`, `GetCapabilities`, `GetServerInformation`, actions, hint `urgency`).
   - **Critère d'acceptation Lot 6** : session de test Hyprland complète utilisable au quotidien 2 h sans plantage ni fuite RSS (> 10 % d'augmentation RSS après 2 h rejetée), RSS médian de `sym-shell` mesuré et publié, verrouillage testé (`loginctl lock-session` déclenche bien `sym-lock` et seul un mot de passe valide déverrouille).
4. **`sym-sessiond`** (service utilisateur systemd liant tout, reconnexion D-Bus propre, gestion cycle de vie au suspend/resume logind).
5. **`sym-greeter`** (sur `greetd` en TTY dédié testé avant remplacement de l'écran de connexion actuel, avec configuration de secours conservée).

### Lot 7 — Distribution `symetric` complète — ⬜ 0 %
1. **Paquets Arch officiels-compatibles** construits dans des conteneurs Arch via `makepkg` en CI release (aucune compilation sur le Mac) : `symetric-core` (`sym` + `symd` + `/etc/symetric/symd.toml` + unité `symd.service`), puis `symetric-shell` (`sym-shell` + `sym-lock` + `sym-sessiond`), `symetric-greeter` (`sym-greeter` + config `greetd`).
2. **Dépôt pacman signé** : signature détachée `.sig` de chaque paquet + base de données `symetric.db.tar.zst` signée (`repo-add --sign`), publié en artefacts de release GitHub / Pages ou hébergement statique ; clé publique GPG fournie dans un paquet `symetric-keyring` avec `pacman-key` — jamais de `SigLevel = Never` dans la configuration proposée.
3. **Hyprland officiel** déclaré en dépendance pacman (`depends=('hyprland' 'greetd' ...)` depuis les dépôts officiels Arch), de sorte que `pacman` installe et met à jour Hyprland normalement.
4. **ISO / profil d'installation** : profil `archiso` maison (dans un sous-dossier `archiso/` du monorepo, compilé en CI Arch ou script d'installation documenté à côté d'une Arch existante d'abord — plus sûr au début qu'une ISO aveugle : on commence par un **script d'installation/idempotent sur Arch existant** testé en VM QEMU avant toute ISO bootable sur vrai Mac).
5. **Reproductibilité & preuve** : chaque release publie les binaires, leurs `SHA256SUMS`, le résultat CI et un rapport `benchmarks/` avant/après réalisé sur MacBookPro12,1 avec `scripts/bench-compare.sh`.

---

## 6. Risques identifiés et parades

| Risque | Impact | Parade retenue |
|---|---|---|
| Batterie très usée (57 %) ou ventilateur déjà à fond au repos | Gains thermiques/bruit limités par la physique | Cibler l'efficacité énergétique (`no_turbo`, gouverneurs, charge CPU efficace sur 2 vrais cœurs physiques), la chauffe parasite et l'autonomie mesurée en Wh, pas des promesses irréalistes. |
| SMC Apple impose ses propres limites | Une consigne logicielle mal conçue pourrait entrer en conflit ou être ignorée | Ne jamais forcer en dessous du minimum SMC ; revenir à `pwm1_enable=2` automatique via `ExecStopPost` systemd ; limiter la vitesse de variation (slew-rate). |
| Pas d'interface `pwm1` sur ce kernel | Consigne en % ne s'écrit pas directement | Convertir en RPM (`fan_target_rpm_estimate`) vers `fan1_target` uniquement après test réel contrôlé. |
| Écriture fan/CPU sur mauvais `hwmon` après redémarrage | Modification d'un mauvais capteur | Découverte **par `name`** (`applesmc`, `coretemp`, `pch_*`), jamais par numéro `hwmonN` — déjà implémenté et testé avec numéros mélangés. |
| Perte de contrôle du verrouillage d'écran (`sym-lock`) | Session bloquée | Protocole officiel `ext-session-lock-v1` uniquement, tests d'abord en session TTY secondaire, raccourci d'urgence tty (`Ctrl+Alt+F*`) documenté, jamais d'auto-start non testé. |
| Fork de maintenance Hyprland | Charge de maintenance insoutenable sur 11 ans | **Hyprland officiel `extra` Arch**, configuration externe générée par `sym-sessiond`, zéro patch du compositeur. |
| Écriture accidentelle `/sys` pendant tests/dev | Modification système non autorisée | `sym-hal` sans aucun code d'écriture ; `symd` refuse `dry_run=false` ; tests sur `tempdir` et `--sys-root` ; CI smoke-tests passés exclusivement sur `tests/fixtures/...` ; binaires compilés en CI. |
