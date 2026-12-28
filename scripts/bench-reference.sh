#!/usr/bin/env bash
# symetric — Script de mesure de référence (performance / thermique / RAM / boot)
#
# Objectif : produire une référence reproductible AVANT/APRÈS optimisation.
# Mesures produites :
#   - température CPU (package + cœurs), température PCH, RPM ventilateur, MHz CPU
#     pendant une charge CPU soutenue (60 s par défaut, 4 workers sha256 OpenSSL),
#     avec débit SHA-256 agrégé en kB/s (métrique de performance réelle) ;
#   - RAM au repos (MemTotal, MemAvailable, RAM réellement utilisée, zram, top RSS) ;
#   - temps de boot (firmware / loader / kernel / userspace via systemd-analyze).
#
# Sécurité :
#   - AUCUN sudo, AUCUNE écriture dans /sys ou /proc (lecture seule) ;
#   - garde-fou pré-charge : refuse de lancer la charge si le CPU ou le PCH sont
#     déjà trop chauds au repos (code retour 3, rapport de repos quand même écrit) ;
#   - garde-fou en charge : coupe immédiatement les workers si température limite
#     atteinte (code retour 4, résultats partiels conservés).
#
# Dépendances : bash, coreutils, awk, sed, ps, systemd-analyze (optionnel), openssl (recommandé).
# Sorties dans --out : <label>-<horodatage>.{txt,json,csv,env} + liens <label>-latest.*.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEFAULT_OUT="$(cd "$SCRIPT_DIR/.." 2>/dev/null && pwd || pwd)/benchmarks"

LABEL="baseline"
LOAD_SECS=60
INTERVAL_SECS=2
OUT_DIR="$DEFAULT_OUT"
SKIP_LOAD=0
FORCE_LOAD=0
MAX_IDLE_TEMP=85
MAX_PCH_IDLE_TEMP=85
MAX_LOAD_TEMP=97
MAX_LOAD_PCH_TEMP=95
SYS_ROOT="/sys"
PROC_ROOT="/proc"
WORKERS_OPT=""
PIN_CPUS=""

usage() {
  cat <<'EOF'
Usage: bench-reference.sh [OPTIONS]

Options:
  --label NAME              Nom de la série (défaut: baseline)
  --load-seconds N          Durée de charge CPU en secondes (défaut: 60)
  --sample-interval N       Intervalle d'échantillonnage en secondes (défaut: 2)
  --out DIR                 Dossier de sortie (défaut: ./benchmarks à côté du projet)
  --skip-load               Mesure uniquement repos (RAM, capteurs) et temps de boot
  --workers N               Nombre de workers de charge (défaut: nproc, ex. 2 pour 2 cœurs physiques)
  --pin-cpus LIST           Liste de CPU logiques séparés par virgule (ex. 0,1) épinglés 1 par worker via taskset
  --max-idle-temp C         Seuil CPU pré-charge, abandon si dépassé (défaut: 85 °C)
  --max-pch-temp C          Seuil PCH pré-charge, abandon si dépassé (défaut: 85 °C)
  --max-load-temp C         Seuil CPU en charge, coupe la charge si dépassé (défaut: 97 °C)
  --max-load-pch C          Seuil PCH en charge, coupe la charge si dépassé (défaut: 95 °C)
  --sys-root PATH           Racine /sys alternative (tests sur fausse arborescence)
  --proc-root PATH          Racine /proc alternative (tests sur fausse arborescence)
  -h, --help                Affiche cette aide

Codes retour :
  0 = succès complet (ou --skip-load demandé explicitement)
  2 = erreur d'arguments
  3 = charge refusée par le garde-fou thermique pré-charge (rapport de repos écrit)
  4 = charge interrompue par le garde-fou thermique en cours de test (partiel écrit)
EOF
}

is_uint() { [[ "$1" =~ ^[0-9]+$ ]] && (( 10#$1 >= 1 )); }

while [[ $# -gt 0 ]]; do
  case "$1" in
    --label) LABEL="${2:?--label requiert une valeur}"; shift 2 ;;
    --load-seconds)
      is_uint "${2:-}" || { echo "Erreur: --load-seconds doit être un entier >= 1" >&2; exit 2; }
      LOAD_SECS=$((10#$2)); shift 2 ;;
    --sample-interval)
      is_uint "${2:-}" || { echo "Erreur: --sample-interval doit être un entier >= 1" >&2; exit 2; }
      INTERVAL_SECS=$((10#$2)); shift 2 ;;
    --out) OUT_DIR="${2:?--out requiert un dossier}"; shift 2 ;;
    --skip-load) SKIP_LOAD=1; shift ;;
    --workers)
      is_uint "${2:-}" || { echo "Erreur: --workers doit être un entier >= 1" >&2; exit 2; }
      WORKERS_OPT="$((10#$2))"; shift 2 ;;
    --pin-cpus) PIN_CPUS="${2:?--pin-cpus requiert une liste ex. 0,1}"; shift 2 ;;
    --max-idle-temp) MAX_IDLE_TEMP="${2:?valeur requise}"; shift 2 ;;
    --max-pch-temp) MAX_PCH_IDLE_TEMP="${2:?valeur requise}"; shift 2 ;;
    --max-load-temp) MAX_LOAD_TEMP="${2:?valeur requise}"; shift 2 ;;
    --max-load-pch) MAX_LOAD_PCH_TEMP="${2:?valeur requise}"; shift 2 ;;
    --sys-root) SYS_ROOT="${2:?chemin requis}"; shift 2 ;;
    --proc-root) PROC_ROOT="${2:?chemin requis}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Option inconnue: $1" >&2; usage >&2; exit 2 ;;
  esac
