//! Explicit read-only native permissions for a configured trusted consumer, not model authority.
use crate::{
    opencode::OpenCodeClient,
    postgres::PostgresInbox,
    service::{InboxService, ServiceError},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PermissionView {
    pub id: i64,
    pub request_id: String,
    pub session_id: String,
    pub action: String,
    pub resources: Vec<String>,
    pub reason: Option<String>,
    pub state: String,
    pub decision: Option<String>,
    pub telegram_delivered: bool,
    pub parameters: std::collections::BTreeMap<String, String>,
    pub can_reconcile: bool,
}
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PermissionDecision {
    pub decision: String,
}
pub struct NativePermissions {
    repository: PostgresInbox,
    service: InboxService<PostgresInbox>,
    native: Option<OpenCodeClient>,
    allowed_consumer: Option<String>,
}
pub fn read_only(action: &str) -> bool {
    matches!(action, "read" | "glob" | "grep" | "external_directory")
}
impl NativePermissions {
    pub fn new(repository: PostgresInbox, native: Option<OpenCodeClient>) -> Self {
        Self {
            service: InboxService::new(repository.clone()),
            repository,
            native,
            allowed_consumer: None,
        }
    }
    pub fn allow_consumer(mut self, consumer: String) -> Self {
        self.allowed_consumer = Some(consumer);
        self
    }
    pub fn routes(self) -> Router {
        Router::new()
            .route("/v1/native/sessions/{session}/permissions", get(list))
            .route(
                "/v1/native/sessions/{session}/permissions/{id}/reply",
                post(reply),
            )
            .layer(axum::extract::DefaultBodyLimit::max(4096))
            .layer(axum::middleware::map_response(super::http::no_store))
            .with_state(Arc::new(self))
    }
    async fn authorize(&self, headers: &HeaderMap) -> Result<(), ServiceError> {
        let c = super::http::authenticate(&self.service, headers).await?;
        if !c.can_read
            || !c.can_publish
            || c.inbox != "personal"
            || self.allowed_consumer.as_deref() != Some(c.name.as_str())
        {
            return Err(ServiceError::Forbidden);
        }
        Ok(())
    }
    async fn refresh(&self, session: &str) -> Result<&OpenCodeClient, ServiceError> {
        let native = self.native.as_ref().ok_or(ServiceError::Unavailable)?;
        // Provenance controls completion routing, not permission availability.
        // The configured consumer explicitly selects one session; the adapter checks
        // its native identity and every pending request's session ID. No metadata is changed.
        let requests = addressed_requests(native, session).await?;
        self.repository
            .sync_questions(native.origin(), &[session.to_owned()], &requests)
            .await?;
        Ok(native)
    }
}
async fn addressed_requests(
    native: &OpenCodeClient,
    session: &str,
) -> Result<Vec<serde_json::Value>, ServiceError> {
    let (sessions, requests) = native
        .interactions(&[session.to_owned()])
        .await
        .map_err(|_| ServiceError::Unavailable)?;
    if sessions != [session.to_owned()] {
        return Err(ServiceError::Unavailable);
    }
    Ok(requests)
}
#[utoipa::path(get,path="/v1/native/sessions/{session}/permissions",tag="Native permissions",operation_id="listNativePermissions",params(("session"=String,Path)),security(("consumerBearer"=[])),responses((status=200,body=Vec<PermissionView>),(status=401,description="Invalid or revoked consumer key"),(status=403,description="Consumer not configured for native permissions"),(status=503,description="Native reconciliation or storage unavailable")))]
pub async fn list(
    State(s): State<Arc<NativePermissions>>,
    headers: HeaderMap,
    Path(session): Path<String>,
) -> Result<Json<Vec<PermissionView>>, ServiceError> {
    s.authorize(&headers).await?;
    let native = s.refresh(&session).await?;
    Ok(Json(
        s.repository
            .native_permissions(native.origin(), &session)
            .await?
            .into_iter()
            .filter(|p| read_only(&p.action))
            .collect(),
    ))
}
#[utoipa::path(post,path="/v1/native/sessions/{session}/permissions/{id}/reply",tag="Native permissions",operation_id="replyNativePermission",params(("session"=String,Path),("id"=i64,Path)),request_body=PermissionDecision,security(("consumerBearer"=[])),responses((status=200,body=PermissionView),(status=401,description="Invalid or revoked consumer key"),(status=403,description="Consumer/action forbidden"),(status=404,description="No addressed request"),(status=409,description="Stale, conflicting or uncertain prior decision"),(status=503,description="Dispatch not confirmed; no automatic retry")))]
pub async fn reply(
    State(s): State<Arc<NativePermissions>>,
    headers: HeaderMap,
    Path((session, id)): Path<(String, i64)>,
    Json(decision): Json<PermissionDecision>,
) -> Result<Json<PermissionView>, ServiceError> {
    s.authorize(&headers).await?;
    if !matches!(decision.decision.as_str(), "once" | "reject" | "reconcile") {
        return Err(ServiceError::Invalid(
            "Choose once or reject; permanent grants are not provided by this API.",
        ));
    }
    let native = s.refresh(&session).await?;
    let saved = s
        .repository
        .native_permission(native.origin(), &session, id)
        .await?;
    if !read_only(&saved.action) {
        return Err(ServiceError::Forbidden);
    }
    if saved.state == "sent"
        && (decision.decision == "reconcile"
            || saved.decision.as_deref() == Some(decision.decision.as_str()))
    {
        return Ok(Json(saved));
    }
    let original = if decision.decision == "reconcile" {
        if !saved.can_reconcile {
            return Err(ServiceError::ChoiceConflict);
        }
        saved
            .decision
            .as_deref()
            .ok_or(ServiceError::ChoiceConflict)?
    } else {
        decision.decision.as_str()
    };
    let claimed = if decision.decision == "reconcile" {
        s.repository.retry_native_permission(id, original).await?
    } else {
        saved.state == "pending"
            && s.repository
                .claim_native_permission(id, original, "consumerApi")
                .await?
    };
    if !claimed {
        return Err(ServiceError::ChoiceConflict);
    }
    // Native owns the final pending-ID/CAS check. A competing UI cannot create a new grant.
    let result = native
        .answer(
            &session,
            "permission",
            &saved.request_id,
            serde_json::json!({"decision":original}),
        )
        .await;
    s.repository
        .finish_native_permission(id, result.is_ok())
        .await?;
    if result.is_err() {
        return Err(ServiceError::Unavailable);
    }
    Ok(Json(
        s.repository
            .native_permission(native.origin(), &session, id)
            .await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Path, http::StatusCode};
    use serde_json::json;

    #[tokio::test]
    async fn addressed_permissions_do_not_depend_on_creator_or_parent() {
        let app = Router::new()
            .route("/api/info", get(|| async { Json(json!({"version":"2.2.7"})) }))
            .route("/api/session/{session}", get(|Path(id): Path<String>| async move {
                let metadata = match id.as_str() {
                    "ses_todograph" => json!({"ainbox":{"createdBy":"todograph"}}),
                    "ses_external" => json!({"ainbox":{"createdBy":"other"}}),
                    _ => json!({}),
                };
                Json(json!({"data":{"id":id,"parentID":"ses_parent","metadata":metadata}}))
            }))
            .route("/api/session/{session}/form", get(|| async { Json(json!({"data":[]})) }))
            .route("/api/session/{session}/permission", get(|Path(id): Path<String>| async move {
                Json(json!({"data":[{"id":"per_fixture","sessionID":id,"action":"read","resources":["reference.txt"]}]}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let native = OpenCodeClient::new(&origin, None).unwrap();
        for id in ["ses_todograph", "ses_external", "ses_without_metadata"] {
            let requests = addressed_requests(&native, id).await.unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0]["sessionID"], id);
            assert_eq!(requests[0]["kind"], "permission");
        }
        server.abort();
    }

    #[tokio::test]
    async fn missing_or_cross_session_pending_is_not_an_empty_success() {
        let app = Router::new()
            .route("/api/info", get(|| async { Json(json!({"version":"2.2.7"})) }))
            .route("/api/session/{session}", get(|Path(id): Path<String>| async move {
                if id == "ses_missing" { return (StatusCode::NOT_FOUND, Json(json!({}))); }
                (StatusCode::OK, Json(json!({"data":{"id":id}})))
            }))
            .route("/api/session/{session}/form", get(|| async { Json(json!({"data":[]})) }))
            .route("/api/session/{session}/permission", get(|| async {
                Json(json!({"data":[{"id":"per_fixture","sessionID":"ses_other","action":"read","resources":[]}]}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let native = OpenCodeClient::new(&origin, None).unwrap();
        assert!(addressed_requests(&native, "ses_missing").await.is_err());
        assert!(addressed_requests(&native, "ses_external").await.is_err());
        server.abort();
    }
}
