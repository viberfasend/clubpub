//! Prints the OpenAPI document of the JSON API to standard output.
//!
//! ```sh
//! cargo run --example openapi > openapi.json
//! ```
//!
//! Needs no server, configuration or database. The project page
//! (`site/`, `.github/workflows/pages.yml`) is built from this output, so the
//! published API reference cannot drift from the code (ADR 0015).
//!
//! Spec: §5.10.1

fn main() -> anyhow::Result<()> {
    println!("{}", clubpub::api::openapi_document().to_pretty_json()?);
    Ok(())
}