done

for pair in "$MAX_IDLE_TEMP" "$MAX_PCH_IDLE_TEMP" "$MAX_LOAD_TEMP" "$MAX_LOAD_PCH_TEMP"; do
  [[ "$pair" =~ ^[0-9]+([.][0-9]+)?$ ]] || { echo "Erreur: seuil invalide: $pair" >&2; exit 2; }
done

mkdir -p "$OUT_DIR"
WORKDIR="$(mktemp -d "${TMPDIR:-/tmp}/sym-bench.XXXXXX")"
PIDS=()

cleanup() {
  if [[ ${#PIDS[@]} -gt 0 ]]; then
    kill "${PIDS[@]}" 2>/dev/null || true
    for p in "${PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
  fi
  rm -rf "$WORKDIR"
}
trap cleanup EXIT INT TERM

cat_opt() { if [[ -r "$1" ]]; then cat "$1" 2>/dev/null || true; fi; }

# Renvoie : "<pkg_c> <core_max_c> <pch_c> <fan_rpm>" (valeurs -1.0 / -1 si absentes)
read_thermal() {
  local pkg="-1.0" coremax="-1.0" pch="-1.0" fan="-1"
  local d name f lbl idx val
  local core_sum="" fan_min="" fan_max=""
  for d in "$SYS_ROOT"/class/hwmon/hwmon*; do
    [[ -d "$d" ]] || continue
    name="$(cat_opt "$d/name")"
    case "$name" in
      coretemp)
        for f in "$d"/temp*_label; do
          [[ -r "$f" ]] || continue
          lbl="$(cat_opt "$f")"
          idx="${f##*temp}"; idx="${idx%_label}"
          [[ -r "$d/temp${idx}_input" ]] || continue
          val="$(awk -v v="$(cat_opt "$d/temp${idx}_input")" 'BEGIN{if(v==""){print "-1.0"}else{printf "%.1f", v/1000}}')"
          if [[ "$lbl" == "Package id 0" ]]; then
            pkg="$val"
          elif [[ "$lbl" == Core* ]]; then
            core_sum="$core_sum $val"
          fi
        done
        ;;
      pch_*)
        val="$(awk -v v="$(cat_opt "$d/temp1_input")" 'BEGIN{if(v==""){print "-1.0"}else{printf "%.1f", v/1000}}')"
        [[ "$pch" == "-1.0" ]] && pch="$val"
        ;;
      applesmc)
        fan="$(cat_opt "$d/fan1_input")"
        [[ "$fan" =~ ^[0-9]+$ ]] || fan="-1"
        ;;
    esac
  done
  coremax="$(awk -v all="$core_sum" -v pkg="$pkg" 'BEGIN{
    m=-1; n=split(all,a," "); for(i=1;i<=n;i++){if(a[i]+0>m) m=a[i]+0}
    if(m<0 && pkg>0) m=pkg; printf "%.1f", m
  }')"
  printf '%s %s %s %s\n' "$pkg" "$coremax" "$pch" "$fan"
}

# Renvoie : "<req_min> <req_avg> <req_max> <eff_min> <eff_avg> <eff_max>" (MHz)
# - req = scaling_cur_freq (fréquence demandée au CPU par le pilote)
# - eff = cpuinfo_avg_freq (fréquence EFFECTIVE mesurée par les compteurs APERF/MPERF,
#   seule métrique qui révèle le throttling thermique/puissance sur intel_cpufreq)
read_freqs() {
  local req_vals="" eff_vals="" c f
  for c in "$SYS_ROOT"/devices/system/cpu/cpu[0-9]*; do
    [[ -d "$c" ]] || continue
    f="$c/cpufreq/scaling_cur_freq"
    [[ -r "$f" ]] && req_vals="$req_vals $(cat_opt "$f")"
    f="$c/cpufreq/cpuinfo_avg_freq"
    [[ -r "$f" ]] && eff_vals="$eff_vals $(cat_opt "$f")"
  done
  awk -v req="$req_vals" -v eff="$eff_vals" '
    function stats(str, out,   n,a,i,v,cnt,s,mn,mx) {
      n=split(str,a," "); cnt=0; s=0; mn=-1; mx=-1
      for(i=1;i<=n;i++){if(a[i]+0>0){v=(a[i]+0)/1000; s+=v; cnt++; if(mn<0||v<mn)mn=v; if(mx<0||v>mx)mx=v}}
      if(cnt==0){out[0]=-1; out[1]=-1; out[2]=-1} else {out[0]=int(mn+0.5); out[1]=int(s/cnt+0.5); out[2]=int(mx+0.5)}
    }
    BEGIN{
      stats(req, r); stats(eff, e)
      printf "%d %d %d %d %d %d\n", r[0], r[1], r[2], e[0], e[1], e[2]
    }'
}

now_ms() { awk '{printf "%d", $1*1000}' "$PROC_ROOT/uptime"; }

