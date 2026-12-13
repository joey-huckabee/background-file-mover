#!/bin/sh
# Read-only post-provision check. Caller must roll back its own new file on error.
set -eu
LC_ALL=C; export LC_ALL
test "$#" -eq 1 || { echo 'Usage: sh systemd/verify-unit.sh unit.service' >&2; exit 2; }
case "$1" in ''|-*|*[!A-Za-z0-9_.@-]*|*/*) echo 'Invalid unit name' >&2; exit 2;; esac
version=$(systemctl show --property=Version) || { echo 'Refused: running manager unavailable' >&2; exit 1; }
major=$(printf '%s\n' "$version" | awk 'NR==1 && /^Version=[0-9]+([.~+ -].*)?$/ {x=$0;sub(/^Version=/,"",x);sub(/[^0-9].*$/,"",x);print x;ok=1} END {if(NR!=1 || !ok)exit 1}') || { echo 'Refused: invalid/ambiguous manager Version' >&2; exit 1; }
case "$major" in ''|0*|*[!0-9]*) echo 'Refused: invalid manager major' >&2; exit 1;; esac
test "${#major}" -le 6 || { echo 'Refused: manager major out of bounds' >&2; exit 1; }
loaded=$(systemctl show "$1" --property=LoadState) || { echo 'Refused: unit LoadState unavailable' >&2; exit 1; }
test "$loaded" = LoadState=loaded || { echo 'Refused: unit must have LoadState=loaded' >&2; exit 1; }
reload=$(systemctl show "$1" --property=NeedDaemonReload) || { echo 'Refused: unit NeedDaemonReload unavailable' >&2; exit 1; }
test "$reload" = NeedDaemonReload=no || { echo 'Refused: unit needs daemon-reload or reload state is unknown; reload and verify again before activation' >&2; exit 1; }
definition=$(systemctl cat "$1") || { echo 'Refused: unit definition unavailable' >&2; exit 1; }
if test "$major" -ge 246; then
    effective=$(systemctl show "$1" --property=TimeoutStopFailureMode) || { echo 'Refused: effective stop policy unavailable' >&2; exit 1; }
    test "$effective" = TimeoutStopFailureMode=terminate || { echo 'Refused: effective stop policy is not terminate; remove your new drop-in and inspect conflicting assignments before activation' >&2; exit 1; }
else
    if printf '%s\n' "$definition" | grep -Eq '^[[:space:]]*TimeoutStopFailureMode='; then
        echo 'Refused: unsupported stop-timeout directive on old manager' >&2; exit 1
    fi
fi
echo 'Effective stop-timeout policy verified; no unit was started/enabled.'
