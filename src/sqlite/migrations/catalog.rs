//! Ordered immutable migration catalog, separate from history validation.
use super::Migration;

pub(super) const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 202611240001,
        description: "inbox",
        sql: include_str!("../../../migrations/sqlite/202611240001_inbox.sql"),
    },
    Migration {
        version: 202612080001,
        description: "inbox requests",
        sql: include_str!("../../../migrations/sqlite/202612080001_inbox_requests.sql"),
    },
    Migration {
        version: 202612110001,
        description: "integrations",
        sql: include_str!("../../../migrations/sqlite/202612110001_integrations.sql"),
    },
    Migration {
        version: 202612110002,
        description: "integration events",
        sql: include_str!("../../../migrations/sqlite/202612110002_integration_events.sql"),
    },
    Migration {
        version: 202612130001,
        description: "inbox clients",
        sql: include_str!("../../../migrations/sqlite/202612130001_inbox_clients.sql"),
    },
    Migration {
        version: 202612140001,
        description: "inbox client creations",
        sql: include_str!("../../../migrations/sqlite/202612140001_inbox_client_creations.sql"),
    },
    Migration {
        version: 202612160001,
        description: "integration notification policy",
        sql: include_str!(
            "../../../migrations/sqlite/202612160001_integration_notification_policy.sql"
        ),
    },
    Migration {
        version: 202612170001,
        description: "integration questions",
        sql: include_str!("../../../migrations/sqlite/202612170001_integration_questions.sql"),
    },
    Migration {
        version: 202612190001,
        description: "owner account",
        sql: include_str!("../../../migrations/sqlite/202612190001_owner_account.sql"),
    },
    Migration {
        version: 202612220001,
        description: "completion presentation",
        sql: include_str!("../../../migrations/sqlite/202612220001_completion_presentation.sql"),
    },
    Migration {
        version: 202612220002,
        description: "consumer actions",
        sql: include_str!("../../../migrations/sqlite/202612220002_consumer_actions.sql"),
    },
    Migration {
        version: 202612230001,
        description: "completion policy",
        sql: include_str!("../../../migrations/sqlite/202612230001_completion_policy.sql"),
    },
    Migration {
        version: 202612240001,
        description: "project context",
        sql: include_str!("../../../migrations/sqlite/202612240001_project_context.sql"),
    },
];
