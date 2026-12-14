use std::future::Future;

use super::{InboxRepository, InboxService, ServiceError, token_hash};
use crate::consumers::{ConsumerInboxEntry, ConsumerInboxPage, InboxClient};

pub trait ConsumerRepository: InboxRepository {
    fn inbox_client(
        &self,
        hash: &[u8],
    ) -> impl Future<Output = Result<Option<InboxClient>, ServiceError>> + Send;
    fn consumer_inbox(
        &self,
        client: &InboxClient,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> impl Future<Output = Result<ConsumerInboxPage, ServiceError>> + Send;
    fn consumer_mark_read(
        &self,
        client: &InboxClient,
        id: i64,
    ) -> impl Future<Output = Result<ConsumerInboxEntry, ServiceError>> + Send;
}

impl<R: ConsumerRepository> InboxService<R> {
    pub async fn authenticate_inbox_client(
        &self,
        token: &str,
    ) -> Result<InboxClient, ServiceError> {
        if token.len() != 71
            || !token.starts_with("ainbox_")
            || !token.as_bytes()[7..].iter().all(u8::is_ascii_hexdigit)
        {
            return Err(ServiceError::Unauthorized);
        }
        self.repository
            .inbox_client(&token_hash(token))
            .await?
            .ok_or(ServiceError::Unauthorized)
    }

    pub async fn consumer_inbox(
        &self,
        client: &InboxClient,
        after: i64,
        limit: i64,
        include_inactive: bool,
    ) -> Result<ConsumerInboxPage, ServiceError> {
        if after < 0 || !(1..=100).contains(&limit) {
            return Err(ServiceError::Invalid(
                "after must be nonnegative; limit must be 1-100",
            ));
        }
        self.repository
            .consumer_inbox(client, after, limit, include_inactive)
            .await
    }

    pub async fn consumer_mark_read(
        &self,
        client: &InboxClient,
        id: i64,
    ) -> Result<ConsumerInboxEntry, ServiceError> {
        if id < 1 {
            return Err(ServiceError::NotFound);
        }
        self.repository.consumer_mark_read(client, id).await
    }
}
