//! Verified native completion reply capability, shared by consumer UI/API and Telegram.
use crate::{
    opencode::OpenCodeClient,
    postgres::PostgresInbox,
    service::{InboxService, ServiceError},
    text_requests::TextReplyDraft,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post},
};
use serde::Serialize;
use std::sync::Arc;
#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompletionView {
    pub outcome: &'static str,
    pub completed_at_millis: i64,
    pub directory: String,
    pub full_message: String,
    pub reply_text: Option<String>,
    pub reply_status: String,
}
pub struct ReplyTarget {
    pub session: String,
    pub idle: String,
    pub native_message: Option<String>,
    pub view: CompletionView,
}
pub struct CompletionReplies {
    repository: PostgresInbox,
    service: InboxService<PostgresInbox>,
    native: Option<OpenCodeClient>,
    allowed_consumer: Option<String>,
}
impl CompletionReplies {
    pub fn new(repository: PostgresInbox, native: Option<OpenCodeClient>) -> Self {
        Self {
            service: InboxService::new(repository.clone()),
            repository,
            native,
            allowed_consumer: None,
        }
    }
    pub fn allow_consumer(mut self, name: String) -> Self {
        self.allowed_consumer = Some(name);
        self
    }
    pub fn routes(self) -> Router {
        Router::new()
            .route("/v1/notifications/{id}/completion", get(describe))
            .route("/v1/notifications/{id}/reply", post(reply))
            .layer(axum::extract::DefaultBodyLimit::max(128 * 1024))
            .layer(axum::middleware::map_response(super::http::no_store))
            .with_state(Arc::new(self))
    }
}
#[utoipa::path(get,path="/v1/notifications/{id}/completion",tag="Completion replies",operation_id="getCompletionReply",params(("id"=i64,Path)),security(("consumerBearer"=[])),responses((status=200,body=CompletionView),(status=404,description="Not a trusted native completion in this inbox"),(status=401,description="Invalid key"),(status=403,description="Missing read permission or Origin"),(status=503,description="Native configuration or storage unavailable")))]
pub async fn describe(
    State(s): State<Arc<CompletionReplies>>,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<CompletionView>, ServiceError> {
    let c = super::http::authenticate(&s.service, &h).await?;
    if !c.can_read {
        return Err(ServiceError::Forbidden);
    }
    let native = s.native.as_ref().ok_or(ServiceError::NotFound)?;
    let mut view = s
        .repository
        .completion_target(&c, id, native.origin())
        .await?
        .view;
    if view.reply_status == "Available"
        && (!c.can_publish
            || c.inbox != "personal"
            || s.allowed_consumer.as_deref() != Some(c.name.as_str()))
    {
        view.reply_status = "Unavailable".into();
    }
    Ok(Json(view))
}
#[utoipa::path(post,path="/v1/notifications/{id}/reply",tag="Completion replies",operation_id="replyToCompletion",params(("id"=i64,Path)),request_body=TextReplyDraft,security(("consumerBearer"=[])),responses((status=200,body=CompletionView),(status=404,description="Not a trusted native completion"),(status=409,description="Stale completion or conflicting reply"),(status=401,description="Invalid key"),(status=403,description="Missing read-publish permission or Origin"),(status=503,description="Dispatch not confirmed; never blindly retried")))]
pub async fn reply(
    State(s): State<Arc<CompletionReplies>>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(d): Json<TextReplyDraft>,
) -> Result<Json<CompletionView>, ServiceError> {
    let c = super::http::authenticate(&s.service, &h).await?;
    if !c.can_read
        || !c.can_publish
        || c.inbox != "personal"
        || s.allowed_consumer.as_deref() != Some(c.name.as_str())
    {
        return Err(ServiceError::Forbidden);
    }
    let d = d.validate().map_err(ServiceError::Invalid)?;
    let native = s.native.as_ref().ok_or(ServiceError::Unavailable)?;
    let target = s
        .repository
        .completion_target(&c, id, native.origin())
        .await?;
    if target.view.reply_status == "Sent" {
        return if target.view.reply_text.as_deref() == Some(&d.text) {
            Ok(Json(target.view))
        } else {
            Err(ServiceError::ChoiceConflict)
        };
    }
    if target.view.reply_status == "Pending" {
        if target.view.reply_text.as_deref() != Some(&d.text) {
            return Err(ServiceError::ChoiceConflict);
        }
        let message = target.native_message.ok_or(ServiceError::Unavailable)?;
        if !native
            .prompt_received(&target.session, &message)
            .await
            .map_err(|_| ServiceError::Unavailable)?
        {
            return Err(ServiceError::Unavailable);
        }
        s.repository.completion_reply_sent(id).await?;
        return Ok(Json(
            s.repository
                .completion_target(&c, id, native.origin())
                .await?
                .view,
        ));
    }
    if target.view.reply_status != "Available" {
        return Err(ServiceError::ChoiceConflict);
    }
    let observed = native
        .observe_session(&target.session)
        .await
        .map_err(|_| ServiceError::Unavailable)?;
    if observed.created_by_todograph
        || observed
            .completion
            .as_ref()
            .is_none_or(|v| v.idle_message_id != target.idle)
    {
        return Err(ServiceError::ChoiceConflict);
    }
    if let Some(message) = s
        .repository
        .claim_completion_reply(id, &d.text, "consumerApi", Some(c.id), None)
        .await?
    {
        native
            .reply(&target.session, &message, &d.text)
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        s.repository.completion_reply_sent(id).await?;
    }
    Ok(Json(
        s.repository
            .completion_target(&c, id, native.origin())
            .await?
            .view,
    ))
}
