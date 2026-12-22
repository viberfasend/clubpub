# Email Setup for Hosters (spec §5.11.7, §5.7.2)

ClubPub sends plain-text emails for password resets, email address
verification, moderation notices, feed-import notices and admin notifications (templates M-01 to
M-15, §5.11.7). This guide covers setting up outgoing mail on your instance.

## How it works

Every email is first written to a durable queue (`mail_job` table) in the
same database transaction as the action that triggered it (ADR 0019). A
background worker picks up due jobs and sends them via SMTP. Failed sends
are retried 3 times over 30 minutes (after 1, 5 and 24 minutes); after the
third failure the mail is moved to the `pending_mail` table.

**Without `[smtp]` configured**, no emails are sent. Instead, every mail is
stored directly as a `pending_mail` row. Nobody receives them: the admin
has to read the table and pass reset or verification links on by hand. The
planned admin view (`GET /api/v1/admin/mail`) is not built yet
([#30](https://github.com/viberfasend/clubpub/issues/30)); the query for the
database is in [install.md §6a](install.md#6a-email-setup-optional-recommended-for-production).
Rows are deleted after 7 days. This is the
default for a quick start, but production instances should configure SMTP so
users can recover their accounts self-service.

## Configuration

Add an `[smtp]` section to your `config.toml`:

```toml
[smtp]
host = "smtp.example.org"
port = 587                        # 587 = STARTTLS (default), 465 = implicit TLS, 25 = no TLS
security = "starttls"             # optional: "starttls", "tls" or "none"; default by port (465 = "tls")
username = "clubpub@vereine.example"
password = "your-smtp-password"
from = "ClubPub <noreply@vereine.example>"
```

### Fields

| Field | Required | Default | Description |
|---|---|---|---|
| `host` | yes | – | Hostname of the SMTP server |
| `port` | no | `587` | SMTP port: 587 (STARTTLS), 465 (implicit TLS), 25 (no TLS) |
| `security` | no | by port: 465 → `"tls"`, otherwise `"starttls"` | `"starttls"` (STARTTLS after connect, required), `"tls"` (implicit TLS from first byte), `"none"` (no encryption – local relay only) |
| `username` | no | `""` | SMTP AUTH username; leave empty with `password` for no auth |
| `password` | no | `""` | SMTP AUTH password; leave empty with `username` for no auth |
| `from` | yes | – | Sender address, e.g. `ClubPub <noreply@vereine.example>` |

`username` and `password` must **both** be set (SMTP AUTH) or **both** be
empty (no authentication – only for a local relay that does not require
AUTH). The configuration is validated at startup; an invalid `[smtp]`
section aborts the server (§5.7.1).

### Security modes

- **`starttls`** (default except on port 465; port 587): The connection starts plain and is
  upgraded to TLS via the STARTTLS command. This is the standard submission
  port and the right choice for virtually all mail providers.
- **`tls`** (port 465): Implicit TLS from the first byte (SMTPS). Used by
  some providers as an alternative to STARTTLS.
- **`none`** (port 25): No encryption. Only safe for a relay on `localhost`
  or a private network (e.g. a local Postfix or a container sidecar). The
  configuration validator accepts it only for a loopback or private IP
  address, `localhost`, or a single-label name such as a Compose service
  (`postfix`); every dotted host name is refused.

## Testing the setup

Use the `mail test` subcommand to verify the SMTP configuration before going
live:

```sh
# Docker deployment:
docker compose exec backend /clubpub mail test you@example.org

# Binary/systemd deployment:
clubpub mail test you@example.org --config /etc/clubpub/config.toml
```

The command sends a test mail **directly** via SMTP (not through the queue),
so it fails immediately when the server is unreachable, the credentials are
wrong or the sender address is rejected. Check the recipient's inbox (and
spam folder) to confirm delivery.

Without an `[smtp]` section the command explains how to configure one and
exits with status 1.

## Provider examples

### Generic SMTP provider (STARTTLS, port 587)

Most mail hosts (Hetzner, mailbox.org, Posteo, Gandi, OVH, …) work with:

```toml
[smtp]
host = "smtp.example.org"
port = 587
security = "starttls"
username = "clubpub@vereine.example"
password = "your-smtp-password"
from = "ClubPub <noreply@vereine.example>"
```

### Gmail / Google Workspace

```toml
[smtp]
host = "smtp.gmail.com"
port = 587
security = "starttls"
username = "your-account@gmail.com"
password = "your-app-password"   # NOT the account password – use an app password
from = "ClubPub <your-account@gmail.com>"
```

Google requires an [app password](https://support.google.com/accounts/answer/185833)
when 2-factor authentication is enabled. The `from` address must match the
authenticated account or be an alias configured in the account.

### Mailgun

```toml
[smtp]
host = "smtp.mailgun.org"
port = 587
security = "starttls"
username = "postmaster@mg.vereine.example"
password = "your-mailgun-smtp-password"
from = "ClubPub <noreply@mg.vereine.example>"
```

### SendGrid

```toml
[smtp]
host = "smtp.sendgrid.net"
port = 587
security = "starttls"
username = "apikey"               # literally the string "apikey"
password = "your-sendgrid-api-key"
from = "ClubPub <noreply@vereine.example>"
```

### Amazon SES

```toml
[smtp]
host = "email-smtp.eu-central-1.amazonaws.com"
port = 587
security = "starttls"
username = "your-ses-smtp-username"
password = "your-ses-smtp-password"
from = "ClubPub <noreply@vereine.example>"
```

SES requires [verified sender identities](https://docs.aws.amazon.com/ses/latest/dg/creating-identities.html)
and starts in the sandbox (sending only to verified addresses) until you
request production access.

### Local relay (Postfix, no AUTH)

When Postfix (or another MTA) runs on the same host and accepts mail from
localhost without authentication:

```toml
[smtp]
host = "127.0.0.1"
port = 25
security = "none"
username = ""
password = ""
from = "ClubPub <noreply@vereine.example>"
```

With Docker Compose, `127.0.0.1` is the ClubPub container itself, not the
server. Run the relay as a Compose service and use its name
(`host = "postfix"`), or use the host's address on the Docker network.

The local MTA then handles delivery, queueing and retries. Make sure it is
configured to relay for your domain and has proper DNS records (see below).

## DNS records (SPF, DKIM, DMARC)

For reliable delivery and to avoid spam filters, configure these DNS records
for the domain used in the `from` address. The exact values depend on your
provider – this section explains what to ask for.

### SPF (Sender Policy Framework)

A TXT record listing the servers allowed to send mail for your domain:

```
vereine.example.  IN  TXT  "v=spf1 include:_spf.example.org ~all"
```

Ask your SMTP provider for the correct `include:` value. `~all` (softfail) is
a safe start; switch to `-all` (hardfail) once you are sure no other servers
send mail for the domain.

### DKIM (DomainKeys Identified Mail)

A TXT record with a public key; the provider signs outgoing mails with the
private key. Most providers either:

- give you a CNAME or TXT record to publish (Mailgun, SendGrid, SES), or
- sign with their own domain automatically (small providers).

Ask your provider for the DKIM record name and value.

### DMARC (Domain-based Message Authentication)

A TXT record that tells receivers what to do with mails failing SPF/DKIM:

```
_dmarc.vereine.example.  IN  TXT  "v=DMARC1; p=none; rua=mailto:admin@vereine.example"
```

Start with `p=none` (monitor only, collect reports), then move to `p=quarantine`
and finally `p=reject` once SPF and DKIM are aligned.

### Reverse DNS (PTR)

If you run your **own** mail server (not a relay), the server's IP needs a
PTR record matching its hostname, and the hostname must resolve back to the
IP (forward-confirmed reverse DNS). This does not apply when sending through
a provider's SMTP server.

## Troubleshooting

### `clubpub mail test` fails with a connection error

- Check that the server can reach the SMTP host and port:
  `nc -zv smtp.example.org 587` (or `telnet smtp.example.org 587`).
- Cloud firewalls often block outgoing port 25; use 587 (STARTTLS) or 465
  (TLS) instead.
- In a Docker deployment the container needs outgoing network access; check
  that no firewall rule blocks the container's traffic.

### Authentication fails (535 / 535-5.7.8)

- Verify username and password. For Gmail use an app password, not the
  account password.
- Some providers require the `from` address to match the authenticated
  account.

### Mails arrive but land in spam

- Set up SPF, DKIM and DMARC (see above).
- Check that the `from` domain matches the domain of your instance.
- Warm up the sending domain: send low volumes first.

### Mails are stored as `pending_mail` instead of being sent

- No `[smtp]` section is configured – add one and restart.
- Or all 3 retries failed (after 30 minutes). The job is removed then, so look
  for the reason in the backend log (`docker compose logs backend`); while
  retries are still running it is in `mail_job.last_error`.

### TLS errors

- `security = "starttls"` with a server that only offers implicit TLS → use
  `security = "tls"` and port 465.
- Certificate errors → the server's TLS certificate is invalid or the system
  CA store is missing; the Docker image includes current Mozilla roots.

## Privacy note

Recipient addresses never appear in application logs (§5.7.3); they live
only in the `mail_job` and `pending_mail` database tables. The `mail test`
command prints the recipient address you passed on the command line – that is
the operator's own input, not application logging.
