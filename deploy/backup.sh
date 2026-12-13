#!/bin/sh
# Daily backup of ClubPub (spec §5.7.3, §5.7.5): VACUUM INTO via the backend
# binary (works while the server runs, WAL), pruned by [backup]
# keep_daily/keep_weekly. Backups contain the private keys – store them
# encrypted and off-site.
#
# Optional: restic to an off-site target (set RESTIC_REPOSITORY etc.).
set -eu

cd "$(dirname "$0")"

docker compose exec -T backend /clubpub backup /config.toml

if [ -n "${RESTIC_REPOSITORY:-}" ]; then
    # restic backup of the data volume's backups/ directory (encrypted at the
    # restic target). Requires: restic installed, RESTIC_REPOSITORY,
    # RESTIC_PASSWORD_FILE (or RESTIC_PASSWORD), and a docker volume plugin
    # or a bind mount readable by restic – here we snapshot via a helper
    # container that shares the data volume.
    docker compose run --rm --no-deps -v data:/data:ro backup-restic \
        sh -c 'restic -r "$RESTIC_REPOSITORY" backup /data/backups'
fi
