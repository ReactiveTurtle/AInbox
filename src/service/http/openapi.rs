use utoipa::{
    Modify, OpenApi,
    openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme},
};
use utoipa_swagger_ui::{Config, SwaggerUi};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "AInbox API",
        description = "Durable notifications, publisher-owned addressed choices and explicitly configured managed-session read-only native permission decisions. Choice replies are never permission grants. Native questions are not exposed by this HTTP API slice. Swagger execution is restricted to GET; Origin/CORS and consumer authentication are unchanged."
    ),
    paths(super::health, super::list, super::publish, super::mark_read,
        super::choices::publish, super::choices::list, super::choices::read,
        super::choices::reply, super::choices::resolve, super::choices::cancel,
        super::text_requests::publish, super::text_requests::list, super::text_requests::read,
        super::text_requests::reply, super::text_requests::resolve, super::text_requests::cancel,
        crate::service::completion_replies::describe,crate::service::completion_replies::reply,
        crate::service::native_permissions::list,crate::service::native_permissions::reply),
    modifiers(&ConsumerSecurity)
)]
struct ApiDoc;

#[derive(OpenApi)]
#[openapi(
    info(title="AInbox Core API", description="SQLite Inbox and open integration registration. No OpenCode or channel workers. The registration secret is returned once; provider URLs are stored, not called. Swagger execution is restricted to GET."),
    paths(super::health, super::list, super::publish, super::mark_read,
        super::choices::publish, super::choices::list, super::choices::read,
        super::choices::reply, super::choices::resolve, super::choices::cancel,
        super::text_requests::publish, super::text_requests::list, super::text_requests::read,
        super::text_requests::reply, super::text_requests::resolve, super::text_requests::cancel,
        super::integrations::register, super::integrations::current, super::integrations::revoke,
        super::integrations::event, super::consumers::list, super::consumers::mark_read),
    modifiers(&ConsumerSecurity, &InboxConsumerSecurity)
)]
struct CoreApiDoc;

struct ConsumerSecurity;

struct InboxConsumerSecurity;

impl Modify for InboxConsumerSecurity {
    fn modify(&self, document: &mut utoipa::openapi::OpenApi) {
        document.components.get_or_insert_with(Default::default).add_security_scheme(
            "inboxConsumerBearer",
            SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer)
                .bearer_format("AInbox inbox-consumer key")
                .description(Some("Separate consumer identity with explicitly granted inboxes. Not a publisher/integration token or an admin cookie. No public key/grant issuance in this slice."))
                .build()),
        );
    }
}

impl Modify for ConsumerSecurity {
    fn modify(&self, document: &mut utoipa::openapi::OpenApi) {
        document
            .components
            .get_or_insert_with(Default::default)
            .add_security_scheme(
                "consumerBearer",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("AInbox consumer key")
                        .description(Some("Consumer key, not the OpenCode password or Telegram bot token. Use a read-publish key for both roles. Keys are not issued by Swagger. Authorization is kept in page memory only."))
                        .build(),
                ),
            );
    }
}

pub(super) fn swagger_ui() -> SwaggerUi {
    swagger(ApiDoc::openapi())
}

pub(super) fn core_swagger_ui() -> SwaggerUi {
    swagger(CoreApiDoc::openapi())
}

fn swagger(document: utoipa::openapi::OpenApi) -> SwaggerUi {
    SwaggerUi::new("/swagger-ui")
        .url("/api-docs/openapi.json", document)
        .config(
            Config::from("/api-docs/openapi.json")
                .supported_submit_methods(["get"])
                .persist_authorization(false)
                .query_config_enabled(false)
                .with_credentials(false)
                .validator_url("none"),
        )
}
