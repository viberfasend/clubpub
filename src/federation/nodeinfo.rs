//! NodeInfo 2.1 [Conv] – software information for other servers.
//!
//! Spec: §5.2 URL scheme

use crate::db::actors::count_active_clubs;
use crate::error::Result;
use crate::federation::FedData;
use axum::response::{IntoResponse, Json, Response};
use serde::Serialize;

/// `rel` of the NodeInfo 2.1 link in `/.well-known/nodeinfo` [Conv].
const NODEINFO_2_1_REL: &str = "http://nodeinfo.diaspora.software/ns/schema/2.1";
/// `rel` of the FEP-2677 relay link (the relay actor as `Application`).
const FEP_2677_REL: &str = "https://www.w3.org/ns/activitystreams#Application";

/// Link entry of the `/.well-known/nodeinfo` document [Conv].
#[derive(Debug, Serialize)]
struct NodeInfoLink {
    rel: &'static str,
    href: String,
}

/// `/.well-known/nodeinfo` document [Conv].
#[derive(Debug, Serialize)]
struct WellKnownNodeInfo {
    links: Vec<NodeInfoLink>,
}

/// NodeInfo 2.1 document [Conv]: software `clubpub` with the version of the
/// binary, protocol `activitypub`, `openRegistrations` from `[instance]
/// registration_open`, user count = active clubs.
///
/// Spec: §5.2 URL scheme
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct NodeInfo {
    version: &'static str,
    software: Software,
    protocols: Vec<&'static str>,
    services: Services,
    open_registrations: bool,
    usage: Usage,
}

/// Spec: §5.2 NodeInfo 2.1
#[derive(Debug, Serialize)]
struct Software {
    name: &'static str,
    version: &'static str,
}

/// Spec: §5.2 NodeInfo 2.1 (no inbound/outbound services beyond ActivityPub)
#[derive(Debug, Serialize)]
struct Services {
    inbound: Vec<String>,
    outbound: Vec<String>,
}

/// Spec: §5.2 NodeInfo 2.1
#[derive(Debug, Serialize)]
struct Usage {
    users: Users,
}

/// Spec: §5.2 NodeInfo 2.1 – `total` = number of active club actors
#[derive(Debug, Serialize)]
struct Users {
    total: i64,
}

/// `GET /.well-known/nodeinfo` – links document with `Content-Type:
/// application/json` [Conv: Mobilizon rejects other types]: the NodeInfo
/// 2.1 document and the FEP-2677 link to the relay actor
/// (`https://www.w3.org/ns/activitystreams#Application` → `{base_url}/relay`).
///
/// Spec: §5.2 URL scheme (AC-11)
pub async fn well_known(data: FedData) -> Result<Response> {
    let base_url = data.config.base_url();
    let doc = WellKnownNodeInfo {
        links: vec![
            NodeInfoLink {
                rel: NODEINFO_2_1_REL,
                href: format!("{base_url}/nodeinfo/2.1"),
            },
            NodeInfoLink {
                rel: FEP_2677_REL,
                href: format!("{base_url}/relay"),
            },
        ],
    };
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        Json(doc),
    )
        .into_response())
}

/// `GET /nodeinfo/2.1` – NodeInfo document (software `clubpub`, version of
/// the binary, protocol `activitypub`, `openRegistrations` =
/// `[instance] registration_open`, user counts) [Conv].
///
/// Spec: §5.2 URL scheme, §5.7.2
pub async fn nodeinfo(data: FedData) -> Result<Response> {
    let total = count_active_clubs(&data.db).await?;
    let doc = NodeInfo {
        version: "2.1",
        software: Software {
            name: "clubpub",
            version: env!("CARGO_PKG_VERSION"),
        },
        protocols: vec!["activitypub"],
        services: Services {
            inbound: vec![],
            outbound: vec![],
        },
        // Pilot (§4.1): registration is closed; `auth/register` is not
        // routed. Forced to false regardless of `[instance] registration_open`.
        open_registrations: false,
        usage: Usage {
            users: Users { total },
        },
    };
    Ok(Json(doc).into_response())
}