sleep_until_ms() {
  local target="$1" now rem
  now="$(now_ms)"
  rem=$(( target - now ))
  if (( rem > 0 )); then
    sleep "$(awk -v r="$rem" 'BEGIN{printf "%.3f", r/1000}')"
  fi
}

dur2sec() {
  awk -v s="$1" 'BEGIN{
    sec=0;
    if (match(s, /[0-9]+(\.[0-9]+)?ms/)) { sec += (substr(s,RSTART,RLENGTH-2)+0)/1000; sub(/[0-9]+(\.[0-9]+)?ms/,"",s); }
    if (match(s, /[0-9]+min/)) { sec += (substr(s,RSTART,RLENGTH-3)+0)*60; sub(/[0-9]+min/,"",s); }
    if (match(s, /[0-9]+(\.[0-9]+)?s/)) { sec += (substr(s,RSTART,RLENGTH-1)+0); }
    printf "%.3f", sec
  }'
}

# ---------------------------------------------------------------------------
# 1. Contexte matériel et état initial
# ---------------------------------------------------------------------------
PRODUCT_NAME="$(cat_opt "$SYS_ROOT/class/dmi/id/product_name")"
[[ -n "$PRODUCT_NAME" ]] || PRODUCT_NAME="unknown"
KERNEL_VER="$(cat_opt "$PROC_ROOT/sys/kernel/osrelease")"
[[ -n "$KERNEL_VER" ]] && KERNEL_VER="$(uname -r)"
CPU_MODEL="$(awk -F': *' '/^model name/{print $2; exit}' "$PROC_ROOT/cpuinfo" 2>/dev/null || true)"
CPU_LOGICAL_CPUS="$(find "$SYS_ROOT/devices/system/cpu" -maxdepth 1 -type d -name 'cpu[0-9]*' 2>/dev/null | wc -l)"
CPU_PHYSICAL_CORES="$(for t in "$SYS_ROOT"/devices/system/cpu/cpu[0-9]*/topology; do
  [[ -d "$t" ]] || continue
  printf '%s:%s\n' "$(cat_opt "$t/physical_package_id")" "$(cat_opt "$t/core_id")"
done | sort -u | awk 'NF' | wc -l)"
[[ "$CPU_PHYSICAL_CORES" -gt 0 ]] 2>/dev/null || CPU_PHYSICAL_CORES="$CPU_LOGICAL_CPUS"

GOVERNOR="$(cat_opt "$SYS_ROOT/devices/system/cpu/cpu0/cpufreq/scaling_governor")"
DRIVER="$(cat_opt "$SYS_ROOT/devices/system/cpu/cpu0/cpufreq/scaling_driver")"
MIN_KHZ="$(cat_opt "$SYS_ROOT/devices/system/cpu/cpu0/cpufreq/cpuinfo_min_freq")"
MAX_KHZ="$(cat_opt "$SYS_ROOT/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")"
NO_TURBO="$(cat_opt "$SYS_ROOT/devices/system/cpu/intel_pstate/no_turbo")"
MAX_PERF_PCT="$(cat_opt "$SYS_ROOT/devices/system/cpu/intel_pstate/max_perf_pct")"
GOV_PERF="${GOVERNOR:-unknown}"

