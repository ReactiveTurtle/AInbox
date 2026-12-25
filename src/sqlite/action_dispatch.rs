use super::{SqliteInbox, unavailable};
use crate::{
    consumers::actions::ConsumerActionDraft,
    integrations::events::SourceReference,
    service::{ServiceError, admin::now},
};
use ainbox_application::dispatch::{ActionDispatchRepository, DispatchJob, DispatchUnavailable};
use ainbox_domain::consumers::actions::ActionState;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

const JOB: &str = "SELECT o.rowid AS ordinal,a.dispatch_id,a.payload,i.external_id,i.source_ref,p.api_base_url,c.route_key,c.credential_ref,c.key_hash FROM consumer_action_outbox o JOIN consumer_actions a ON a.dispatch_id=o.dispatch_id JOIN integration_items i ON i.notification_id=a.notification_id JOIN integrations p ON p.consumer_id=i.publisher_id JOIN consumers source ON source.id=p.consumer_id JOIN producer_action_connections c ON c.publisher_id=p.consumer_id WHERE source.revoked_at_millis IS NULL AND c.disabled_at_millis IS NULL AND ";
fn job(connection: &Connection, after: Option<i64>) -> Result<Option<DispatchJob>, ServiceError> {
    let tail = if after.is_some() {
        "a.state IN('dispatching','unknown') AND o.started_at_millis IS NOT NULL AND o.rowid>?1 ORDER BY o.rowid LIMIT 1"
    } else {
        "a.state='pending' AND o.started_at_millis IS NULL ORDER BY o.rowid LIMIT 1"
    };
    let sql = format!("{JOB}{tail}");
    let decode = |row: &rusqlite::Row<'_>| -> rusqlite::Result<DispatchJob> {
        let payload: String = row.get("payload")?;
        let source: String = row.get("source_ref")?;
        let parse_error = |error| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        };
        let action: ConsumerActionDraft = serde_json::from_str(&payload).map_err(parse_error)?;
        let source_ref: SourceReference = serde_json::from_str(&source).map_err(parse_error)?;
        Ok(DispatchJob {
            ordinal: row.get("ordinal")?,
            dispatch_id: row.get("dispatch_id")?,
            base_url: row.get("api_base_url")?,
            route_key: row.get("route_key")?,
            credential_ref: row.get("credential_ref")?,
            key_hash: row.get("key_hash")?,
            external_id: row.get("external_id")?,
            source_ref: source_ref.into(),
            action: action.into(),
        })
    };
    if let Some(after) = after {
        connection.query_row(&sql, [after], decode)
    } else {
        connection.query_row(&sql, [], decode)
    }
    .optional()
    .map_err(unavailable)
}

