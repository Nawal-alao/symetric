#!/bin/sh
# symd-fan-watchdog.sh — filet de sécurité externe (lancé par symd-fan-watchdog.timer).
#
# Principe :
# - symd en mode --apply écrit une notification systemd `WATCHDOG=1` et met à jour
#   `/run/symd/heartbeat` à chaque cycle.
# - Si symd a planté, été tué (SIGKILL), s'est figé ou a dépassé le délai maximal sans
#   battement de cœur, ce script force `pwm1_enable=2` (auto SMC) sur tous les applesmc.
# - Si aucune instance symd n'est active mais qu'un pwm1_enable est resté à 1 (manuel),
#   on le ramène également à 2.
#
# Usage : symd-fan-watchdog.sh [SYS_ROOT] [HEARTBEAT_FILE] [MAX_AGE_SEC]

set -u

SYS_ROOT="${1:-/sys}"
HEARTBEAT="${2:-/run/symd/heartbeat}"
MAX_AGE_SEC="${3:-15}"

need_restore=0

# Le service tourne-t-il actuellement ? Si on est hors systemd (appel manuel), on vérifie juste
# l'âge du heartbeat s'il existe.
service_active=0
if command -v systemctl >/dev/null 2>&1 && [ -S /run/dbus/system_bus_socket ]; then
    if systemctl is-active --quiet symd.service 2>/dev/null; then
        service_active=1
    fi
fi

if [ "${service_active}" -eq 0 ]; then
    # Service arrêté : tout mode manuel résiduel doit être annulé.
    for name_file in "${SYS_ROOT}"/class/hwmon/hwmon*/name; do
        [ -f "${name_file}" ] || continue
        [ "$(cat "${name_file}" 2>/dev/null || true)" = "applesmc" ] || continue
        pwm="$(dirname "${name_file}")/pwm1_enable"
        if [ -f "${pwm}" ] && [ "$(cat "${pwm}" 2>/dev/null || true)" != "2" ]; then
            need_restore=1
        fi
    done
else
    # Service actif : vérifier la fraîcheur du heartbeat.
    if [ ! -f "${HEARTBEAT}" ]; then
        need_restore=1
    else
        now="$(date +%s)"
        mtime="$(stat -c %Y "${HEARTBEAT}" 2>/dev/null || echo 0)"
        age=$((now - mtime))
        if [ "${age}" -gt "${MAX_AGE_SEC}" ] || [ "${age}" -lt 0 ]; then
            echo "symd-fan-watchdog: heartbeat vieux de ${age}s (> ${MAX_AGE_SEC}s) -> retour auto SMC" >&2
            need_restore=1
        fi
    fi
fi

if [ "${need_restore}" -eq 1 ]; then
    for name_file in "${SYS_ROOT}"/class/hwmon/hwmon*/name; do
        [ -f "${name_file}" ] || continue
        [ "$(cat "${name_file}" 2>/dev/null || true)" = "applesmc" ] || continue
        pwm="$(dirname "${name_file}")/pwm1_enable"
        if [ -f "${pwm}" ]; then
            printf '2\n' > "${pwm}" 2>/dev/null || true
        fi
    done
    echo "symd-fan-watchdog: pwm1_enable=2 (auto SMC) forcé"
fi

exit 0
