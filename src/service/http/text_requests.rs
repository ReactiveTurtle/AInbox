use crate::{
    choices::ChoiceStatus,
    inbox::NotificationDraft,
    service::{InboxRepository, InboxService, ServiceError},
    text_requests::*,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use std::sync::Arc;
pub(super) fn routes<R: InboxRepository + 'static>() -> Router<Arc<InboxService<R>>> {
    Router::new()
        .route("/v1/text-requests", get(list::<R>).post(publish::<R>))
        .route("/v1/text-requests/{id}", get(read::<R>))
        .route("/v1/text-requests/{id}/reply", post(reply::<R>))
        .route("/v1/text-requests/{id}/resolve", post(resolve::<R>))
        .route("/v1/text-requests/{id}/cancel", post(cancel::<R>))
}
#[utoipa::path(post,path="/v1/text-requests",tag="Text requests",request_body=NotificationDraft,security(("consumerBearer"=[])),responses((status=201,body=TextRequest),(status=200,body=TextRequest),(status=409,description="Conflicting source ID"),(status=401,description="Invalid key"),(status=403,description="Missing permission or Origin"),(status=503,description="Storage unavailable")))]
pub(super) async fn publish<R: InboxRepository>(
    State(s): State<Arc<InboxService<R>>>,
    h: HeaderMap,
    Json(d): Json<NotificationDraft>,
) -> Result<Response, ServiceError> {
    let c = super::authenticate(&s, &h).await?;
    let r = s.publish_text(&c, d).await?;
    Ok((
        if r.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(r.request),
    )
        .into_response())
}
#[derive(Deserialize, utoipa::IntoParams)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[into_params(parameter_in=Query)]
pub(super) struct TextQuery {
    status: Option<ChoiceStatus>,
    after: Option<i64>,
    limit: Option<i64>,
}
#[utoipa::path(get,path="/v1/text-requests",tag="Text requests",params(TextQuery),security(("consumerBearer"=[])),responses((status=200,body=TextRequestPage),(status=401,description="Invalid key"),(status=403,description="Missing permission or Origin"),(status=503,description="Storage unavailable")))]
pub(super) async fn list<R: InboxRepository>(
    State(s): State<Arc<InboxService<R>>>,
    h: HeaderMap,
    Query(q): Query<TextQuery>,
) -> Result<Json<TextRequestPage>, ServiceError> {
    let c = super::authenticate(&s, &h).await?;
    Ok(Json(
        s.text_requests(&c, q.status, q.after.unwrap_or(0), q.limit.unwrap_or(50))
            .await?,
    ))
}
#[utoipa::path(get,path="/v1/text-requests/{id}",tag="Text requests",params(("id"=i64,Path)),security(("consumerBearer"=[])),responses((status=200,body=TextRequest),(status=404,description="Not owned"),(status=401,description="Invalid key"),(status=403,description="Missing permission or Origin"),(status=503,description="Storage unavailable")))]
pub(super) async fn read<R: InboxRepository>(
    State(s): State<Arc<InboxService<R>>>,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<TextRequest>, ServiceError> {
    let c = super::authenticate(&s, &h).await?;
    Ok(Json(s.text_request(&c, id).await?))
}
#[utoipa::path(post,path="/v1/text-requests/{id}/reply",tag="Text requests",params(("id"=i64,Path)),request_body=TextReplyDraft,security(("consumerBearer"=[])),responses((status=200,body=TextRequest),(status=409,description="Closed or conflicting reply"),(status=401,description="Invalid key"),(status=403,description="Missing permission or Origin"),(status=503,description="Storage unavailable")))]
pub(super) async fn reply<R: InboxRepository>(
    State(s): State<Arc<InboxService<R>>>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(d): Json<TextReplyDraft>,
) -> Result<Json<TextRequest>, ServiceError> {
    let c = super::authenticate(&s, &h).await?;
    Ok(Json(s.reply_text(&c, id, d).await?))
}
#[utoipa::path(post,path="/v1/text-requests/{id}/resolve",tag="Text requests",params(("id"=i64,Path)),request_body=TextResolution,security(("consumerBearer"=[])),responses((status=200,body=TextRequest),(status=409,description="Conflicting receipt"),(status=401,description="Invalid key"),(status=403,description="Missing permission or Origin"),(status=503,description="Storage unavailable")))]
pub(super) async fn resolve<R: InboxRepository>(
    State(s): State<Arc<InboxService<R>>>,
    h: HeaderMap,
    Path(id): Path<i64>,
    Json(d): Json<TextResolution>,
) -> Result<Json<TextRequest>, ServiceError> {
    let c = super::authenticate(&s, &h).await?;
    Ok(Json(s.resolve_text(&c, id, d).await?))
}
#[utoipa::path(post,path="/v1/text-requests/{id}/cancel",tag="Text requests",params(("id"=i64,Path)),security(("consumerBearer"=[])),responses((status=200,body=TextRequest),(status=409,description="Already resolved"),(status=401,description="Invalid key"),(status=403,description="Missing permission or Origin"),(status=503,description="Storage unavailable")))]
pub(super) async fn cancel<R: InboxRepository>(
    State(s): State<Arc<InboxService<R>>>,
    h: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<TextRequest>, ServiceError> {
    let c = super::authenticate(&s, &h).await?;
    Ok(Json(s.cancel_text(&c, id).await?))
}