impl ActionDispatchRepository for SqliteInbox {
    async fn recover_action_dispatch(&self) -> Result<(), DispatchUnavailable> {
        self.call(|connection|{connection.execute("UPDATE consumer_actions SET state='unknown',reason='outcomeUnknown' WHERE state='dispatching'",[]).map_err(unavailable)?;Ok(())}).await.map_err(|_| DispatchUnavailable)
    }
    async fn pending_action_job(&self) -> Result<Option<DispatchJob>, DispatchUnavailable> {
        self.call(|connection| job(connection, None))
            .await
            .map_err(|_| DispatchUnavailable)
    }
    async fn started_action_job(
        &self,
        after: i64,
    ) -> Result<Option<DispatchJob>, DispatchUnavailable> {
        self.call(move |connection| job(connection, Some(after)))
            .await
            .map_err(|_| DispatchUnavailable)
    }
    async fn begin_action_dispatch(&self, job: &DispatchJob) -> Result<bool, DispatchUnavailable> {
        let dispatch = job.dispatch_id.clone();
        let reference = job.credential_ref.clone();
        let hash = job.key_hash.clone();
        let route = job.route_key.clone();
        let base = job.base_url.clone();
        self.call(move|connection|{
            let tx=connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let allowed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM consumer_actions a JOIN consumer_action_outbox o ON o.dispatch_id=a.dispatch_id JOIN notifications n ON n.id=a.notification_id JOIN integration_items i ON i.notification_id=n.id JOIN consumers source ON source.id=n.publisher_id JOIN integrations p ON p.consumer_id=source.id JOIN producer_action_connections c ON c.publisher_id=source.id JOIN inbox_client_grants g ON g.client_id=a.client_id AND g.inbox=source.inbox JOIN inbox_clients client ON client.id=a.client_id WHERE a.dispatch_id=?1 AND a.state='pending' AND o.started_at_millis IS NULL AND n.superseded_at_millis IS NULL AND source.revoked_at_millis IS NULL AND client.revoked_at_millis IS NULL AND c.disabled_at_millis IS NULL AND c.credential_ref=?2 AND c.key_hash=?3 AND c.route_key=?4 AND p.api_base_url=?5 AND ((json_extract(a.payload,'$.type')='newTask' AND i.completion=1 AND g.can_create_task=1) OR (json_extract(a.payload,'$.type')='answerQuestion' AND i.question IS NOT NULL AND g.can_answer_questions=1)))",params![dispatch,reference,hash,route,base],|row|row.get(0)).map_err(unavailable)?;
            if !allowed{
                tx.execute("UPDATE consumer_actions SET state='rejected',reason='dispatchNoLongerAllowed' WHERE dispatch_id=?1 AND state='pending'",[&dispatch]).map_err(unavailable)?;
                tx.execute("DELETE FROM consumer_action_outbox WHERE dispatch_id=?1 AND started_at_millis IS NULL AND EXISTS(SELECT 1 FROM consumer_actions a WHERE a.dispatch_id=?1 AND a.state='rejected')",[&dispatch]).map_err(unavailable)?;
                tx.commit().map_err(unavailable)?;return Ok(false);
            }
            tx.execute("UPDATE consumer_actions SET state='dispatching',reason=NULL WHERE dispatch_id=?1",[&dispatch]).map_err(unavailable)?;
            tx.execute("UPDATE consumer_action_outbox SET started_at_millis=?2 WHERE dispatch_id=?1",params![dispatch,now()]).map_err(unavailable)?;
            tx.commit().map_err(unavailable)?;Ok(true)
        }).await.map_err(|_| DispatchUnavailable)
    }
    async fn reject_pending_action(&self, dispatch_id: &str) -> Result<(), DispatchUnavailable> {
        let dispatch = dispatch_id.to_owned();
        self.call(move|connection|{
            let tx=connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            tx.execute("UPDATE consumer_actions SET state='rejected',reason='callbackUnavailable' WHERE dispatch_id=?1 AND state='pending'",[&dispatch]).map_err(unavailable)?;
            tx.execute("DELETE FROM consumer_action_outbox WHERE dispatch_id=?1 AND started_at_millis IS NULL AND EXISTS(SELECT 1 FROM consumer_actions a WHERE a.dispatch_id=?1 AND a.state='rejected')",[&dispatch]).map_err(unavailable)?;
            tx.commit().map_err(unavailable)
        }).await.map_err(|_| DispatchUnavailable)
    }
    async fn finish_action_dispatch(
        &self,
        dispatch_id: &str,
        state: ActionState,
    ) -> Result<(), DispatchUnavailable> {
        let dispatch = dispatch_id.to_owned();
        self.call(move|connection|{
            let tx=connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            let previous=tx.query_row("SELECT notification_id,json_extract(payload,'$.type') FROM consumer_actions WHERE dispatch_id=?1 AND state IN('dispatching','unknown')",[&dispatch],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?))).optional().map_err(unavailable)?;
            if let Some((id,kind))=previous{
                let (saved,reason)=match state{
                    ActionState::Pending|ActionState::Dispatching=>("dispatching",None),ActionState::Accepted=>("accepted",None),
                    ActionState::Stale=>("stale",Some("sourceClosed")),ActionState::Rejected=>("rejected",Some("sourceRejected")),ActionState::Unknown=>("unknown",Some("outcomeUnknown")),
                };
                tx.execute("UPDATE consumer_actions SET state=?2,reason=?3 WHERE dispatch_id=?1",params![dispatch,saved,reason]).map_err(unavailable)?;
                if matches!(state,ActionState::Accepted|ActionState::Stale){
                    let reason=if state==ActionState::Stale{"sourceClosed"}else if kind=="newTask"{"sourceContinued"}else{"answeredElsewhere"};
                    super::events::retire_after_action(&tx,id,reason)?;
                }
                if matches!(state,ActionState::Accepted|ActionState::Stale|ActionState::Rejected){tx.execute("DELETE FROM consumer_action_outbox WHERE dispatch_id=?1",[&dispatch]).map_err(unavailable)?;}
            }
            tx.commit().map_err(unavailable)
        }).await.map_err(|_| DispatchUnavailable)
    }
}
