//! Outward implementations of the extracted application ports.
mod consumer_actions;
pub(crate) mod consumer_inbox;
mod consumer_owner;
mod consumer_registration;
mod consumer_self;
pub mod producer_actions;
pub mod producer_dispatch;
pub(crate) mod producer_identity;
pub mod secrets;
