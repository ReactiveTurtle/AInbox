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
        super::text_requests::reply, super::text_requests::resolve, super::text_requests::cancel),
    modifiers(&ConsumerSecurity)
)]
struct ApiDoc;

#[cfg(feature = "legacy-postgres")]
#[derive(OpenApi)]
#[openapi(paths(
    crate::service::completion_replies::describe,
    crate::service::completion_replies::reply,
    crate::service::native_permissions::list,
    crate::service::native_permissions::reply
))]
struct LegacyApiDoc;

#[derive(OpenApi)]
#[openapi(
    info(title="AInbox Core API", description="SQLite Inbox with separate Producer and Consumer registration/self-management. Consumer registration issues a live key without inbox grants; only owner operations assign grants. No OpenCode session collectors or channel workers. Durable separately authorized actions can call enrolled loopback Producer endpoints. Secrets are returned once and never through GET. Old integration/consumer paths remain compatible aliases. Swagger execution is restricted to GET."),
    paths(super::health, super::list, super::publish, super::mark_read,
        super::choices::publish, super::choices::list, super::choices::read,
        super::choices::reply, super::choices::resolve, super::choices::cancel,
        super::text_requests::publish, super::text_requests::list, super::text_requests::read,
        super::text_requests::reply, super::text_requests::resolve, super::text_requests::cancel,
        super::integrations::register, super::integrations::current, super::integrations::revoke,
        super::integrations::event, super::integrations::completion_policy, super::consumers::register, super::consumers::current,
        super::consumers::revoke, super::consumers::list, super::consumers::mark_read,
        super::consumers::action, super::consumers::action_status),
    modifiers(&ConsumerSecurity, &InboxConsumerSecurity, &ProducerSecurity)
)]
struct CoreApiDoc;

struct ConsumerSecurity;

struct InboxConsumerSecurity;

struct ProducerSecurity;

impl Modify for ProducerSecurity {
    fn modify(&self, document: &mut utoipa::openapi::OpenApi) {
        document.components.get_or_insert_with(Default::default).add_security_scheme(
            "producerBearer",
            SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer)
                .bearer_format("AInbox Producer key")
                .description(Some("Producer identity: own publication, lifecycle and self-management only. Not a Consumer key or owner cookie."))
                .build()),
        );
    }
}

impl Modify for InboxConsumerSecurity {
    fn modify(&self, document: &mut utoipa::openapi::OpenApi) {
        document.components.get_or_insert_with(Default::default).add_security_scheme(
            "inboxConsumerBearer",
            SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer)
                .bearer_format("AInbox inbox-consumer key")
                .description(Some("Separate Consumer identity with explicitly granted inboxes. Self-registration issues a live key with no inbox grants; granting access remains owner-only. Not a Producer token or an admin cookie."))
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
                        .description(Some("Historical publisher API credential, not an Inbox Consumer key, OpenCode password or Telegram bot token. Read/publish flags do not combine the Producer and Consumer integration roles. Authorization is kept in page memory only."))
                        .build(),
                ),
            );
    }
}

pub(super) fn swagger_ui() -> SwaggerUi {
    #[cfg(feature = "legacy-postgres")]
    {
        let mut document = ApiDoc::openapi();
        document.merge(LegacyApiDoc::openapi());
        swagger(document)
    }
    #[cfg(not(feature = "legacy-postgres"))]
    swagger(ApiDoc::openapi())
}

pub(super) fn core_swagger_ui() -> SwaggerUi {
    let mut document = CoreApiDoc::openapi();
    document.merge(crate::service::producer_actions::ProducerActionApiDoc::openapi());
    // Both paths use the same handlers. Copy their contract rather than maintain two drifting schemas.
    for (old, canonical, prefix, producer) in [
        (
            "/v1/integrations",
            "/v1/producers",
            "producerRegistration",
            true,
        ),
        (
            "/v1/integrations/current",
            "/v1/producers/current",
            "producerCurrent",
            true,
        ),
        (
            "/v1/integrations/current/events",
            "/v1/producers/current/events",
            "producerEvents",
            true,
        ),
        (
            "/v1/consumer/inbox",
            "/v1/consumers/inbox",
            "consumerInbox",
            false,
        ),
        (
            "/v1/consumer/inbox/{id}/read",
            "/v1/consumers/inbox/{id}/read",
            "consumerRead",
            false,
        ),
    ] {
        let mut path = document
            .paths
            .paths
            .get(old)
            .expect("Documented compatibility path")
            .clone();
        for (method, operation) in [
            ("Get", &mut path.get),
            ("Post", &mut path.post),
            ("Put", &mut path.put),
            ("Delete", &mut path.delete),
        ] {
            if let Some(operation) = operation {
                operation.operation_id = Some(format!("{prefix}{method}"));
                if producer {
                    operation.tags = Some(vec!["Producers".into()]);
                    if operation.security.is_some() {
                        operation.security =
                            Some(vec![utoipa::openapi::security::SecurityRequirement::new(
                                "producerBearer",
                                Vec::<String>::new(),
                            )]);
                    }
                }
            }
        }
        document.paths.paths.insert(canonical.into(), path);
    }
    swagger(document)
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