AC_ONLINE=""
for d in "$SYS_ROOT"/class/power_supply/*; do
  [[ -d "$d" ]] || continue
  [[ "$(cat_opt "$d/type")" == "Mains" ]] || continue
  o="$(cat_opt "$d/online")"
  if [[ "$o" == "1" ]]; then AC_ONLINE=1; elif [[ -z "$AC_ONLINE" ]]; then AC_ONLINE="${o:-0}"; fi
done
POWER_SOURCE="unknown"
if [[ "$AC_ONLINE" == "1" ]]; then POWER_SOURCE="ac"; elif [[ "$AC_ONLINE" == "0" ]]; then POWER_SOURCE="battery"; fi

BAT_CAP=""; BAT_STATUS=""; BAT_CYCLES=""; BAT_HEALTH_PCT=""
for d in "$SYS_ROOT"/class/power_supply/*; do
  [[ -d "$d" ]] || continue
  [[ "$(cat_opt "$d/type")" == "Battery" ]] || continue
  scope="$(cat_opt "$d/scope")"
  [[ "$scope" == "Device" ]] && continue
  BAT_CAP="$(cat_opt "$d/capacity")"
  BAT_STATUS="$(cat_opt "$d/status")"
  BAT_CYCLES="$(cat_opt "$d/cycle_count")"
  ch_full="$(cat_opt "$d/charge_full")"; ch_des="$(cat_opt "$d/charge_full_design")"
  en_full="$(cat_opt "$d/energy_full")"; en_des="$(cat_opt "$d/energy_full_design")"
  BAT_HEALTH_PCT="$(awk -v cf="$ch_full" -v cd="$ch_des" -v ef="$en_full" -v ed="$en_des" 'BEGIN{
    if(cf!="" && cd+0>0) printf "%.1f", cf/cd*100;
    else if(ef!="" && ed+0>0) printf "%.1f", ef/ed*100; else print ""
  }')"
  break
done

# RAM au repos (avant charge)
read -r MEM_TOTAL_MIB MEM_AVAIL_MIB MEM_USED_MIB MEM_FREE_MIB MEM_CACHED_MIB SWAP_TOTAL_MIB SWAP_FREE_MIB < <(
  awk '
    $1=="MemTotal:"{t=$2} $1=="MemAvailable:"{a=$2} $1=="MemFree:"{f=$2}
    $1=="Cached:"{c=$2} $1=="SwapTotal:"{st=$2} $1=="SwapFree:"{sf=$2}
    END{printf "%.1f %.1f %.1f %.1f %.1f %.1f %.1f\n", t/1024, a/1024, (t-a)/1024, f/1024, c/1024, st/1024, sf/1024}' "$PROC_ROOT/meminfo"
)
ZRAM_ORIG_MIB="0"; ZRAM_COMP_MIB="0"
if [[ -r "$SYS_ROOT/block/zram0/mm_stat" ]]; then
  read -r ZRAM_ORIG_MIB ZRAM_COMP_MIB < <(awk '{printf "%.1f %.1f\n", $1/1048576, $2/1048576}' "$SYS_ROOT/block/zram0/mm_stat")
fi
TOP_PROCS="$(ps -eo rss=,comm= --sort=-rss 2>/dev/null | awk 'NR<=8{printf "  %8.1f MiB  %s\n", $1/1024, $2}' || true)"
PSI_MEM="$(cat_opt "$PROC_ROOT/pressure/memory")"
PSI_MEM_SOME="$(awk '/^some /{for(i=1;i<=NF;i++) if($i ~ /^avg10=/){sub("avg10=","",$i); print $i}}' <<<"$PSI_MEM")"

# Temps de boot (seulement si on interroge le vrai /sys et systemd-analyze existe)
BOOT_RAW=""
BOOT_FW=""; BOOT_LOADER=""; BOOT_KERNEL=""; BOOT_USER=""; BOOT_TOTAL=""
if [[ "$SYS_ROOT" == "/sys" ]] && command -v systemd-analyze >/dev/null 2>&1; then
  BOOT_RAW="$(systemd-analyze 2>/dev/null || true)"
  line1="$(head -n1 <<<"$BOOT_RAW" || true)"
  if [[ -n "$line1" ]]; then
    p_fw="$(sed -nE 's/.*in ([^+]+)\(firmware\).*/\1/p' <<<"$line1")"
    p_ld="$(sed -nE 's/.*\+\s*([^+]+)\(loader\).*/\1/p' <<<"$line1")"
    p_kr="$(sed -nE 's/.*\+\s*([^+]+)\(kernel\).*/\1/p' <<<"$line1")"
    p_us="$(sed -nE 's/.*\+\s*([^+]+)\(userspace\).*/\1/p' <<<"$line1")"
    p_tt="$(sed -nE 's/.*=\s*(.+)$/\1/p' <<<"$line1")"
    [[ -n "$p_fw" ]] && BOOT_FW="$(dur2sec "$p_fw")"
    [[ -n "$p_ld" ]] && BOOT_LOADER="$(dur2sec "$p_ld")"
    [[ -n "$p_kr" ]] && BOOT_KERNEL="$(dur2sec "$p_kr")"
    [[ -n "$p_us" ]] && BOOT_USER="$(dur2sec "$p_us")"
    [[ -n "$p_tt" ]] && BOOT_TOTAL="$(dur2sec "$p_tt")"
  fi
fi

# ---------------------------------------------------------------------------
# 2. Boucle d'échantillonnage et charge
# ---------------------------------------------------------------------------
STAMP="$(date +%Y%m%d-%H%M%S)"
BASE="$OUT_DIR/${LABEL}-${STAMP}"
CSV_FILE="$BASE.csv"
printf 'phase,elapsed_s,package_c,core_max_c,pch_c,fan_rpm,cpu_req_min_mhz,cpu_req_avg_mhz,cpu_req_max_mhz,cpu_eff_min_mhz,cpu_eff_avg_mhz,cpu_eff_max_mhz,load1\n' > "$CSV_FILE"

sample_row() {
  local phase="$1" elapsed_ms="$2" pkg core pch fan rmin ravg rmax emin eavg emax load1
  read -r pkg core pch fan < <(read_thermal)
  read -r rmin ravg rmax emin eavg emax < <(read_freqs)
  load1="$(awk '{print $1}' "$PROC_ROOT/loadavg" 2>/dev/null || echo 0)"
  local el_s
  el_s="$(awk -v m="$elapsed_ms" 'BEGIN{printf "%.2f", m/1000}')"
  printf '%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s\n' "$phase" "$el_s" "$pkg" "$core" "$pch" "$fan" "$rmin" "$ravg" "$rmax" "$emin" "$eavg" "$emax" "$load1" >> "$CSV_FILE"
}

# Échantillons de repos juste avant charge
IDLE_START_MS="$(now_ms)"
for i in 0 1 2; do
  sample_row "idle_pre" "$(( $(now_ms) - IDLE_START_MS ))"
  [[ "$i" -lt 2 ]] && sleep 1
done

read -r IDLE_PKG IDLE_CORE IDLE_PCH IDLE_FAN < <(read_thermal)
LOAD_STATUS="completed"
LOAD_ABORT_REASON=""
ABORTED=0
LOAD_SKIPPED=0
SHA_KBS_TOTAL="0"
LOAD_BACKEND="none"
WORKER_COUNT=0

