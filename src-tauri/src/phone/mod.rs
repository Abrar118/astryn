//! Phone access: pairing codes, sessions, push subscriptions, and loopback server.

// Used by the phone server commands added in the next step.
#![allow(dead_code)]

pub mod events;
pub mod guard;
pub mod pairing;
pub mod push;
pub mod routes;
pub mod server;
pub mod store;
