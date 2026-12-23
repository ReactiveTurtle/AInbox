//! Application boundary used by HTTP now and by delivery adapters in later slices.

use std::{future::Future, sync::Arc};

use sha2::{Digest, Sha256};

use crate::choices::{
    ChoiceDraft, ChoicePage, ChoiceReplyDraft, ChoiceRequest, ChoiceResolution, ChoiceStatus,
    PublishedChoice,
};
use crate::inbox::{Consumer, InboxEntry, InboxPage, NotificationDraft, PublishedNotification};

pub mod action_dispatch;
pub mod admin;
mod choices;
pub mod cli;
#[cfg(feature = "legacy-postgres")]
pub mod completion_replies;
pub mod consumer_admin;
pub mod consumers;
pub mod core;
pub mod http;
pub mod integration_admin;
pub mod integrations;
pub mod logging;
#[cfg(feature = "legacy-postgres")]
pub mod monitor;
#[cfg(feature = "legacy-postgres")]
pub mod native_permissions;
pub mod owner_accounts;
pub mod owner_auth;
pub mod producer_actions;
#[cfg(feature = "legacy-postgres")]
pub mod telegram;
pub mod telegram_control;
mod text_requests;
pub mod vk;
pub mod workspace;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ServiceError {
    Unauthorized,
    Forbidden,
    Invalid(&'static str),
    Conflict,
    ChoiceConflict,
    NotFound,
    Unavailable,
}

pub trait InboxRepository: Send + Sync {
    fn publish_text(
        &self,
        _consumer: &Consumer,
        _draft: NotificationDraft,
    ) -> impl Future<Output = Result<crate::text_requests::PublishedText, ServiceError>> + Send
    {
        async { Err(ServiceError::Unavailable) }
    }
    fn text_request(
        &self,
        _consumer: &Consumer,
        _id: i64,
    ) -> impl Future<Output = Result<crate::text_requests::TextRequest, ServiceError>> + Send {
        async { Err(ServiceError::Unavailable) }
    }
    fn text_requests(
        &self,
        _consumer: &Consumer,
        _status: Option<ChoiceStatus>,
        _after: i64,
        _limit: i64,
    ) -> impl Future<Output = Result<crate::text_requests::TextRequestPage, ServiceError>> + Send
    {
        async { Err(ServiceError::Unavailable) }
    }
    fn reply_text(
        &self,
        _consumer: &Consumer,
        _id: i64,
        _draft: crate::text_requests::TextReplyDraft,
    ) -> impl Future<Output = Result<crate::text_requests::TextRequest, ServiceError>> + Send {
        async { Err(ServiceError::Unavailable) }
    }
    fn resolve_text(
        &self,
        _consumer: &Consumer,
        _id: i64,
        _draft: crate::text_requests::TextResolution,
    ) -> impl Future<Output = Result<crate::text_requests::TextRequest, ServiceError>> + Send {
        async { Err(ServiceError::Unavailable) }
    }
    fn cancel_text(
        &self,
        _consumer: &Consumer,
        _id: i64,
    ) -> impl Future<Output = Result<crate::text_requests::TextRequest, ServiceError>> + Send {
        async { Err(ServiceError::Unavailable) }
    }
    fn publish_choice(
        &self,
        consumer: &Consumer,
        draft: ChoiceDraft,
    ) -> impl Future<Output = Result<PublishedChoice, ServiceError>> + Send;
    fn choice(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> impl Future<Output = Result<ChoiceRequest, ServiceError>> + Send;
    fn choices(
        &self,
        consumer: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> impl Future<Output = Result<ChoicePage, ServiceError>> + Send;
    fn reply_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        reply: ChoiceReplyDraft,
    ) -> impl Future<Output = Result<ChoiceRequest, ServiceError>> + Send;
    fn resolve_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        resolution: ChoiceResolution,
    ) -> impl Future<Output = Result<ChoiceRequest, ServiceError>> + Send;
    fn cancel_choice(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> impl Future<Output = Result<ChoiceRequest, ServiceError>> + Send;
    fn health(&self) -> impl Future<Output = Result<(), ServiceError>> + Send;
    fn consumer(
        &self,
        hash: &[u8],
    ) -> impl Future<Output = Result<Option<Consumer>, ServiceError>> + Send;
    fn publish(
        &self,
        consumer: &Consumer,
        draft: NotificationDraft,
    ) -> impl Future<Output = Result<PublishedNotification, ServiceError>> + Send;
    fn list(
        &self,
        consumer: &Consumer,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> impl Future<Output = Result<InboxPage, ServiceError>> + Send;
    fn mark_read(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> impl Future<Output = Result<InboxEntry, ServiceError>> + Send;
}

pub struct InboxService<R: InboxRepository> {
    repository: Arc<R>,
}

impl<R: InboxRepository> InboxService<R> {
    pub fn new(repository: R) -> Self {
        Self {
            repository: Arc::new(repository),
        }
    }
    pub async fn health(&self) -> Result<(), ServiceError> {
        self.repository.health().await
    }

    pub async fn authenticate(&self, token: &str) -> Result<Consumer, ServiceError> {
        if token.len() != 71
            || !token.starts_with("ainbox_")
            || !token.as_bytes()[7..].iter().all(u8::is_ascii_hexdigit)
        {
            return Err(ServiceError::Unauthorized);
        }
        self.repository
            .consumer(&token_hash(token))
            .await?
            .ok_or(ServiceError::Unauthorized)
    }

    pub async fn publish(
        &self,
        consumer: &Consumer,
        draft: NotificationDraft,
    ) -> Result<PublishedNotification, ServiceError> {
        if !consumer.can_publish {
            return Err(ServiceError::Forbidden);
        }
        self.repository
            .publish(consumer, draft.validate().map_err(ServiceError::Invalid)?)
            .await
    }

    pub async fn list(
        &self,
        consumer: &Consumer,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> Result<InboxPage, ServiceError> {
        if !consumer.can_read {
            return Err(ServiceError::Forbidden);
        }
        if after < 0 || !(1..=100).contains(&limit) {
            return Err(ServiceError::Invalid(
                "after must be nonnegative; limit must be 1-100",
            ));
        }
        self.repository
            .list(consumer, after, limit, include_inactive)
            .await
    }

    pub async fn mark_read(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<InboxEntry, ServiceError> {
        if !consumer.can_read {
            return Err(ServiceError::Forbidden);
        }
        if id < 1 {
            return Err(ServiceError::NotFound);
        }
        self.repository.mark_read(consumer, id).await
    }
}

pub fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

pub fn generate_token() -> Result<String, ServiceError> {
    use std::fmt::Write;
    let mut random = [0_u8; 32];
    getrandom::fill(&mut random).map_err(|_| ServiceError::Unavailable)?;
    let mut token = String::with_capacity(71);
    token.push_str("ainbox_");
    for byte in random {
        write!(&mut token, "{byte:02x}").expect("formatting into a String cannot fail");
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_and_only_the_hash_is_a_storage_value() {
        let first = generate_token().unwrap();
        let second = generate_token().unwrap();
        assert_eq!(first.len(), 71);
        assert_ne!(first, second);
        assert_eq!(token_hash(&first).len(), 32);
        assert_ne!(token_hash(&first), token_hash(&second));
    }
}