if [[ "$SKIP_LOAD" -eq 1 ]]; then
  LOAD_STATUS="skipped_requested"
else
  idle_too_hot="$(awk -v p="$IDLE_PKG" -v t="$MAX_IDLE_TEMP" -v pc="$IDLE_PCH" -v pt="$MAX_PCH_IDLE_TEMP" 'BEGIN{print ((p>=0 && p+0>=t+0) || (pc>=0 && pc+0>=pt+0)) ? 1 : 0}')"
  if [[ "$idle_too_hot" == "1" ]]; then
    LOAD_STATUS="refused_thermal_preflight"
    LOAD_SKIPPED=1
    LOAD_ABORT_REASON="Température pré-charge trop élevée (CPU ${IDLE_PKG} °C >= ${MAX_IDLE_TEMP} °C ou PCH ${IDLE_PCH} °C >= ${MAX_PCH_IDLE_TEMP} °C). Laisse refroidir / branche le secteur avant de mesurer."
  fi
fi

if [[ "$SKIP_LOAD" -eq 0 && "$LOAD_SKIPPED" -eq 0 ]]; then
  if command -v openssl >/dev/null 2>&1; then
    LOAD_BACKEND="openssl_sha256_16k"
  else
    LOAD_BACKEND="awk_spin_fallback"
  fi
  if [[ -n "$WORKERS_OPT" ]]; then
    WORKER_COUNT="$WORKERS_OPT"
  elif [[ -n "$PIN_CPUS" ]]; then
    WORKER_COUNT="$(awk -F',' '{print NF}' <<<"$PIN_CPUS")"
  elif command -v nproc >/dev/null 2>&1; then
    WORKER_COUNT="$(nproc)"
  else
    WORKER_COUNT=4
  fi

  LOAD_START_MS="$(now_ms)"
  IFS=',' read -r -a PIN_ARR <<<"$PIN_CPUS"
  for ((w=0; w<WORKER_COUNT; w++)); do
    TASKSET_CMD=()
    if [[ -n "$PIN_CPUS" ]] && command -v taskset >/dev/null 2>&1; then
      cpu_idx="${PIN_ARR[$((w % ${#PIN_ARR[@]}))]}"
      TASKSET_CMD=(taskset -c "$cpu_idx")
    fi
    if [[ "$LOAD_BACKEND" == "openssl_sha256_16k" ]]; then
      "${TASKSET_CMD[@]}" openssl speed -elapsed -seconds "$LOAD_SECS" -bytes 16384 sha256 > "$WORKDIR/worker_${w}.log" 2>&1 &
    else
      "${TASKSET_CMD[@]}" timeout "$LOAD_SECS" awk 'BEGIN{x=1; while(1){x=sqrt(x+1)}}' > "$WORKDIR/worker_${w}.log" 2>&1 &
    fi
    PIDS+=("$!")
  done

  # Échantillons à t=0, I, 2I... jusqu'à la fin, puis échantillon final à LOAD_SECS - 0.5 s (sous charge)
  TARGET_OFFSETS_MS="0"
  off=$(( INTERVAL_SECS * 1000 ))
  limit_ms=$(( LOAD_SECS * 1000 - 1000 ))
  while (( off <= limit_ms )); do
    TARGET_OFFSETS_MS="$TARGET_OFFSETS_MS $off"
    off=$(( off + INTERVAL_SECS * 1000 ))
  done
  FINAL_TARGET_MS=$(( LOAD_SECS * 1000 - 500 ))
  if (( FINAL_TARGET_MS > 500 )); then
    TARGET_OFFSETS_MS="$TARGET_OFFSETS_MS $FINAL_TARGET_MS"
  fi

  for target_off in $TARGET_OFFSETS_MS; do
    sleep_until_ms "$(( LOAD_START_MS + target_off ))"
    cur_off="$(( $(now_ms) - LOAD_START_MS ))"
    sample_row "load" "$cur_off"
    read -r cur_pkg cur_core cur_pch cur_fan < <(read_thermal)
    too_hot="$(awk -v p="$cur_pkg" -v t="$MAX_LOAD_TEMP" -v pc="$cur_pch" -v pt="$MAX_LOAD_PCH_TEMP" 'BEGIN{print ((p>=0 && p+0>=t+0) || (pc>=0 && pc+0>=pt+0)) ? 1 : 0}')"
    if [[ "$too_hot" == "1" ]]; then
      ABORTED=1
      LOAD_STATUS="aborted_thermal_inload"
      LOAD_ABORT_REASON="Surchauffe pendant la charge à t=${cur_off} ms : CPU ${cur_pkg} °C (seuil ${MAX_LOAD_TEMP} °C) / PCH ${cur_pch} °C (seuil ${MAX_LOAD_PCH_TEMP} °C). Charge coupée proprement."
      kill "${PIDS[@]}" 2>/dev/null || true
      for p in "${PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
      PIDS=()
      break
    fi
  done

  if [[ "$ABORTED" -eq 0 ]]; then
    for p in "${PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
    PIDS=()
  fi

  if [[ "$LOAD_BACKEND" == "openssl_sha256_16k" ]]; then
    SHA_KBS_TOTAL="0"
    for logf in "$WORKDIR"/worker_*.log; do
      [[ -r "$logf" ]] || continue
      v="$(awk '/^sha256[[:space:]]/{v=$NF; sub(/k$/,"",v); s+=v} END{printf "%.0f", s+0}' "$logf")"
      SHA_KBS_TOTAL="$(awk -v a="$SHA_KBS_TOTAL" -v b="$v" 'BEGIN{printf "%.0f", a+b}')"
    done
  fi
