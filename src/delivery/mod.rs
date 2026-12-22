//! Persistent delivery queue in SQLite (table `delivery_job`).
//!
//! Replaces the in-memory queue of `activitypub_federation`, so nothing is
//! lost on restart. Each job is sent via `SendActivityTask` (signature per
//! draft-cavage [Conv]).
//!
//! Spec: §2.2 (delivery), §5.6 Delivery, ADR 0004

pub mod worker;
