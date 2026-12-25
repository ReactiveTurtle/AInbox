//! Concrete composition and process lifecycle; Domain and Application remain inward-only.
mod core;
pub(crate) mod dispatch;
mod routes;

pub use core::serve;
pub use routes::{owner_routes, owner_routes_with_telegram};