fi

# Agrégats sur la phase de charge (ou de repos si pas de charge)
read -r LOAD_PKG_MIN LOAD_PKG_AVG LOAD_PKG_MAX LOAD_CORE_AVG LOAD_PCH_AVG LOAD_FAN_AVG LOAD_RMIN LOAD_RAVG LOAD_RMAX LOAD_EMIN LOAD_EAVG LOAD_EMAX < <(
  awk -F',' '
    $1=="load" {
      p=$3+0; c=$4+0; pc=$5+0; fan=$6+0; rmin=$7+0; ravg=$8+0; rmax=$9+0; emin=$10+0; eavg=$11+0; emax=$12+0;
      if(n==0 || p<pmn) pmn=p; if(p>pmx) pmx=p;
      ps+=p; cs+=c; pcs+=pc; fs+=fan; rs+=ravg; es+=eavg;
      if(n==0 || emin<emn) emn=emin; if(emax>emx) emx=emax;
      if(n==0 || rmin<rmn) rmn=rmin; if(rmax>rmx) rmx=rmax;
      n++;
    }
    END{
      if(n==0){print "-1 -1 -1 -1 -1 -1 -1 -1 -1 -1 -1 -1"} else {
        printf "%.1f %.1f %.1f %.1f %.1f %.0f %.0f %.0f %.0f %.0f %.0f %.0f\n", pmn, ps/n, pmx, cs/n, pcs/n, fs/n, rmn, rs/n, rmx, emn, es/n, emx
      }
    }' "$CSV_FILE"
)

# Dernier point de charge connu (température en fin de charge)
read -r END_PKG END_CORE END_PCH END_FAN < <(tail -n1 "$CSV_FILE" | awk -F',' '{print $3, $4, $5, $6}')

LOAD_ROWS="$(awk -F',' '$1=="load"{n++} END{print n+0}' "$CSV_FILE")"
if [[ "$LOAD_ROWS" -eq 0 ]]; then
  LOAD_PKG_MIN="-1.0"; LOAD_PKG_AVG="-1.0"; LOAD_PKG_MAX="-1.0"; END_PKG="-1.0"
  LOAD_CORE_AVG="-1.0"; LOAD_PCH_AVG="-1.0"; LOAD_FAN_AVG="-1"
  LOAD_RMIN="-1"; LOAD_RAVG="-1"; LOAD_RMAX="-1"
  LOAD_EMIN="-1"; LOAD_EAVG="-1"; LOAD_EMAX="-1"
fi

EXIT_CODE=0
if [[ "$LOAD_STATUS" == "refused_thermal_preflight" ]]; then EXIT_CODE=3; fi
if [[ "$LOAD_STATUS" == "aborted_thermal_inload" ]]; then EXIT_CODE=4; fi

# ---------------------------------------------------------------------------
# 3. Écriture des rapports (.env, .json, .txt)
# ---------------------------------------------------------------------------
ENV_FILE="$BASE.env"
envval() { if [[ "$1" == "-1" || "$1" == "-1.0" || -z "$1" ]]; then printf 'unknown'; else printf '%s' "$1"; fi; }

cat > "$ENV_FILE" <<EOF
LABEL=$LABEL
TIMESTAMP=$(date -Iseconds)
PRODUCT_NAME=$PRODUCT_NAME
KERNEL=$KERNEL_VER
POWER_SOURCE=$POWER_SOURCE
GOVERNOR=$GOV_PERF
CPU_DRIVER=${DRIVER:-unknown}
CPU_LOGICAL_CPUS=$CPU_LOGICAL_CPUS
CPU_PHYSICAL_CORES=$CPU_PHYSICAL_CORES
LOAD_STATUS=$LOAD_STATUS
LOAD_SECONDS_TARGET=$LOAD_SECS
LOAD_WORKERS=$WORKER_COUNT
LOAD_BACKEND=$LOAD_BACKEND
SHA256_KBS_TOTAL=$SHA_KBS_TOTAL
IDLE_PKG_C=$(envval "$IDLE_PKG")
IDLE_PCH_C=$(envval "$IDLE_PCH")
IDLE_FAN_RPM=$(envval "$IDLE_FAN")
LOAD_PKG_MIN_C=$(envval "$LOAD_PKG_MIN")
LOAD_PKG_AVG_C=$(envval "$LOAD_PKG_AVG")
LOAD_PKG_MAX_C=$(envval "$LOAD_PKG_MAX")
LOAD_PKG_END_C=$(envval "$END_PKG")
LOAD_CORE_MAX_AVG_C=$(envval "$LOAD_CORE_AVG")
LOAD_PCH_AVG_C=$(envval "$LOAD_PCH_AVG")
LOAD_FAN_AVG_RPM=$(envval "$LOAD_FAN_AVG")
LOAD_CPU_REQ_MIN_MHZ=$(envval "$LOAD_RMIN")
LOAD_CPU_REQ_AVG_MHZ=$(envval "$LOAD_RAVG")
LOAD_CPU_EFF_MIN_MHZ=$(envval "$LOAD_EMIN")
LOAD_CPU_EFF_AVG_MHZ=$(envval "$LOAD_EAVG")
LOAD_CPU_EFF_MAX_MHZ=$(envval "$LOAD_EMAX")
RAM_TOTAL_MIB=$MEM_TOTAL_MIB
RAM_AVAILABLE_MIB=$MEM_AVAIL_MIB
RAM_USED_MIB=$MEM_USED_MIB
SWAP_TOTAL_MIB=$SWAP_TOTAL_MIB
ZRAM_ORIG_MIB=$ZRAM_ORIG_MIB
ZRAM_COMP_MIB=$ZRAM_COMP_MIB
BATTERY_PCT=${BAT_CAP:-unknown}
BATTERY_HEALTH_PCT=${BAT_HEALTH_PCT:-unknown}
BATTERY_CYCLES=${BAT_CYCLES:-unknown}
BOOT_FIRMWARE_S=${BOOT_FW:-unknown}
BOOT_LOADER_S=${BOOT_LOADER:-unknown}
BOOT_KERNEL_S=${BOOT_KERNEL:-unknown}
BOOT_USERSPACE_S=${BOOT_USER:-unknown}
BOOT_TOTAL_S=${BOOT_TOTAL:-unknown}
EOF

