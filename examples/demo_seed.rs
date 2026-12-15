//! Demo data for a development or demo instance: six Saarland clubs with
//! events and announcements.
//!
//! ```sh
//! cargo run --example demo_seed -- path/to/config.toml
//! ```
//!
//! Uses ClubPub as a library (ADR 0009): `clubpub::build` opens the same
//! database as the running server, then clubs are inserted and events and
//! announcements are created through the domain functions – the same code
//! path the API uses. Idempotent: existing clubs are skipped. Built as an
//! example so that `cargo clippy --all-targets` keeps it compiling.

use anyhow::{anyhow, Context};
use chrono::{Datelike, Duration, Local};
use clubpub::db::actors::{find_actor_by_slug, insert_club, NewClub};
use clubpub::domain::events::{create_event, EventInput};
use clubpub::domain::notes::create_note;
use clubpub::federation::actors::generate_keypair;

struct DemoClub {
    slug: &'static str,
    name: &'static str,
    summary: &'static str,
    category: &'static str,
    street: &'static str,
    postal_code: &'static str,
    locality: &'static str,
    lat: f64,
    lon: f64,
    website: &'static str,
}

const CLUBS: &[DemoClub] = &[
    DemoClub {
        slug: "tv-musterdorf",
        name: "TV Musterdorf 1890 e.V.",
        summary: "Turnen, Handball und Kinderturnen für alle Altersgruppen.",
        category: "sports",
        street: "Hauptstraße 5",
        postal_code: "66111",
        locality: "Saarbrücken",
        lat: 49.2354,
        lon: 6.9969,
        website: "https://tv-musterdorf.example",
    },
    DemoClub {
        slug: "mv-harmonie",
        name: "Musikverein Harmonie Neunkirchen e.V.",
        summary: "Blasmusik, Jugendorchester und Konzerte im Kreis Neunkirchen.",
        category: "music",
        street: "Bahnhofstraße 12",
        postal_code: "66538",
        locality: "Neunkirchen",
        lat: 49.3449,
        lon: 7.1800,
        website: "https://mv-harmonie.example",
    },
    DemoClub {
        slug: "natur-homburg",
        name: "Naturfreunde Homburg e.V.",
        summary: "Wanderungen, Biotop-Pflege und Umweltbildung rund um Homburg.",
        category: "nature",
        street: "Schlossberg 1",
        postal_code: "66424",
        locality: "Homburg",
        lat: 49.3283,
        lon: 7.3388,
        website: "https://natur-homburg.example",
    },
    DemoClub {
        slug: "ffw-saarlouis",
        name: "Förderverein Freiwillige Feuerwehr Saarlouis e.V.",
        summary: "Unterstützt die Löschbezirke, Jugendfeuerwehr und den Tag der Feuerwehr.",
        category: "fire_rescue",
        street: "Kaiser-Wilhelm-Straße 3",
        postal_code: "66740",
        locality: "Saarlouis",
        lat: 49.3138,
        lon: 6.7518,
        website: "https://ffw-saarlouis.example",
    },
    DemoClub {
        slug: "heimat-stwendel",
        name: "Heimat- und Verkehrsverein St. Wendel e.V.",
        summary: "Stadtführungen, Wendelinusmarkt und Mundart-Abende im St. Wendeler Land.",
        category: "heritage",
        street: "Schlossstraße 7",
        postal_code: "66606",
        locality: "St. Wendel",
        lat: 49.4669,
        lon: 7.1680,
        website: "https://heimat-stwendel.example",
    },
    DemoClub {
        slug: "chor-merzig",
        name: "Kirchenchor St. Peter Merzig e.V.",
        summary: "Vierstimmiger Chor, Konzerte im Advent und offene Singstunden.",
        category: "church",
        street: "Propsteistraße 1",
        postal_code: "66663",
        locality: "Merzig",
        lat: 49.4434,
        lon: 6.6383,
        website: "https://chor-merzig.example",
    },
];

/// Local date `days` from today at `hour:00`, as `YYYY-MM-DDTHH:MM`.
fn local_at(days: i64, hour: u32) -> String {
    let date = Local::now().date_naive() + Duration::days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:00",
        date.year(),
        date.month(),
        date.day(),
        hour
    )
}

/// Local date `days` from today, as `YYYY-MM-DD` (all-day events).
fn local_date(days: i64) -> String {
    (Local::now().date_naive() + Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "config.toml".to_owned());
    let config = clubpub::Config::load(&path).with_context(|| format!("configuration {path}"))?;
    let app = clubpub::build(config).await?;
    let data = app.federation.to_request_data();

    for (index, club) in CLUBS.iter().enumerate() {
        if find_actor_by_slug(&data.db, club.slug).await?.is_some() {
            println!("skip {} (exists)", club.slug);
            continue;
        }
        let keys = generate_keypair()?;
        let actor = insert_club(
            &data.db,
            &data.config,
            &NewClub {
                slug: club.slug,
                name: club.name,
                status: "active",
                summary: Some(club.summary),
                category: Some(club.category),
                legal_form: Some("registered"),
                register_nr: Some("VR 1234"),
                register_court: Some("AG Saarbrücken"),
                website: Some(club.website),
                street: Some(club.street),
                postal_code: Some(club.postal_code),
                locality: Some(club.locality),
                lat: Some(club.lat),
                lon: Some(club.lon),
                keys: &keys,
            },
        )
        .await?;
        println!("club {} created", club.slug);

        let offset = index as i64 * 3;
        let events = [
            EventInput {
                name: Some(format!("Tag der offenen Tür – {}", club.locality)),
                description: Some(
                    "Schauen Sie vorbei!\n\nProgramm, Kaffee und Kuchen. Mehr unter https://example.org"
                        .to_owned(),
                ),
                start_local: Some(local_at(5 + offset, 14)),
                end_local: Some(local_at(5 + offset, 18)),
                ..Default::default()
            },
            EventInput {
                name: Some("Jahreshauptversammlung".to_owned()),
                description: Some("Tagesordnung folgt per Aushang.".to_owned()),
                start_local: Some(local_at(12 + offset, 19)),
                location_name: Some("Vereinsheim".to_owned()),
                ..Default::default()
            },
            EventInput {
                name: Some("Sommerfest".to_owned()),
                description: Some("Für die ganze Familie.".to_owned()),
                all_day: Some(true),
                start_local: Some(local_date(20 + offset)),
                end_local: Some(local_date(21 + offset)),
                ..Default::default()
            },
        ];
        for input in &events {
            let event = create_event(&data, &actor, input)
                .await
                .map_err(|err| anyhow!("create_event for {}: {err:?}", club.slug))?;
            println!("  event {} ({})", event.uuid, event.name);
        }
        let note = create_note(
            &data,
            &actor,
            "Neue Trainingszeiten ab nächster Woche – Details auf unserer Webseite.",
        )
        .await
        .map_err(|err| anyhow!("create_note for {}: {err:?}", club.slug))?;
        println!("  note {}", note.uuid);
    }
    println!("done");
    Ok(())
}
