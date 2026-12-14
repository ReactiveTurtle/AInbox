//! Explicitly configured, read-only OpenCode polling and durable reconciliation.

use std::{collections::HashSet, env, time::Duration};

use crate::{opencode::OpenCodeClient, postgres::PostgresInbox};

use super::{InboxService, ServiceError};

pub struct CompletionMonitor {
    repository: PostgresInbox,
    client: OpenCodeClient,
    publisher_key: String,
    sessions: Vec<String>,
}

impl CompletionMonitor {
    pub fn from_env(repository: PostgresInbox) -> Result<Option<Self>, ServiceError> {
        let origin = setting("AINBOX_OPENCODE_URL")?;
        let sessions = setting("AINBOX_OPENCODE_SESSIONS")?;
        let key = setting("AINBOX_OPENCODE_CONSUMER_KEY")?;
        if origin.is_none() && sessions.is_none() && key.is_none() {
            return Ok(None);
        }
        let (Some(origin), Some(sessions), Some(key)) = (origin, sessions, key) else {
            return Err(ServiceError::Invalid(
                "Configure AINBOX_OPENCODE_URL, AINBOX_OPENCODE_SESSIONS and AINBOX_OPENCODE_CONSUMER_KEY together",
            ));
        };
        Self::new(
            repository,
            &origin,
            setting("AINBOX_OPENCODE_PASSWORD")?.as_deref(),
            key,
            sessions.split(',').map(|id| id.trim().to_owned()).collect(),
        )
        .map(Some)
    }

    pub fn new(
        repository: PostgresInbox,
        origin: &str,
        password: Option<&str>,
        publisher_key: String,
        sessions: Vec<String>,
    ) -> Result<Self, ServiceError> {
        let mut seen = HashSet::new();
        if sessions.is_empty()
            || sessions.len() > 100
            || sessions.iter().any(|id| {
                id.len() <= 4
                    || id.len() > 128
                    || !id.starts_with("ses_")
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    || !seen.insert(id)
            })
        {
            return Err(ServiceError::Invalid(
                "Select 1-100 distinct explicit OpenCode session IDs",
            ));
        }
        let client = OpenCodeClient::new(origin, password)
            .map_err(|_| ServiceError::Invalid("Invalid OpenCode connection configuration"))?;
        Ok(Self {
            repository,
            client,
            publisher_key,
            sessions,
        })
    }

    /// Startup preflight establishes durable baselines before the server is ready.
    pub async fn validate_publisher(&self) -> Result<(), ServiceError> {
        let service = InboxService::new(self.repository.clone());
        let consumer = service.authenticate(&self.publisher_key).await?;
        if !consumer.can_publish {
            return Err(ServiceError::Forbidden);
        }
        Ok(())
    }

    pub async fn reconcile(&self) -> Result<(), ServiceError> {
        let service = InboxService::new(self.repository.clone());
        let consumer = service.authenticate(&self.publisher_key).await?;
        if !consumer.can_publish {
            return Err(ServiceError::Forbidden);
        }
        let mut failed = false;
        for session in &self.sessions {
            match self.client.observe_session(session).await {
                Ok(observation) => {
                    self.repository
                        .reconcile_completion(&consumer, self.client.origin(), &observation)
                        .await?
                }
                Err(_) => failed = true,
            }
        }
        if failed {
            Err(ServiceError::Unavailable)
        } else {
            Ok(())
        }
    }

    pub async fn run(self) {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut was_unavailable = false;
        loop {
            interval.tick().await;
            let unavailable = self.reconcile().await.is_err();
            if unavailable && !was_unavailable {
                crate::service_diagnostic!(
                    "AInbox: completion reconciliation paused for unavailable or changed source state; retrying without guessing"
                );
            } else if !unavailable && was_unavailable {
                crate::service_diagnostic!("AInbox: completion reconciliation resumed");
            }
            was_unavailable = unavailable;
        }
    }
}

fn setting(name: &str) -> Result<Option<String>, ServiceError> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(_) => Err(ServiceError::Invalid(
            "Completion configuration must be Unicode",
        )),
    }
}
