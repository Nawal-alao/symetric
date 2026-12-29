#!/bin/sh
# restore-fan-auto.sh — remet tous les ventilateurs applesmc en contrôle automatique SMC.
#
# Usage : restore-fan-auto.sh [SYS_ROOT]   (SYS_ROOT=/sys par défaut ; paramétrable pour tests)
#
# Ne présume jamais le numéro de hwmon : identifie chaque puce par son fichier `name` == "applesmc".
# Retourne 0 même si aucun applesmc n'est présent (ou si aucun pwm1_enable n'est accessible) :
# utilisé en ExecStopPost systemd, il ne doit pas masquer le code retour du service.

set -u

SYS_ROOT="${1:-/sys}"
restored=0

for name_file in "${SYS_ROOT}"/class/hwmon/hwmon*/name; do
    [ -f "${name_file}" ] || continue
    chip_name="$(cat "${name_file}" 2>/dev/null || true)"
    [ "${chip_name}" = "applesmc" ] || continue
    dir="$(dirname "${name_file}")"
    pwm="${dir}/pwm1_enable"
    if [ -f "${pwm}" ]; then
        if printf '2\n' > "${pwm}" 2>/dev/null; then
            restored=$((restored + 1))
        else
            echo "restore-fan-auto: échec écriture ${pwm}" >&2
        fi
    fi
done

echo "restore-fan-auto: ${restored} interface(s) applesmc remise(s) en pwm1_enable=2 (auto SMC)"
exit 0
