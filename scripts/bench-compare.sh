#!/usr/bin/env bash
# symetric — Compare deux fichiers de référence .env produits par bench-reference.sh
# Usage: bench-compare.sh avant.env après.env

set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "Usage: $0 <avant.env> <après.env>" >&2
  exit 2
fi
[[ -r "$1" ]] || { echo "Fichier illisible: $1" >&2; exit 2; }
[[ -r "$2" ]] || { echo "Fichier illisible: $2" >&2; exit 2; }

awk '
  function load_file(file, arr,   line, key, val, n, i) {
    n = 0
    while ((getline line < file) > 0) {
      if (line ~ /^[A-Z0-9_]+=/) {
        i = index(line, "=")
        key = substr(line, 1, i-1)
        val = substr(line, i+1)
        arr[key] = val
      }
    }
    close(file)
  }
  BEGIN {
    load_file(ARGV[1], a)
    load_file(ARGV[2], b)
    printf "%-24s %14s %14s %12s\n", "METRIQUE", "AVANT", "APRES", "DELTA"
    printf "%-24s %14s %14s %12s\n", "--------", "-----", "-----", "-----"
    keys = "POWER_SOURCE GOVERNOR LOAD_STATUS SHA256_KBS_TOTAL IDLE_PKG_C IDLE_PCH_C IDLE_FAN_RPM LOAD_PKG_AVG_C LOAD_PKG_MAX_C LOAD_PKG_END_C LOAD_PCH_AVG_C LOAD_FAN_AVG_RPM LOAD_CPU_EFF_AVG_MHZ LOAD_CPU_EFF_MIN_MHZ LOAD_CPU_REQ_AVG_MHZ RAM_USED_MIB BOOT_TOTAL_S BOOT_KERNEL_S BATTERY_HEALTH_PCT"
    nk = split(keys, k, " ")
    for (j=1; j<=nk; j++) {
      key = k[j]
      va = (key in a) ? a[key] : "n/a"
      vb = (key in b) ? b[key] : "n/a"
      delta = "-"
      if (va ~ /^-?[0-9]+(\.[0-9]+)?$/ && vb ~ /^-?[0-9]+(\.[0-9]+)?$/ && (va+0) != 0) {
        pct = ((vb - va) / va) * 100
        delta = sprintf("%+.1f%%", pct)
      } else if (va != "n/a" && vb != "n/a" && va != vb) {
        delta = "changé"
      }
      printf "%-24s %14s %14s %12s\n", key, va, vb, delta
    }
    print ""
    print "Rappel : sur température (°C) et RAM, une variation négative est une amélioration ;"
    print "sur SHA256_KBS_TOTAL et LOAD_CPU_EFF_AVG_MHZ (fréquence effective), une hausse est une amélioration."
  }' "$1" "$2"