json_str() {
  local s="$1"
  s="${s//\\/\\\\}"; s="${s//\"/\\\"}"; s="${s//$'\n'/\\n}"
  printf '"%s"' "$s"
}
jnum() { if [[ "$1" == "-1" || "$1" == "-1.0" || -z "$1" || "$1" == "unknown" ]]; then printf 'null'; else printf '%s' "$1"; fi; }

{
  printf '{\n'
  printf '  "label": %s,\n' "$(json_str "$LABEL")"
  printf '  "product_name": %s,\n' "$(json_str "$PRODUCT_NAME")"
  printf '  "kernel": %s,\n' "$(json_str "$KERNEL_VER")"
  printf '  "cpu_model": %s,\n' "$(json_str "$CPU_MODEL")"
  printf '  "cpu_topology": { "physical_cores": %s, "logical_cpus": %s },\n' "${CPU_PHYSICAL_CORES:-0}" "${CPU_LOGICAL_CPUS:-0}"
  printf '  "power_source": %s,\n' "$(json_str "$POWER_SOURCE")"
  printf '  "governor": %s,\n' "$(json_str "$GOV_PERF")"
  printf '  "load": {\n'
  printf '    "status": %s,\n' "$(json_str "$LOAD_STATUS")"
  printf '    "abort_reason": %s,\n' "$(json_str "$LOAD_ABORT_REASON")"
  printf '    "seconds_target": %s,\n' "$LOAD_SECS"
  printf '    "workers": %s,\n' "$WORKER_COUNT"
  printf '    "backend": %s,\n' "$(json_str "$LOAD_BACKEND")"
  printf '    "sha256_kbs_total": %s,\n' "$(jnum "$SHA_KBS_TOTAL")"
  printf '    "package_min_c": %s, "package_avg_c": %s, "package_max_c": %s, "package_end_c": %s,\n' "$(jnum "$LOAD_PKG_MIN")" "$(jnum "$LOAD_PKG_AVG")" "$(jnum "$LOAD_PKG_MAX")" "$(jnum "$END_PKG")"
  printf '    "core_avg_c": %s, "pch_avg_c": %s, "fan_avg_rpm": %s,\n' "$(jnum "$LOAD_CORE_AVG")" "$(jnum "$LOAD_PCH_AVG")" "$(jnum "$LOAD_FAN_AVG")"
  printf '    "cpu_req_min_mhz": %s, "cpu_req_avg_mhz": %s, "cpu_req_max_mhz": %s,\n' "$(jnum "$LOAD_RMIN")" "$(jnum "$LOAD_RAVG")" "$(jnum "$LOAD_RMAX")"
  printf '    "cpu_eff_min_mhz": %s, "cpu_eff_avg_mhz": %s, "cpu_eff_max_mhz": %s\n' "$(jnum "$LOAD_EMIN")" "$(jnum "$LOAD_EAVG")" "$(jnum "$LOAD_EMAX")"
  printf '  },\n'
  printf '  "idle": {\n'
  printf '    "package_c": %s, "pch_c": %s, "fan_rpm": %s,\n' "$(jnum "$IDLE_PKG")" "$(jnum "$IDLE_PCH")" "$(jnum "$IDLE_FAN")"
  printf '    "ram_total_mib": %s, "ram_available_mib": %s, "ram_used_mib": %s,\n' "$MEM_TOTAL_MIB" "$MEM_AVAIL_MIB" "$MEM_USED_MIB"
  printf '    "swap_total_mib": %s, "swap_free_mib": %s, "zram_orig_mib": %s, "zram_comp_mib": %s,\n' "$SWAP_TOTAL_MIB" "$SWAP_FREE_MIB" "$ZRAM_ORIG_MIB" "$ZRAM_COMP_MIB"
  printf '    "memory_psi_some_avg10": %s\n' "$(jnum "${PSI_MEM_SOME:-}")"
  printf '  },\n'
  printf '  "battery": { "capacity_percent": %s, "health_percent": %s, "cycles": %s },\n' "$(jnum "$BAT_CAP")" "$(jnum "$BAT_HEALTH_PCT")" "$(jnum "$BAT_CYCLES")"
  printf '  "boot": { "firmware_s": %s, "loader_s": %s, "kernel_s": %s, "userspace_s": %s, "total_s": %s }\n' \
    "$(jnum "$BOOT_FW")" "$(jnum "$BOOT_LOADER")" "$(jnum "$BOOT_KERNEL")" "$(jnum "$BOOT_USER")" "$(jnum "$BOOT_TOTAL")"
  printf '}\n'
} > "$BASE.json"

