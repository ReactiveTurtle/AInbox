use super::{InboxRepository, InboxService, ServiceError};
use crate::{choices::*, inbox::Consumer};

impl<R: InboxRepository> InboxService<R> {
    pub async fn publish_choice(
        &self,
        consumer: &Consumer,
        draft: ChoiceDraft,
    ) -> Result<PublishedChoice, ServiceError> {
        publish_permission(consumer)?;
        self.repository
            .publish_choice(consumer, draft.validate().map_err(ServiceError::Invalid)?)
            .await
    }
    pub async fn choice(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<ChoiceRequest, ServiceError> {
        read_permission(consumer)?;
        identity(id)?;
        self.repository.choice(consumer, id).await
    }
    pub async fn choices(
        &self,
        consumer: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<ChoicePage, ServiceError> {
        read_permission(consumer)?;
        if after < 0 || !(1..=100).contains(&limit) {
            return Err(ServiceError::Invalid(
                "after must be nonnegative; limit must be 1-100",
            ));
        }
        self.repository
            .choices(consumer, status, after, limit)
            .await
    }
    pub async fn reply_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        reply: ChoiceReplyDraft,
    ) -> Result<ChoiceRequest, ServiceError> {
        publish_permission(consumer)?;
        identity(id)?;
        self.repository
            .reply_choice(
                consumer,
                id,
                reply.validate().map_err(ServiceError::Invalid)?,
            )
            .await
    }
    pub async fn resolve_choice(
        &self,
        consumer: &Consumer,
        id: i64,
        resolution: ChoiceResolution,
    ) -> Result<ChoiceRequest, ServiceError> {
        publish_permission(consumer)?;
        identity(id)?;
        self.repository
            .resolve_choice(
                consumer,
                id,
                resolution.validate().map_err(ServiceError::Invalid)?,
            )
            .await
    }
    pub async fn cancel_choice(
        &self,
        consumer: &Consumer,
        id: i64,
    ) -> Result<ChoiceRequest, ServiceError> {
        publish_permission(consumer)?;
        identity(id)?;
        self.repository.cancel_choice(consumer, id).await
    }
}
fn publish_permission(consumer: &Consumer) -> Result<(), ServiceError> {
    if consumer.can_publish {
        Ok(())
    } else {
        Err(ServiceError::Forbidden)
    }
}
fn read_permission(consumer: &Consumer) -> Result<(), ServiceError> {
    if consumer.can_read {
        Ok(())
    } else {
        Err(ServiceError::Forbidden)
    }
}
fn identity(id: i64) -> Result<(), ServiceError> {
    if id > 0 {
        Ok(())
    } else {
        Err(ServiceError::NotFound)
    }
}
