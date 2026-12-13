//! Embedded static files and the external tile file.
//!
//! Spec: §2.2 (map, delivery format), §5.2 (`/static`, `/tiles`), ADR 0006

use crate::error::{Error, Result};
use crate::federation::FedData;
use axum::body::Body;
use axum::extract::Path;
use axum::http::{header, Request};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;
use tower::ServiceExt;
use tower_http::services::ServeFile;

/// Contents of `static/`, embedded at compile time.
#[derive(RustEmbed)]
#[folder = "static/"]
#[exclude = "tiles/*"]
pub struct Static;

/// `GET /static/{path}` – serve an embedded file.
///
/// Spec: §5.2 URL scheme (`/static/…`)
pub async fn static_file(Path(path): Path<String>) -> Result<Response> {
    let file = Static::get(&path).ok_or(Error::NotFound)?;
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    Ok((
        [
            (header::CONTENT_TYPE, mime.as_ref().to_owned()),
            (header::CACHE_CONTROL, "public, max-age=3600".to_owned()),
        ],
        file.data.into_owned(),
    )
        .into_response())
}

/// `GET /tiles/saarland.pmtiles` – tile file from the data directory with
/// HTTP range support (PMTiles reads via range requests).
///
/// Spec: §5.2 URL scheme (`/tiles/saarland.pmtiles`), ADR 0006
pub async fn tiles(data: FedData, request: Request<Body>) -> Result<Response> {
    let path = data.config.tiles_path();
    if !path.is_file() {
        return Err(Error::NotFound);
    }
    // ServeFile never fails (its error type is `Infallible`); I/O errors
    // become HTTP status codes in the response.
    let Ok(response) = ServeFile::new(path).oneshot(request).await;
    Ok(response.into_response())
}