{
  printf '=== symetric — Référence performance / thermique ===\n'
  printf 'Label              : %s\n' "$LABEL"
  printf 'Machine            : %s (kernel %s)\n' "$PRODUCT_NAME" "$KERNEL_VER"
  printf 'CPU                : %s (%s cœurs physiques / %s threads)\n' "$CPU_MODEL" "$CPU_PHYSICAL_CORES" "$CPU_LOGICAL_CPUS"
  printf 'Alimentation       : %s | gouverneur: %s (driver %s)\n' "$POWER_SOURCE" "$GOV_PERF" "${DRIVER:-unknown}"
  printf 'no_turbo / max_perf: %s / %s\n\n' "${NO_TURBO:-n/a}" "${MAX_PERF_PCT:-n/a}"

  printf '%s\n' '--- RAM au repos (avant charge) ---'
  printf 'RAM utilisée       : %s MiB / %s MiB (dispo: %s MiB, cache: %s MiB)\n' "$MEM_USED_MIB" "$MEM_TOTAL_MIB" "$MEM_AVAIL_MIB" "$MEM_CACHED_MIB"
  printf 'Swap / zram        : swap %s MiB total | zram orig %s MiB / compressé %s MiB\n' "$SWAP_TOTAL_MIB" "$ZRAM_ORIG_MIB" "$ZRAM_COMP_MIB"
  printf 'Pression mémoire   : PSI some avg10 = %s\n' "${PSI_MEM_SOME:-n/a}"
  printf 'Top 8 RSS :\n%s\n\n' "$TOP_PROCS"

  printf '%s\n' '--- Temps de boot ---'
  if [[ -n "$BOOT_TOTAL" ]]; then
    printf 'firmware %s s + loader %s s + kernel %s s + userspace %s s = total %s s\n\n' "$BOOT_FW" "$BOOT_LOADER" "$BOOT_KERNEL" "$BOOT_USER" "$BOOT_TOTAL"
  else
    printf 'Non mesuré (systemd-analyze indisponible ou racine de test)\n\n'
  fi

  printf '%s\n' '--- Batterie ---'
  printf 'Charge %s%% (%s), santé %s%%, cycles %s\n\n' "${BAT_CAP:-?}" "${BAT_STATUS:-?}" "${BAT_HEALTH_PCT:-?}" "${BAT_CYCLES:-?}"

  printf '%s\n' '--- Thermique & fréquence ---'
  printf 'Pré-charge (repos) : package %s °C, PCH %s °C, ventilateur %s tr/min\n' "$IDLE_PKG" "$IDLE_PCH" "$IDLE_FAN"
  printf 'Statut charge      : %s (cible %s s, %s workers, backend %s)\n' "$LOAD_STATUS" "$LOAD_SECS" "$WORKER_COUNT" "$LOAD_BACKEND"
  if [[ -n "$LOAD_ABORT_REASON" ]]; then
    printf 'Raison arrêt/refus : %s\n' "$LOAD_ABORT_REASON"
  fi
  if [[ "$LOAD_STATUS" == "completed" || "$ABORTED" -eq 1 ]]; then
    printf 'Pendant la charge  : package min/moy/max/fin = %s / %s / %s / %s °C\n' "$LOAD_PKG_MIN" "$LOAD_PKG_AVG" "$LOAD_PKG_MAX" "$END_PKG"
    printf 'Fréq. demandée MHz : min %s, moy %s, max %s (scaling_cur_freq)\n' "$LOAD_RMIN" "$LOAD_RAVG" "$LOAD_RMAX"
    printf 'Fréq. EFFECTIVE MHz: min %s, moy %s, max %s (cpuinfo_avg_freq APERF/MPERF)\n' "$LOAD_EMIN" "$LOAD_EAVG" "$LOAD_EMAX"
    printf 'PCH moy / ventil   : PCH %s °C, ventilateur moyen %s tr/min\n' "$LOAD_PCH_AVG" "$LOAD_FAN_AVG"
    printf 'Débit SHA-256      : %s kB/s total (tous workers) — métrique de travail réel\n' "$SHA_KBS_TOTAL"
  fi
  printf '\nCSV échantillons : %s\n' "$CSV_FILE"
} > "$BASE.txt"

for ext in txt json csv env; do
  ln -sfn "$(basename "$BASE").$ext" "$OUT_DIR/${LABEL}-latest.$ext"
done

cat "$BASE.txt"
echo
echo "Fichiers écrits : $BASE.{txt,json,csv,env}"
exit "$EXIT_CODE"
