#!/usr/bin/env bash
# ci-target-cpu.sh — Détermine les flags RUSTFLAGS de compilation release.
#
# Principes :
# - JAMAIS de `target-cpu=native` : les binaires sont compilés pour l'architecture
#   réelle de la machine cible (MacBookPro12,1 -> CPU Intel Broadwell i5-5257U),
#   même quand la compilation tourne sur un runner GitHub x86_64 quelconque.
# - Toute cible contenant "native" est refusée explicitement (code retour 2).
# - Un modèle inconnu est refusé (code retour 2) plutôt que deviné.
#
# Usage :
#   scripts/ci-target-cpu.sh MacBookPro12,1   -> affiche "-C target-cpu=broadwell"
#   scripts/ci-target-cpu.sh generic          -> affiche "-C target-cpu=x86-64"
#   scripts/ci-target-cpu.sh --self-test      -> exécute les tests unitaires bash du script

set -euo pipefail

resolve_target_cpu() {
    local model="${1:-}"
    case "$model" in
        "" )
            echo "ci-target-cpu : modèle cible manquant (ex. MacBookPro12,1)" >&2
            return 2
            ;;
        *native* | *NATIVE* | *Native* )
            echo "ci-target-cpu : refus de '$model' (target-cpu=native interdit)" >&2
            return 2
            ;;
        MacBookPro12,1 )
            printf '%s\n' '-C target-cpu=broadwell'
            ;;
        generic )
            printf '%s\n' '-C target-cpu=x86-64'
            ;;
        * )
            echo "ci-target-cpu : modèle inconnu '$model' (supportés : MacBookPro12,1, generic)" >&2
            return 2
            ;;
    esac
}

self_test() {
    local out rc

    out="$(resolve_target_cpu MacBookPro12,1)"
    [[ "$out" == "-C target-cpu=broadwell" ]] || {
        echo "échec self-test : MacBookPro12,1 -> '$out'" >&2
        return 1
    }

    out="$(resolve_target_cpu generic)"
    [[ "$out" == "-C target-cpu=x86-64" ]] || {
        echo "échec self-test : generic -> '$out'" >&2
        return 1
    }

    for bad in native NATIVE x86-64-native AppleM1 UnknownModel "" "MacBookPro12,1 -C target-cpu=native"; do
        rc=0
        out="$(resolve_target_cpu "$bad" 2>/dev/null)" || rc=$?
        if [[ "$rc" -ne 2 ]]; then
            echo "échec self-test : '$bad' aurait dû retourner 2 (rc=$rc, out=$out)" >&2
            return 1
        fi
    done

    echo "ci-target-cpu self-test : OK (cible broadwell correcte, 'native' et inconnus refusés)"
}

main() {
    if [[ "${1:-}" == "--self-test" ]]; then
        self_test
        return $?
    fi
    if [[ $# -ne 1 ]]; then
        echo "Usage : $0 <MacBookPro12,1|generic> | --self-test" >&2
        return 2
    fi
    resolve_target_cpu "$1"
}

main "$@"
