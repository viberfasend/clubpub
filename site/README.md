# Project page

Source of <https://viberfasend.github.io/clubpub/>: what ClubPub does and does
not do, and the API reference. Built and deployed by
[`.github/workflows/pages.yml`](../.github/workflows/pages.yml) from `main`;
pull requests only build it.

| File | Content |
|---|---|
| `index.html`, `api/index.html` | Hand-written pages; `{{NAME}}` is filled in by the build |
| `operations.json` | A short title for every `/api/v1` operation |
| `api/reference.js` | Starts the renderer ([Redoc](https://github.com/Redocly/redoc), MIT) |
| `social-card.png` | Preview picture for shared links, made for this page |

The OpenAPI document is generated from the code at build time and not
committed. `scripts/build-site.py` fails when the hand-written parts no longer
match the code, for example when a new route has no title in
`operations.json` or a route listed as "not built" exists.

## Build it locally

Use the Redoc version pinned in the workflow:

```sh
cargo run --example openapi > /tmp/openapi.json
mkdir /tmp/redoc && curl -fsSL https://registry.npmjs.org/redoc/-/redoc-3.3.0.tgz | tar -xz -C /tmp/redoc
python3 scripts/build-site.py --openapi /tmp/openapi.json --redoc /tmp/redoc/package \
  --commit "$(git rev-parse HEAD)" --out /tmp/site
python3 -m http.server -d /tmp/site
```

## Rules for changes

- The pages load nothing from other hosts. A `Content-Security-Policy` in each
  page enforces it. After a Redoc update, open the API page and check the
  browser's network and console panels, and search.
- Claims must match the code and the spec. Say "not yet" for planned features
  and do not claim that something works with a product nobody has tested.
- Screenshots show the reference UI with demo data and are labelled as an
  example client.
