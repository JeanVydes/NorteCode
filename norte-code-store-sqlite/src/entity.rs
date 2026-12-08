//! `SeaORM` entities for the tables the `SQLite` adapter stores.
//!
//! Each entity mirrors one table of the schema in [`crate::schema`]: the one
//! place a column's name and type is declared, so a query names a column
//! through it instead of through a string. The schema itself is still the SQL
//! the store creates, and a test opens a database written by an older build
//! and runs every entity query against it.
//!
//! Columns keep the shapes the store already writes: timestamps are RFC 3339
//! text, counters are integers even where the record holds a `u64`, and a
//! structured value is the JSON text of its column. The conversion to the
//! record a caller sees stays in one function per type, next to the record.

pub mod blobs;
pub mod costs;
pub mod effects;
pub mod logical_sessions;
pub mod nodes;
pub mod requests;
pub mod session_compactions;
pub mod session_node_owners;
pub mod sessions;
pub mod settings;
