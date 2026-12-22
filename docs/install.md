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
# in .env: set CLUBPUB_DOMAIN to your domain and CLUBPUB_VERSION to the newest
# release (https://github.com/viberfasend/clubpub/releases, without the "v").
# The image ghcr.io/viberfasend/clubpub is built by CI – nothing is compiled
# on the server.
cp config.example.toml config.toml
# edit config.toml: domain (permanent – it cannot be changed later),
# admin_email and the [legal] operator data; data_dir = "/data" stays.
# Terms of use, mounted into the container as /data/terms.md:
cp ../docs/terms.example.md terms.md   # review/adapt it (legal review, Q-06)
```

## 4. Web UI (3 min, optional)

The backend serves no HTML (ADR 0009). You can leave `deploy/web/` empty – the
API, the feeds and federation still work – or put any static UI there, which
Caddy serves.

The reference UI ([`viberfasend/clubpub-web`](https://github.com/viberfasend/clubpub-web),
German) is a Node server with its own container image
`ghcr.io/viberfasend/clubpub-web:<full commit sha>` (`linux/amd64` only). Pin
the commit, not `:main`. To run it in this Compose stack:

1. Create `deploy/compose.override.yml` (Compose reads it automatically):

   ```yaml
   services:
     caddy:
       networks:
         default:
           ipv4_address: 172.30.0.250
     web:
       image: ghcr.io/viberfasend/clubpub-web:<full commit sha>
       restart: unless-stopped
       environment:
         HOST: 0.0.0.0        # only inside the Compose network; no `ports`
         PUBLIC_ORIGIN: https://vereine.example   # exactly https://{domain}
         BACKEND_URL: http://backend:8080
         SOURCE_URL: https://github.com/viberfasend/clubpub-web
       networks:
         default:
           ipv4_address: 172.30.0.251

   networks:
     default:
       ipam:
         config:
           - subnet: 172.30.0.0/24
             ip_range: 172.30.0.0/25   # dynamic addresses stay below the fixed ones
   ```

2. In `deploy/Caddyfile`, replace the last `handle` block with

   ```
   handle {
   	reverse_proxy web:4321
   }
   ```

3. In `config.toml`, let the backend's links match the UI's routes: use the
   German `[web]` block that is commented in `deploy/config.example.toml`.

`PUBLIC_ORIGIN` must equal the public origin exactly, otherwise every form
answers `403`. More about the UI, also with nginx or host networking, is in its
[`docs/deploy.md`](https://github.com/viberfasend/clubpub-web/blob/main/docs/deploy.md).

**Trusted proxies:** `[limits] trusted_proxies` takes exact IP addresses, no
CIDR ranges, and must list Caddy and the UI server; otherwise all visitors
share one rate-limit bucket (§5.12). With the fixed addresses above:

```toml
[limits]
trusted_proxies = ["172.30.0.250", "172.30.0.251"]
```

Without the reference UI you still need Caddy's part: its fixed address, the
`networks` block and `trusted_proxies = ["172.30.0.250"]`. The default
(`127.0.0.1` and `::1`) only fits when everything runs on the host network.

## 5. Start (2 min)

```sh
cd /opt/clubpub/deploy
docker compose up -d
curl https://vereine.example/healthz    # your domain; → ok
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
verification, moderation notices) are stored in the database table
`pending_mail` and nobody receives them – users cannot recover their accounts
self-service. An admin view (`GET /api/v1/admin/mail`) is planned but not built
yet ([#30](https://github.com/viberfasend/clubpub/issues/30)). Until then, create
a reset link with
`docker compose exec backend /clubpub admin reset-password <email>`, or read the table on the server (needs the `sqlite3` package):

```sh
# prints password-reset and verification links: treat the output as secret
sudo sqlite3 "$(docker volume inspect clubpub_data -f '{{.Mountpoint}}')/clubpub.sqlite" \
    'SELECT created_at, to_address, subject, body FROM pending_mail ORDER BY id'
```

To send real mails, add an
`[smtp]` section to `config.toml` and test it:

```sh
# edit config.toml: add [smtp] host/port/security/username/password/from
docker compose restart backend   # `up -d` does not notice a changed config.toml
docker compose exec backend /clubpub mail test you@example.org
```

See **[docs/email.md](email.md)** for the full guide: configuration fields,
TLS modes (`starttls`/`tls`/`none`), provider examples (Gmail, Mailgun,
SendGrid, SES, local Postfix relay), DNS records (SPF, DKIM, DMARC) and
troubleshooting.

## 6b. Inbound feed import (optional, off by default)

Clubs can import their own RSS 2.0/Atom 1.0 feeds (events and
announcements) with review and durable publishing (spec §5.15). The feature
is **off by default**; enable it in `config.toml`:

```toml
[feeds]
enabled = true
# optional; the values shown are the defaults (spec §5.7.2)
poll_interval_seconds = 900   # 5 minutes to 24 hours
max_sources_per_club = 3
max_preview_items = 25
max_response_bytes = 1048576  # 64 KiB to 1 MiB
max_items_per_poll = 100
```

The feed mails link to the web UI: set `[web] feed_source` and `feed_review`
to its routes. For the reference web UI:

```toml
[web]
feed_source = "/verwaltung/feeds/{id}"
feed_review = "/verwaltung/feeds/eintraege"
```

Restart the backend after the change (`docker compose restart backend`). What clubs can do then (via the API,
§5.15.6 – the reference web UI consumes these routes):

- create a feed source (HTTPS URL, mapping, interval), preview up to
  `max_preview_items` drafts, correct and approve them, then activate;
- choose `publish_policy = "automatic"` to publish valid deterministic items
  without review, or `"review"` to approve every item themselves;
- watch the source health and the review queue, and trigger a manual poll
  (at most once per source per minute).

Where errors show: a failing source gets `status = "error"` with
`last_error.code` (visible in `GET /api/v1/me/feed-sources/{id}`), the club
receives the mails M-13/M-14 (problem / reachable again) and M-15 (review
digest) at its account address – with `[smtp]` by mail, without it as
`pending_mail` rows for the admin. Feed URLs, response bodies and feed text
never appear in logs; only `url_hash`, source id and error codes are logged
(§5.15.7). AI-assisted classification (`[feeds.ai]`) is **not available**:
it waits for the legal/provider review (§5.15.8), and `enabled = true` there
is refused at startup.

## 7. Backups

`clubpub backup` writes a consistent snapshot (`VACUUM INTO`, mode 0600 in
`/data/backups` in the data volume, pruned by `[backup] keep_daily`/`keep_weekly`). Schedule it
daily and copy the backups off-site, encrypted (they contain the private
keys, §5.7.5):

```sh
cd /opt/clubpub
sudo cp deploy/clubpub-backup.service deploy/clubpub-backup.timer /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now clubpub-backup.timer
# Optional off-site copy (restic, encrypted): set RESTIC_REPOSITORY and
# RESTIC_PASSWORD in /opt/clubpub/deploy/.env and see deploy/backup.sh.
```

**Restore** (§5.7.5): stop the service, move `clubpub.sqlite`, `-wal`, `-shm`
aside, copy the backup to `clubpub.sqlite`, start with the same or a newer
binary. Deliveries and inbox items after the backup are lost; remote servers
re-send failed ones.

## 8. Upgrades

Read the release notes first: they name migrations, new configuration keys and
breaking changes. Migrations are forward-only. Pull the new image and restart – if migrations
are pending, the backend first writes `backups/pre-migrate-{last}-{timestamp}.sqlite`
(§5.7.5):

```sh
cd /opt/clubpub && git pull && cd deploy
# set CLUBPUB_VERSION in .env to the new release (see its release notes)
docker compose pull && docker compose up -d
docker compose restart backend caddy   # if config.toml or Caddyfile changed
curl https://vereine.example/healthz   # → ok
```

Update the backend before the web UI: a newer UI can need a newer backend.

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

Reference UI: install Node.js (version: `engines` in its `package.json`), build `viberfasend/clubpub-web` (`npm ci &&
npm run build`) and run `node dist/server/entry.mjs` as its own systemd
service on `127.0.0.1:4321` with `PUBLIC_ORIGIN=https://DOMAIN`,
`BACKEND_URL=http://127.0.0.1:8080` (the backend's `listen`) and `SOURCE_URL` (the AGPL source link);
details in its README.

Then `systemctl enable --now clubpub caddy` with the `Caddyfile` from §5.7.4
(the last `handle` proxies to the UI server) and `curl https://DOMAIN/healthz`.
