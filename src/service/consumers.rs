use std::future::Future;

use super::{InboxRepository, InboxService, ServiceError, token_hash};
use crate::consumers::{
    ConsumerInboxEntry, ConsumerInboxPage, ConsumerRegistration, CreatedInboxClient, InboxClient,
    InboxClientInfo,
    actions::{ActionReceipt, ConsumerActionDraft, PublishedAction},
};

pub trait ConsumerRepository: InboxRepository {
    fn consumer_action(
        &self,
        client: &InboxClient,
        id: i64,
        draft: ConsumerActionDraft,
    ) -> impl Future<Output = Result<PublishedAction, ServiceError>> + Send;
    fn consumer_action_receipt(
        &self,
        client: &InboxClient,
        id: i64,
        operation_id: &str,
    ) -> impl Future<Output = Result<ActionReceipt, ServiceError>> + Send;
    fn register_inbox_client(
        &self,
        name: &str,
    ) -> impl Future<Output = Result<CreatedInboxClient, ServiceError>> + Send;
    fn inbox_client_info(
        &self,
        client: &InboxClient,
    ) -> impl Future<Output = Result<InboxClientInfo, ServiceError>> + Send;
    fn revoke_own_inbox_client(
        &self,
        client: &InboxClient,
    ) -> impl Future<Output = Result<(), ServiceError>> + Send;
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
    pub async fn consumer_action(
        &self,
        client: &InboxClient,
        id: i64,
        draft: ConsumerActionDraft,
    ) -> Result<PublishedAction, ServiceError> {
        if id <= 0 {
            return Err(ServiceError::NotFound);
        }
        draft.validate().map_err(ServiceError::Invalid)?;
        self.repository.consumer_action(client, id, draft).await
    }
    pub async fn consumer_action_receipt(
        &self,
        client: &InboxClient,
        id: i64,
        operation_id: &str,
    ) -> Result<ActionReceipt, ServiceError> {
        if id <= 0 || !crate::consumers::valid_creation_id(operation_id) {
            return Err(ServiceError::NotFound);
        }
        self.repository
            .consumer_action_receipt(client, id, operation_id)
            .await
    }
    pub async fn register_inbox_client(
        &self,
        draft: ConsumerRegistration,
    ) -> Result<CreatedInboxClient, ServiceError> {
        let name = draft.name.trim();
        if !crate::inbox::single_line(name, 120) {
            return Err(ServiceError::Invalid(
                "name must contain 1-120 characters without controls",
            ));
        }
        self.repository.register_inbox_client(name).await
    }

    pub async fn inbox_client_info(
        &self,
        client: &InboxClient,
    ) -> Result<InboxClientInfo, ServiceError> {
        self.repository.inbox_client_info(client).await
    }

    pub async fn revoke_own_inbox_client(&self, client: &InboxClient) -> Result<(), ServiceError> {
        self.repository.revoke_own_inbox_client(client).await
    }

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
