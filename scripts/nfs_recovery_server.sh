#!/bin/sh
# Owned container fixture; preserved volume, no host or NAS configuration.
set -eu
# Supplied only from the inspected owned internal lab network. No wildcard default.
: "${FILE_MOVER_LAB_EXPORT_CLIENT:?owned lab export subnet required}"
case "$FILE_MOVER_LAB_EXPORT_CLIENT" in *[!0-9./]*|'') exit 1 ;; esac
case "${FILE_MOVER_LAB_EXPORT_CLIENT##*/}" in
    16|17|18|19|20|21|22|23|24|25|26|27|28|29|30) ;;
    *) exit 1 ;;
esac
mkdir -p /exports/profile-source /exports/profile-destination /proc/fs/nfsd /run/rpcbind
chmod 1777 /exports /exports/profile-source /exports/profile-destination
mount -t nfsd nfsd /proc/fs/nfsd
printf '/exports %s(rw,sync,no_subtree_check,root_squash,fsid=0)\n/exports/profile-source %s(rw,sync,no_subtree_check,root_squash,fsid=68)\n/exports/profile-destination %s(rw,sync,no_subtree_check,root_squash,fsid=69)\n' "$FILE_MOVER_LAB_EXPORT_CLIENT" "$FILE_MOVER_LAB_EXPORT_CLIENT" "$FILE_MOVER_LAB_EXPORT_CLIENT" >/etc/exports
rpcbind
exportfs -rav
rpc.mountd
rpc.idmapd -S
rpc.nfsd -G 10 -L 10 -V 4 -p 2049 2
sleep 11
printf 'NFS_RECOVERY_READY\n'
exec sleep infinity
