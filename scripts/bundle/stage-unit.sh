#!/bin/sh
# Stage verified templates only. No /etc writes, reload, start or enable.
set -eu
LC_ALL=C; export LC_ALL
test "$#" -eq 1 || { echo 'Usage: sh systemd/stage-unit.sh /absolute/new/output' >&2; exit 2; }
out=$1
case "$out" in /*) ;; *) echo 'Absolute output required' >&2; exit 2;; esac
case "$out" in /etc|/etc/*|*[!A-Za-z0-9_./-]*|*/../*|*/./*|*//*|*/|*/..|*/.) echo 'Refusing unsafe/system output path' >&2; exit 2;; esac
test ! -e "$out" && test ! -L "$out" || { echo 'Output exists; refusing overwrite' >&2; exit 1; }
parent=$(dirname -- "$out")
test -d "$parent" || { echo 'Missing parent directory' >&2; exit 1; }
test "$parent" = "$(CDPATH= cd -- "$parent" && pwd -P)" || { echo 'Symlink parent refused' >&2; exit 1; }
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
root=$(dirname -- "$here")
case "$parent/" in "$root/"*) echo 'Stage outside verified bundle' >&2; exit 2;; esac
sh "$root/verify.sh"
version=$(systemctl show --property=Version) || { echo 'Running manager unavailable' >&2; exit 1; }
major=$(printf '%s\n' "$version" | awk 'NR==1 && /^Version=[0-9]+([.~+ -].*)?$/ {x=$0;sub(/^Version=/,"",x);sub(/[^0-9].*$/,"",x);print x;ok=1} END {if(NR!=1 || !ok)exit 1}') || { echo 'Invalid/ambiguous manager Version' >&2; exit 1; }
case "$major" in ''|0*|*[!0-9]*) echo 'Invalid manager major' >&2; exit 1;; esac
test "${#major}" -le 6 || { echo 'Manager major out of bounds' >&2; exit 1; }
umask 022
stage=$(mktemp -d "$parent/.file-mover-unit.XXXXXX")
trap 'if test -n "$stage"; then rm -rf -- "$stage"; fi' EXIT
trap 'exit 1' HUP INT TERM
cp "$here/file-mover.service.in" "$stage/file-mover.service.in"
printf 'manager_%s\nmajor=%s\n' "$version" "$major" >"$stage/selection.txt"
if test "$major" -ge 246; then
    mkdir "$stage/file-mover.service.d"
    cp "$here/file-mover.service.d/99-file-mover-stop-timeout.conf" "$stage/file-mover.service.d/"
fi
(cd "$stage"; find . -type f ! -name SHA256SUMS -print | LC_ALL=C sort | xargs sha256sum >SHA256SUMS)
mv -T --no-clobber -- "$stage" "$out"
test ! -d "$stage" || { echo 'Destination appeared; no overwrite' >&2; exit 1; }
stage=
printf 'Staged: %s\n' "$out"
echo 'No host unit provisioned. Render/provision separately; verify effective policy before activation.'
