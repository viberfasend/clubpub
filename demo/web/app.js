// Demo frontend for ClubPub – no build step, no external resources.
// Data: /map.geojson (map data, spec §5.9.3) and the backend's ActivityPub
// objects (Accept: application/activity+json). The backend answers browser
// requests to /v/{slug}, /e/{uuid}, /n/{uuid} with 303 to /verein/{slug},
// /termin/{uuid}, /mitteilung/{uuid}; Caddy serves index.html for these paths.

const AS2 = "application/activity+json";
const BBOX = [6.35, 49.1, 7.41, 49.64]; // [instance] bbox: [min_lon, min_lat, max_lon, max_lat]
const main = document.getElementById("main");

// Screenshot helper: ?theme=light or ?theme=dark forces a colour scheme for
// this browser tab (kept in sessionStorage); ?theme=auto resets it.
{
  const param = new URLSearchParams(location.search).get("theme");
  if (param === "auto") sessionStorage.removeItem("theme");
  else if (param === "light" || param === "dark") sessionStorage.setItem("theme", param);
  const theme = sessionStorage.getItem("theme");
  if (theme) document.documentElement.style.colorScheme = theme;
}

// Categories of spec §5.9.6 with a colour for chips and avatars.
const CATEGORIES = {
  sports: { label: "Sport", mz: "SPORTS", color: "#1f7a4d" },
  music: { label: "Musik", mz: "MUSIC", color: "#8a3ab9" },
  culture: { label: "Kultur & Theater", mz: "PERFORMING_VISUAL_ARTS", color: "#b5442c" },
  fire_rescue: { label: "Feuerwehr & Rettung", mz: "COMMUNITY", color: "#c0262d" },
  social: { label: "Soziales & Gesundheit", mz: "CAUSES", color: "#b8336a" },
  nature: { label: "Natur & Umwelt", mz: "OUTDOORS_ADVENTURE", color: "#3c7a1e" },
  heritage: { label: "Heimat & Brauchtum", mz: "LANGUAGE_CULTURE", color: "#8a5a14" },
  church: { label: "Kirche & Religion", mz: "SPIRITUALITY_RELIGION_BELIEFS", color: "#4b5aa8" },
  youth_family: { label: "Jugend & Familie", mz: "FAMILY_EDUCATION", color: "#c2410c" },
  education: { label: "Bildung & Wissenschaft", mz: "LEARNING", color: "#0f6e8c" },
  hobby: { label: "Hobby & Freizeit", mz: "GAMES", color: "#6b5bd6" },
  politics: { label: "Politik & Bürgerinitiativen", mz: "MOVEMENTS_POLITICS", color: "#5a6170" },
  other: { label: "Sonstiges", mz: "MEETING", color: "#5a6170" },
};
const CATEGORY_BY_MZ = Object.fromEntries(Object.entries(CATEGORIES).map(([slug, c]) => [c.mz, slug]));

// Simplified outline of the Saarland (lon, lat), hand-drawn for a schematic
// map – not survey data.
const SAARLAND = [
  [6.37, 49.46], [6.43, 49.48], [6.47, 49.52], [6.55, 49.55], [6.6, 49.6], [6.7, 49.63],
  [6.85, 49.62], [6.97, 49.64], [7.05, 49.62], [7.14, 49.58], [7.25, 49.57], [7.3, 49.52],
  [7.33, 49.45], [7.4, 49.4], [7.4, 49.33], [7.36, 49.25], [7.3, 49.17], [7.25, 49.12],
  [7.15, 49.13], [7.08, 49.15], [7.02, 49.19], [6.95, 49.2], [6.88, 49.21], [6.82, 49.19],
  [6.74, 49.17], [6.66, 49.22], [6.58, 49.27], [6.55, 49.33], [6.48, 49.35], [6.44, 49.4],
  [6.38, 49.42],
];

// ---------------------------------------------------------------- helpers

class HttpError extends Error {
  constructor(status, path) {
    super(`${status} for ${path}`);
    this.status = status;
  }
}

