#![recursion_limit = "256"]

//! kAI daemon library surface, exposed so integration tests can run the real
//! server against a temporary socket and database.

pub mod app;
pub mod compose;
pub mod config;
pub mod media;
pub mod run;
pub mod server;
pub mod settings;
