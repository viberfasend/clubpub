from dataclasses import dataclass


@dataclass(frozen=True)
class Surface:
    key: str
    title: str
    focus: str
    paths: tuple[str, ...]


SURFACES: tuple[Surface, ...] = (
    Surface(
        key="http-signatures",
        title="HTTP Signature verification of incoming ActivityPub",
        focus="Signature parsing, digest verification, key fetching/caching, replay protection, LD-signature edge cases, algorithm confusion, missing/invalid Date and Digest headers.",
        paths=("src/federation", "tests/federation.rs"),
    ),
    Surface(
        key="ssrf",
        title="SSRF protection for remote fetches and deliveries",
        focus="URL validation before fetch/delivery: scheme allowlist, private/loopback/link-local IP ranges including DNS-rebinding and redirects, IPv6 forms, decimal/hex IP encodings, port restrictions.",
        paths=("src/delivery", "src/federation", "src/feed_import", "tests/feed_fetch.rs"),
    ),
    Surface(
        key="html-sanitizing",
        title="HTML sanitising of incoming and outgoing content",
        focus="Sanitizer bypasses (mXSS, nested tags, SVG/MathML, event handlers, javascript: URLs, data: URLs), escaping in feeds/RSS/iCal/JSON, content-type confusion.",
        paths=("src/feeds", "src/web", "src/federation", "src/domain"),
    ),
    Surface(
        key="feed-import",
        title="Feed importer: fetching and parsing registered feeds",
        focus="Fetch limits, decompression bombs, parser abuse (XML/JSON), SSRF via feed URLs, stored payload injection through feed entries, error handling leaking internals.",
        paths=("src/feed_import", "tests/feed_import.rs", "tests/feed_fetch.rs"),
    ),
    Surface(
        key="auth-sessions",
        title="Sessions, CSRF protection and passwords",
        focus="Session fixation/invalidation, cookie flags (Secure/HttpOnly/SameSite), CSRF token binding and timing-safe comparison, password hashing parameters, login rate limiting and user enumeration.",
        paths=("src/web", "src/api", "src/ratelimit.rs", "tests/web.rs"),
    ),
    Surface(
        key="key-management",
        title="Handling of private keys and backups",
        focus="Key storage permissions, key material in logs/errors, backup encryption, key rotation, secrets in config handling.",
        paths=("src/domain", "src/db", "src/config.rs", "src/cli.rs"),
    ),
    Surface(
        key="api-surface",
        title="JSON API attack surface",
        focus="Authorization checks per endpoint (IDOR), input validation and mass assignment, SQL injection in query builders, pagination/DoS, error leakage, rate limiting per route.",
        paths=("src/api", "src/db", "tests/api.rs"),
    ),
    Surface(
        key="delivery",
        title="Outbound federation delivery",
        focus="Signature generation for outgoing activities, retry/backoff amplification, queue poisoning via crafted inboxes, retry storms, header injection in delivery requests.",
        paths=("src/delivery", "src/federation"),
    ),
    Surface(
        key="web-handlers",
        title="Web handlers: headers, redirects, uploads",
        focus="Open redirects, security headers (CSP, X-Content-Type-Options, frame options), cache poisoning, path traversal in static/feed routes, template injection.",
        paths=("src/web", "src/feeds", "tests/web.rs"),
    ),
)

SURFACE_KEYS: tuple[str, ...] = tuple(s.key for s in SURFACES)
