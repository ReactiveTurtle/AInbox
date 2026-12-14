use super::{InboxRepository, InboxService, ServiceError};
use crate::{
    choices::ChoiceStatus,
    inbox::{Consumer, NotificationDraft},
    text_requests::*,
};
impl<R: InboxRepository> InboxService<R> {
    pub async fn publish_text(
        &self,
        c: &Consumer,
        d: NotificationDraft,
    ) -> Result<PublishedText, ServiceError> {
        if !c.can_publish {
            return Err(ServiceError::Forbidden);
        }
        self.repository
            .publish_text(c, validate_draft(d).map_err(ServiceError::Invalid)?)
            .await
    }
    pub async fn text_request(&self, c: &Consumer, id: i64) -> Result<TextRequest, ServiceError> {
        if !c.can_read {
            return Err(ServiceError::Forbidden);
        }
        self.repository.text_request(c, id).await
    }
    pub async fn text_requests(
        &self,
        c: &Consumer,
        status: Option<ChoiceStatus>,
        after: i64,
        limit: i64,
    ) -> Result<TextRequestPage, ServiceError> {
        if !c.can_read {
            return Err(ServiceError::Forbidden);
        }
        if after < 0 || !(1..=100).contains(&limit) {
            return Err(ServiceError::Invalid("Invalid page"));
        }
        self.repository.text_requests(c, status, after, limit).await
    }
    pub async fn reply_text(
        &self,
        c: &Consumer,
        id: i64,
        d: TextReplyDraft,
    ) -> Result<TextRequest, ServiceError> {
        if !c.can_publish {
            return Err(ServiceError::Forbidden);
        }
        self.repository
            .reply_text(c, id, d.validate().map_err(ServiceError::Invalid)?)
            .await
    }
    pub async fn resolve_text(
        &self,
        c: &Consumer,
        id: i64,
        d: TextResolution,
    ) -> Result<TextRequest, ServiceError> {
        if !c.can_publish {
            return Err(ServiceError::Forbidden);
        }
        self.repository
            .resolve_text(c, id, d.validate().map_err(ServiceError::Invalid)?)
            .await
    }
    pub async fn cancel_text(&self, c: &Consumer, id: i64) -> Result<TextRequest, ServiceError> {
        if !c.can_publish {
            return Err(ServiceError::Forbidden);
        }
        self.repository.cancel_text(c, id).await
    }
}
