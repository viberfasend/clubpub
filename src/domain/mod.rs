//! Domain layer: pure business logic (categories, text/HTML, date lines,
//! event lifecycle) that the API (slice P7) and the federation layer call.
//!
//! ADR 0009: the backend is headless; these functions are the domain functions
//! the web UI's API will use.

pub mod accounts;
pub mod admin;
pub mod category;
pub mod club;
pub mod dates;
pub mod delivery;
pub mod error;
pub mod events;
pub mod moderation;
pub mod notes;
pub mod remote_actor;
pub mod text;
