//! HTTP adapters for use cases extracted from the legacy service boundary.
pub mod consumer_actions;
pub(crate) mod consumer_auth;
pub mod consumer_inbox;
pub mod consumer_owner;
pub mod consumer_registration;
pub mod consumer_self;
pub(crate) mod pagination;
pub mod producer_actions;
pub mod producer_identity;
