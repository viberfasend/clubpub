# Installing ClubPub on a fresh server (AC-10, spec §5.7.4, §5.7.5)

Target: under 15 minutes on a fresh Debian 12+ or Ubuntu 22.04+ server with a
public host name. You need: a DNS A/AAAA record pointing at the server, ports
22/80/443 open in the firewall, and root access.

## 1. DNS, firewall, time sync (2 min)

```sh
# DNS: A/AAAA record for your domain, e.g. vereine.example → this server.
# Firewall:
sudo ufw allow 22/tcp && sudo ufw allow 80/tcp && sudo ufw allow 443/tcp && sudo ufw enable
# Time sync is required – HTTP signatures are checked against a ±1 h window
# (the server logs a warning at startup when NTP is off, §5.12):
sudo timedatectl set-ntp true
```

## 2. Docker (3 min)

```sh
curl -fsSL https://get.docker.com | sudo sh
sudo usermod -aG docker "$USER"   # then log out and back in
```

## 3. Deploy files (4 min)

```sh
sudo mkdir -p /opt/clubpub && sudo chown "$USER" /opt/clubpub
cd /opt/clubpub
git clone https://github.com/viberfasend/clubpub.git .
cd deploy
cp .env.example .env
# set CLUBPUB_DOMAIN=vereine.example in .env, and pin the release image:
# CLUBPUB_VERSION=0.1.0 (ghcr.io/viberfasend/clubpub, built by CI – nothing
# is compiled on the server)
cp config.example.toml config.toml
# edit config.toml: domain, admin_email, data_dir = "/data" (already), and the
# [legal] operator data; copy the terms template into the data volume:
cp ../docs/terms.example.md terms.md   # review/adapt it (legal review, Q-06)
```

## 4. Web UI (1 min)

The backend serves no HTML (ADR 0009). The reference UI
([`viberfasend/clubpub-web`](https://github.com/viberfasend/clubpub-web)) is
a Node server, not a folder of files (spec Q-05); it does not ship a
container image yet, so this Compose stack does not start it. For a quick
start you can leave `deploy/web/` empty – the API and feeds still work.
Caddy serves any static UI you put into `deploy/web/`.

To run the reference UI next to the stack, start it as described in its
README with `PUBLIC_ORIGIN=https://$CLUBPUB_DOMAIN` (equal to `[web]
base_url`) and `BACKEND_URL` pointing at the backend, and replace the last
`handle` block of `deploy/Caddyfile` with `handle { reverse_proxy <ui-host>:4321 }`
(spec §5.7.4).

`[limits] trusted_proxies` takes exact IP addresses, no CIDR ranges, and must
list both Caddy and the UI server; otherwise all visitors share one rate-limit
bucket or `X-Forwarded-For` is ignored (§5.12). Container IPs are assigned
dynamically, so pin them: give Caddy and the UI a fixed `ipv4_address` on a
network you define in `compose.yml`, or run both with `network_mode: host`
and keep the defaults `127.0.0.1` and `::1`.

## 5. Start (2 min)

```sh
cd /opt/clubpub/deploy
docker compose up -d
curl https://"$CLUBPUB_DOMAIN"/healthz    # → ok
```

Caddy gets the TLS certificate automatically on the first request.

## 6. First admin and club (2 min)

```sh
cd /opt/clubpub/deploy
docker compose exec backend /clubpub admin create admin@vereine.example
# prompts for a password (no echo)
docker compose exec backend /clubpub club create tv-musterdorf \
    --name "TV Musterdorf 1890 e.V." --email vorstand@musterdorf.example \
    --category sports --legal-form registered
# prompts for the club account password; the club is active immediately
```

## 6a. Email setup (optional, recommended for production)

Without `[smtp]` in `config.toml`, mails (password reset, email
verification, moderation notices) are stored in the database as
`pending_mail` and shown to the admin via `GET /api/v1/admin/mail` – users
cannot recover their accounts self-service. To send real mails, add an
`[smtp]` section to `config.toml` and test it:

```sh
# edit config.toml: add [smtp] host/port/security/username/password/from
docker compose up -d   # restart with the new config
docker compose exec backend /clubpub mail test you@example.org
```

See **[docs/email.md](email.md)** for the full guide: configuration fields,
TLS modes (`starttls`/`tls`/`none`), provider examples (Gmail, Mailgun,
SendGrid, SES, local Postfix relay), DNS records (SPF, DKIM, DMARC) and
troubleshooting.

## 7. Backups

`clubpub backup` writes a consistent snapshot (`VACUUM INTO`, mode 0600 in
`data/backups/`, pruned by `[backup] keep_daily`/`keep_weekly`). Schedule it
daily and copy the backups off-site, encrypted (they contain the private
keys, §5.7.5):

```sh
sudo cp deploy/clubpub-backup.{service,timer} /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now clubpub-backup.timer
# Optional off-site copy (restic, encrypted): set RESTIC_REPOSITORY and
# RESTIC_PASSWORD in /opt/clubpub/deploy/.env and see deploy/backup.sh.
```

**Restore** (§5.7.5): stop the service, move `clubpub.sqlite`, `-wal`, `-shm`
aside, copy the backup to `clubpub.sqlite`, start with the same or a newer
binary. Deliveries and inbox items after the backup are lost; remote servers
re-send failed ones.

## 8. Upgrades

Migrations are forward-only. Pull the new image and restart – if migrations
are pending, the backend first writes `backups/pre-migrate-{last}-{timestamp}.sqlite`
(§5.7.5):

```sh
cd /opt/clubpub && git pull && cd deploy
# set CLUBPUB_VERSION in .env to the new release (see its release notes)
docker compose pull && docker compose up -d
```

Downgrades are not supported; rolling back means restoring the pre-migration
backup with the old binary.

## Alternative: without Docker

Download the static musl binary from the GitHub release (x86_64/aarch64) and
the SHA-256 checksums, verify with `sha256sum -c`, install to `/opt/clubpub/clubpub`,
create a `clubpub` user with `/var/lib/clubpub` as home, copy
`deploy/config.example.toml` to `/etc/clubpub/config.toml` (set `data_dir =
"/var/lib/clubpub"`) and `docs/terms.example.md` to `/var/lib/clubpub/terms.md`.

systemd unit (`/etc/systemd/system/clubpub.service`, §5.7.4):

```ini
[Unit]
Description=ClubPub
After=network.target

[Service]
User=clubpub
ExecStart=/opt/clubpub/clubpub serve /etc/clubpub/config.toml
Restart=on-failure
TimeoutStopSec=30
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
ReadWritePaths=/var/lib/clubpub

[Install]
WantedBy=multi-user.target
```

Reference UI: install Node 22+, build `viberfasend/clubpub-web` (`npm ci &&
npm run build`) and run `node dist/server/entry.mjs` as its own systemd
service on `127.0.0.1:4321` with `PUBLIC_ORIGIN=https://DOMAIN`,
`BACKEND_URL=http://127.0.0.1:8080` (the backend's `listen`) and `SOURCE_URL` (the AGPL source link);
details in its README.

Then `systemctl enable --now clubpub caddy` with the `Caddyfile` from §5.7.4
(the last `handle` proxies to the UI server) and `curl https://DOMAIN/healthz`.