async function getJson(path, accept = "application/json") {
  // Revalidate cached responses (feeds send ETag), so new data shows up at once.
  const response = await fetch(path, { headers: { Accept: accept }, cache: "no-cache" });
  if (!response.ok) throw new HttpError(response.status, path);
  return response.json();
}

const fetchAs2 = (path) => getJson(path, AS2);

function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (value === undefined || value === null || value === false) continue;
    if (key === "class") node.className = value;
    else if (key === "style") node.style.cssText = value;
    else node.setAttribute(key, value === true ? "" : value);
  }
  node.append(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

function svg(tag, attrs = {}, ...children) {
  const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  node.append(...children.flat(Infinity).filter(Boolean));
  return node;
}

const ALLOWED = ["p", "br", "a", "strong", "em", "ul", "ol", "li", "blockquote"];

// The backend generates this HTML from plain text and sanitizes it; we still
// never assign it with innerHTML. setHTML() sanitizes natively; where it is
// missing (Safari), an inert DOMParser document is filtered by an allowlist.
function setSafeHTML(target, html) {
  if ("setHTML" in Element.prototype) {
    target.setHTML(html, { sanitizer: { elements: ALLOWED, attributes: ["href", "rel"] } });
    return;
  }
  const doc = new DOMParser().parseFromString(html, "text/html");
  const clean = (node) => {
    const out = [];
    for (const child of node.childNodes) {
      if (child.nodeType === Node.TEXT_NODE) {
        out.push(document.createTextNode(child.textContent));
      } else if (child.nodeType === Node.ELEMENT_NODE && ALLOWED.includes(child.localName)) {
        const copy = document.createElement(child.localName);
        if (child.localName === "a") {
          const href = child.getAttribute("href") ?? "";
          if (/^https?:\/\//i.test(href)) copy.setAttribute("href", href);
          copy.setAttribute("rel", "nofollow noopener noreferrer");
        }
        copy.append(...clean(child));
        out.push(copy);
      }
    }
    return out;
  };
  target.replaceChildren(...clean(doc.body));
}

function html(tag, markup, attrs = {}) {
  const node = el(tag, attrs);
  setSafeHTML(node, markup ?? "");
  return node;
}

const path = (url) => new URL(url, location.origin).pathname;
const lastSegment = (url) => path(url).split("/").pop();

function initials(name) {
  const words = name
    .replace(/\b(e\.?\s?V\.?|\d+)\b/g, "")
    .split(/[\s-]+/)
    .filter((w) => /^\p{L}/u.test(w));
  return words.slice(0, 2).map((w) => w[0].toUpperCase()).join("") || "?";
}

function category(slug) {
  return CATEGORIES[slug] ?? CATEGORIES.other;
}

function avatar(name, catSlug, big = false) {
  return el(
    "span",
    { class: big ? "avatar big" : "avatar", style: `--cat: ${category(catSlug).color}`, "aria-hidden": "true" },
    initials(name),
  );
}

function categoryChip(slug) {
  if (!slug) return null;
  const c = category(slug);
  return el("span", { class: "chip cat", style: `--cat: ${c.color}` }, c.label);
}

function statusChip(status) {
  const s = String(status ?? "").toLowerCase();
  if (s === "cancelled") return el("span", { class: "chip cancelled" }, "Abgesagt");
  if (s === "postponed" || s === "tentative") return el("span", { class: "chip postponed" }, "Verschoben");
  return null;
}

function setTitle(text) {
  document.title = `${text} – ClubPub`;
}

function render(...nodes) {
  main.replaceChildren(...nodes);
}

function markCurrentNav() {
  for (const link of document.querySelectorAll(".site-menu a")) {
    if (link.getAttribute("href") === location.pathname) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
}

// ---------------------------------------------------------------- events

// Normalises a GeoJSON event feature or an AS2 Event object.
function fromFeature(f) {
  const p = f.properties;
  return {
    uuid: p.uuid, name: p.name, start: p.start, timezone: p.timezone || "Europe/Berlin",
    allDay: p.all_day, status: p.status, category: p.category,
    place: [p.location_name, p.locality].filter(Boolean).join(", "),
    club: p.club_name, clubSlug: p.club_slug,
  };
}

function fromAs2(e) {
  const address = e.location?.address ?? {};
  return {
    uuid: lastSegment(e.id), name: e.name, start: e.startTime, timezone: e.timezone || "Europe/Berlin",
    allDay: e.isAllDayEvent, status: e.status, category: CATEGORY_BY_MZ[e.category],
    place: [e.location?.name, address.addressLocality].filter(Boolean).join(", "),
  };
}

function dateParts(ev) {
  const date = new Date(ev.start);
  const opts = { timeZone: ev.timezone };
  return {
    day: new Intl.DateTimeFormat("de-DE", { ...opts, day: "numeric" }).format(date),
    month: new Intl.DateTimeFormat("de-DE", { ...opts, month: "short" }).format(date).replace(".", ""),
    weekday: new Intl.DateTimeFormat("de-DE", { ...opts, weekday: "short" }).format(date),
    time: ev.allDay
      ? "ganztägig"
      : `${new Intl.DateTimeFormat("de-DE", { ...opts, hour: "2-digit", minute: "2-digit" }).format(date)} Uhr`,
    long: new Intl.DateTimeFormat("de-DE", { ...opts, dateStyle: "full" }).format(date),
  };
}

function eventItem(ev) {
  const d = dateParts(ev);
  return el(
    "li",
    { class: "event" },
    el("time", { class: "datebadge", datetime: ev.start }, el("span", { class: "day" }, d.day), el("span", { class: "month" }, d.month)),
    el(
      "div",
      {},
      el("h3", {}, el("a", { href: `/termin/${ev.uuid}` }, ev.name), " ", statusChip(ev.status)),
      el("p", {}, [`${d.weekday}, ${d.time}`, ev.place].filter(Boolean).join(" · ")),
      ev.club ? el("p", {}, el("a", { href: `/verein/${ev.clubSlug}` }, ev.club)) : null,
    ),
  );
}

// ---------------------------------------------------------------- map

function saarlandMap(clubs) {
  const [minLon, minLat, maxLon, maxLat] = BBOX;
  // Equirectangular projection scaled by cos(latitude) so the shape is not stretched.
  const kx = Math.cos((((minLat + maxLat) / 2) * Math.PI) / 180);
  const width = 640;
  const height = Math.round((width * (maxLat - minLat)) / ((maxLon - minLon) * kx));
  const pad = 24;
  const x = (lon) => pad + ((lon - minLon) / (maxLon - minLon)) * (width - 2 * pad);
  const y = (lat) => pad + ((maxLat - lat) / (maxLat - minLat)) * (height - 2 * pad);
  const outline = SAARLAND.map(([lon, lat], i) => `${i ? "L" : "M"}${x(lon).toFixed(1)},${y(lat).toFixed(1)}`).join("") + "Z";

  const markers = clubs.map((c) => {
    const [lon, lat] = c.coordinates;
    const cx = x(lon);
    const cy = y(lat);
    // Label right of the dot; left when near the right edge; below at the edge.
    const rel = cx / width;
    const place =
      rel > 0.84
        ? { x: cx, y: cy + 36, anchor: "middle" }
        : rel > 0.62
          ? { x: cx - 22, y: cy + 6, anchor: "end" }
          : { x: cx + 22, y: cy + 6, anchor: "start" };
    return svg(
      "a",
      { href: `/verein/${c.slug}`, "aria-label": `${c.name}, ${c.upcoming} Termine` },
      svg("circle", { class: "club-dot", cx, cy, r: 16 }),
      svg("text", { class: "count", x: cx, y: cy }, String(c.upcoming)),
      svg("text", { class: "label", x: place.x, y: place.y, "text-anchor": place.anchor }, c.locality || c.name),
    );
  });

  return el(
    "figure",
    { style: "margin: 0" },
    svg(
      "svg",
      { class: "map", viewBox: `0 0 ${width} ${height}`, role: "img", "aria-label": "Karte des Saarlands mit Vereinen und der Zahl ihrer kommenden Termine" },
      svg("path", { class: "land", d: outline }),
      svg("text", { class: "region", x: width / 2, y: height - 14 }, "Saarland"),
      ...markers,
    ),
    el("figcaption", { class: "map-note" }, "Zahl im Kreis = kommende Termine. Schematische Karte, ohne externe Kartendienste."),
  );
}

// Real map (demo): Leaflet with OpenStreetMap tiles. Returns a container that
// is initialised after it is in the DOM; falls back to the schematic SVG map
// when Leaflet could not be loaded (offline, blocked CDN).
function realMap(clubs) {
  const container = el("div", { class: "leaflet-map", role: "region", "aria-label": "Karte der Vereine im Saarland" });
  const init = () => {
    if (typeof window.L === "undefined") {
      container.replaceWith(saarlandMap(clubs));
      return;
    }
    const L = window.L;
    const [minLon, minLat, maxLon, maxLat] = BBOX;
    const map = L.map(container, { scrollWheelZoom: false, zoomSnap: 0.25 });
    L.tileLayer("https://tile.openstreetmap.org/{z}/{x}/{y}.png", {
      maxZoom: 18,
      attribution: '&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a>-Mitwirkende',
    }).addTo(map);
    const points = clubs.map((c) => [c.coordinates[1], c.coordinates[0]]);
    map.fitBounds(points.length > 1 ? points : [[minLat, minLon], [maxLat, maxLon]], { padding: [50, 40], maxZoom: 12 });
    for (const c of clubs) {
      const [lon, lat] = c.coordinates;
      const pin = el("span", { class: "pin", style: `--cat: ${category(c.category).color}` }, String(c.upcoming));
      const marker = L.marker([lat, lon], {
        icon: L.divIcon({ html: pin, className: "", iconSize: [34, 34], iconAnchor: [17, 17] }),
        title: c.name,
        alt: `${c.name}, ${c.upcoming} Termine`,
      }).addTo(map);
      marker.bindTooltip(el("span", {}, c.locality || c.name), {
        permanent: true, direction: "top", offset: [0, -20], className: "pin-label",
      });
      marker.bindPopup(
        el("div", {},
          el("a", { href: `/verein/${c.slug}` }, c.name),
          el("div", { class: "muted" }, `${c.upcoming} kommende Termine`)),
      );
    }
  };
  // Leaflet is a deferred classic script; by the time the view renders it is loaded.
  queueMicrotask(init);
  return el("figure", { style: "margin: 0" }, container,
    el("figcaption", { class: "map-note" }, "Zahl im Kreis = kommende Termine. Kartendaten © OpenStreetMap-Mitwirkende."));
}

// ---------------------------------------------------------------- views

async function homeView() {
  setTitle("Start");
  const instance = await getJson("/api/v1/instance").catch(() => ({}));
  const geo = await getJson("/map.geojson", "application/geo+json");
  const clubFeatures = geo.features.filter((f) => f.properties.type === "club");
  const eventFeatures = geo.features.filter((f) => f.properties.type === "event");
  const groups = await Promise.all(
    clubFeatures.map((f) =>
      Promise.all([
        fetchAs2(`/v/${f.properties.slug}`).catch(() => null),
        fetchAs2(`/v/${f.properties.slug}/followers`).catch(() => ({ totalItems: 0 })),
      ]),
    ),
  );
  const clubs = clubFeatures.map((f, i) => ({
    slug: f.properties.slug,
    name: f.properties.name,
    category: f.properties.category,
    locality: f.properties.locality,
    upcoming: f.properties.upcoming_event_count ?? 0,
    coordinates: f.geometry.coordinates,
    group: groups[i][0],
    followers: groups[i][1].totalItems ?? 0,
  }));
  const events = eventFeatures.map(fromFeature).sort((a, b) => new Date(a.start) - new Date(b.start));

  if (!clubs.length) {
    render(
      el("section", { class: "hero" }, el("h1", {}, "Noch keine Vereine"), el("p", {}, "Demo-Daten anlegen: docker compose run --rm seed")),
    );
    return;
  }

  render(
    el(
      "section",
      { class: "hero" },
      el("h1", {}, "Vereine im Fediverse – Termine im Saarland"),
      instance.description ? el("p", { class: "instance-note" }, instance.description) : null,
      el(
        "p",
        {},
        "Jeder Verein hat ein eigenes Profil im Fediverse. Wer ihm aus Mastodon oder Mobilizon folgt, sieht neue Termine direkt in der Timeline – und abonniert sie im Kalender.",
      ),
      el(
        "ul",
        { class: "stats" },
        el("li", {}, el("strong", {}, String(clubs.length)), " Vereine"),
        el("li", {}, el("strong", {}, String(events.length)), " Termine in den nächsten 90 Tagen"),
        el("li", {}, "ActivityPub · iCal · RSS"),
      ),
    ),
    el(
      "section",
      { class: "split" },
      el("div", { class: "panel" }, el("h2", {}, "Karte"), realMap(clubs)),
      el(
        "div",
        { class: "panel" },
        el("h2", {}, "Nächste Termine"),
        el("ul", { class: "events" }, events.slice(0, 6).map(eventItem)),
        el(
          "p",
          { class: "buttons", style: "margin-block-start: 1rem" },
          el("a", { class: "button", href: "/events.ics" }, "📅 Alle Termine abonnieren"),
          el("a", { class: "button", href: "/events.rss" }, "RSS"),
        ),
      ),
    ),
    el(
      "section",
      {},
      el("h2", { class: "section" }, "Vereine"),
      el(
        "ul",
        { class: "grid" },
        clubs.map((c) =>
          el(
            "li",
            { class: "panel club" },
            el(
              "header",
              {},
              avatar(c.name, c.category),
              el("div", {}, el("h3", {}, el("a", { href: `/verein/${c.slug}` }, c.name)), categoryChip(c.category)),
            ),
            c.group ? html("div", c.group.summary, { class: "summary" }) : null,
            el(
              "footer",
              {},
              el("span", { class: "handle" }, `@${c.slug}@${location.hostname}`),
              el("span", {}, `${c.followers} Folgende`),
            ),
          ),
        ),
      ),
    ),
  );
}

async function clubView(slug) {
  const [group, outbox, followers, geo] = await Promise.all([
    fetchAs2(`/v/${slug}`),
    fetchAs2(`/v/${slug}/outbox?page=1`).catch(() => ({ orderedItems: [] })),
    fetchAs2(`/v/${slug}/followers`).catch(() => ({ totalItems: 0 })),
    getJson("/map.geojson", "application/geo+json").catch(() => ({ features: [] })),
  ]);
  const feature = geo.features.find((f) => f.properties.type === "club" && f.properties.slug === slug);
  const cat = feature?.properties.category;
  const objects = (outbox.orderedItems ?? []).map((a) => a.object).filter(Boolean);
  const events = objects
    .filter((o) => o.type === "Event")
    .map(fromAs2)
    .sort((a, b) => new Date(a.start) - new Date(b.start));
  const notes = objects.filter((o) => o.type === "Note");
  const fields = (group.attachment ?? []).filter((a) => a.type === "PropertyValue");
  setTitle(group.name);

  render(
    el(
      "section",
      { class: "page-head" },
      avatar(group.name, cat, true),
      el(
        "div",
        {},
        el("h1", {}, group.name),
        el("p", {}, el("span", { class: "handle" }, `@${group.webfinger}`), ` · ${followers.totalItems ?? 0} Folgende `, categoryChip(cat)),
      ),
    ),
    el(
      "section",
      { class: "split" },
      el(
        "div",
        { class: "panel" },
        el("h2", {}, "Termine"),
        events.length ? el("ul", { class: "events" }, events.map(eventItem)) : el("p", { class: "muted" }, "Keine Termine."),
        notes.length ? el("h2", { style: "margin-block-start: 1.5rem" }, "Mitteilungen") : null,
        notes.map((n) =>
          el(
            "div",
            { class: "event", style: "grid-template-columns: 1fr" },
            el("p", {}, new Date(n.published).toLocaleDateString("de-DE", { dateStyle: "long" })),
            html("div", n.content, { class: "prose" }),
          ),
        ),
      ),
      el(
        "div",
        { class: "panel" },
        el("h2", {}, "Über den Verein"),
        html("div", group.summary, { class: "prose" }),
        fields.length ? el("dl", { class: "fields" }, fields.map((f) => [el("dt", {}, f.name), html("dd", f.value)])) : null,
        el("h2", { style: "margin-block-start: 1.5rem" }, "Folgen & abonnieren"),
        el("p", { class: "muted" }, "In Mastodon oder Mobilizon nach ", el("span", { class: "handle" }, `@${group.webfinger}`), " suchen und folgen."),
        el(
          "p",
          { class: "buttons" },
          el("a", { class: "button primary", href: `/v/${slug}.ics` }, "📅 Kalender abonnieren"),
          el("a", { class: "button", href: `/v/${slug}.rss` }, "RSS"),
        ),
      ),
    ),
    el("a", { class: "back", href: "/" }, "← Alle Vereine"),
  );
}

async function eventView(uuid) {
  const event = await fetchAs2(`/e/${uuid}`);
  const club = await fetchAs2(path(event.attributedTo));
  const ev = fromAs2(event);
  const d = dateParts(ev);
  const address = event.location?.address ?? {};
  const where = [event.location?.name, address.streetAddress, [address.postalCode, address.addressLocality].filter(Boolean).join(" ")]
    .filter(Boolean)
    .join(", ");
  setTitle(event.name);

  render(
    el(
      "section",
      { class: "page-head" },
      el("time", { class: "datebadge", datetime: ev.start, style: "inline-size: 4.5rem" }, el("span", { class: "day" }, d.day), el("span", { class: "month" }, d.month)),
      el(
        "div",
        {},
        el("h1", {}, event.name, " ", statusChip(ev.status)),
        el("p", {}, el("a", { href: `/verein/${lastSegment(club.id)}` }, club.name), " ", categoryChip(ev.category)),
      ),
    ),
    el(
      "section",
      { class: "split" },
      el(
        "div",
        { class: "panel" },
        el("dl", { class: "fields" }, el("dt", {}, "Wann"), el("dd", {}, `${d.long}, ${d.time}`), el("dt", {}, "Wo"), el("dd", {}, where || "–")),
        el("h2", { style: "margin-block-start: 1.5rem" }, "Beschreibung"),
        html("div", event.content, { class: "prose" }),
        el("p", { class: "buttons" }, el("a", { class: "button primary", href: `/v/${lastSegment(club.id)}.ics` }, "📅 In den Kalender")),
      ),
      el(
        "div",
        {},
        el("p", { class: "caption" }, "So erscheint der Termin in der Mastodon-Timeline der Folgenden:"),
        el(
          "article",
          { class: "toot", "aria-label": "Vorschau des Beitrags im Fediverse" },
          el(
            "div",
            { class: "who" },
            avatar(club.name, ev.category),
            el("div", {}, el("strong", {}, club.name), el("span", {}, `@${club.webfinger}`)),
          ),
          el(
            "div",
            { class: "body" },
            el("strong", { class: "title" }, event.name),
            html("div", event.summary),
            el("p", {}, el("a", { href: event.url }, event.url)),
          ),
          el("div", { class: "bar", "aria-hidden": "true" }, el("span", {}, "↩ Antworten"), el("span", {}, "⇄ Teilen"), el("span", {}, "☆ Favorisieren")),
        ),
      ),
    ),
    el("a", { class: "back", href: `/verein/${lastSegment(club.id)}` }, `← ${club.name}`),
  );
}

async function noteView(uuid) {
  const note = await fetchAs2(`/n/${uuid}`);
  const club = await fetchAs2(path(note.attributedTo));
  setTitle(`Mitteilung von ${club.name}`);
  render(
    el(
      "section",
      { class: "page-head" },
      avatar(club.name, null, true),
      el("div", {}, el("h1", {}, `Mitteilung von ${club.name}`), el("p", {}, new Date(note.published).toLocaleString("de-DE", { dateStyle: "long", timeStyle: "short" }))),
    ),
    el("div", { class: "panel" }, html("div", note.content, { class: "prose" })),
    el("a", { class: "back", href: `/verein/${lastSegment(club.id)}` }, `← ${club.name}`),
  );
}

// Impressum from the operator data of the backend configuration ([legal],
// GET /api/v1/instance, spec §5.13).
async function impressumView() {
  const instance = await getJson("/api/v1/instance");
  const legal = instance.legal ?? {};
  setTitle("Impressum");
  render(
    el("section", { class: "page-head" }, el("h1", {}, "Impressum")),
    el(
      "div",
      { class: "panel prose" },
      el("p", {}, el("strong", {}, "Testinstanz: "), "Dieses Angebot dient nur zum Ausprobieren der Software ClubPub. Alle Vereine, Termine und Mitteilungen sind fiktiv."),
      el("h2", {}, "Angaben gemäß § 5 DDG"),
      el("p", {}, legal.operator_name ?? "–", el("br"), ...(legal.operator_address ?? "").split(",").flatMap((part, i) => (i ? [el("br"), part.trim()] : [part.trim()]))),
      legal.operator_representative ? el("p", {}, `Vertreten durch: ${legal.operator_representative}`) : null,
      el("h2", {}, "Kontakt"),
      legal.operator_email ? el("p", {}, "E-Mail: ", el("a", { href: `mailto:${legal.operator_email}` }, legal.operator_email)) : null,
      el("h2", {}, "Software"),
      el("p", {}, "ClubPub ist freie Software (AGPL-3.0): ", el("a", { href: "https://github.com/viberfasend/clubpub" }, "github.com/viberfasend/clubpub")),
    ),
  );
}

function staticView(title, ...text) {
  setTitle(title);
  render(el("section", { class: "page-head" }, el("h1", {}, title)), el("div", { class: "panel" }, ...text.map((t) => el("p", {}, t))));
}

function errorView(error) {
  const status = error instanceof HttpError ? error.status : 0;
  const messages = {
    403: "Dieser Verein ist derzeit gesperrt.",
    404: "Diese Seite gibt es nicht.",
    410: "Dieser Inhalt wurde gelöscht.",
  };
  setTitle("Nicht verfügbar");
  render(
    el("section", { class: "page-head" }, el("h1", {}, "Nicht verfügbar")),
    el("div", { class: "panel" }, el("p", { class: "error" }, messages[status] ?? `Fehler beim Laden (${error.message}).`), el("a", { href: "/" }, "Zur Startseite")),
  );
}

// ---------------------------------------------------------------- router

const routes = [
  [/^\/$/, () => homeView()],
  [/^\/verein\/([a-z0-9-]+)$/, (m) => clubView(m[1])],
  [/^\/termin\/([0-9a-f-]{36})$/, (m) => eventView(m[1])],
  [/^\/mitteilung\/([0-9a-f-]{36})$/, (m) => noteView(m[1])],
  [/^\/impressum$/, () => impressumView()],
  [/^\/datenschutz$/, () => staticView("Datenschutz", "Diese Instanz setzt keine Cookies für Besucher.", "Demo-Hinweis: Die Karte lädt Kacheln von OpenStreetMap (tile.openstreetmap.org) und die Bibliothek Leaflet von unpkg.com; dabei sieht der jeweilige Server Ihre IP-Adresse. Der produktive Betrieb nutzt eine selbst gehostete Karte ohne externe Anfragen.")],
];

async function route() {
  markCurrentNav();
  for (const [pattern, view] of routes) {
    const match = location.pathname.match(pattern);
    if (match) {
      try {
        await view(match);
      } catch (error) {
        errorView(error);
      }
      return;
    }
  }
  errorView(new HttpError(404, location.pathname));
}

route();
