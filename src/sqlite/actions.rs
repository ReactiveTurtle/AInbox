use super::{
    SqliteInbox,
    consumers::{active_client, entries},
    unavailable,
};
use crate::{
    consumers::{
        ConsumerItemState, InboxClient,
        actions::{
            ActionKind, ActionReceipt, ConsumerActionDraft, PublishedAction, validate_answer,
        },
    },
    inbox::Consumer,
    integrations::actions::ProducerActionConnection,
    service::{ServiceError, admin::now, generate_token},
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

pub(super) fn cancel_ungranted(connection: &Connection, client: i64) -> Result<(), ServiceError> {
    connection.execute("UPDATE consumer_actions AS a SET state='rejected',reason='accessRevoked' WHERE client_id=?1 AND state='pending' AND NOT EXISTS(SELECT 1 FROM inbox_clients c JOIN inbox_client_grants g ON g.client_id=c.id JOIN consumers p ON p.inbox=g.inbox JOIN notifications n ON n.publisher_id=p.id WHERE c.id=a.client_id AND c.revoked_at_millis IS NULL AND n.id=a.notification_id AND ((json_extract(a.payload,'$.type')='newTask' AND g.can_create_task=1) OR (json_extract(a.payload,'$.type')='answerQuestion' AND g.can_answer_questions=1)))", [client]).map_err(unavailable)?;
    discard_cancelled_jobs(connection)
}

pub(super) fn cancel_for_entry(
    connection: &Connection,
    id: i64,
    reason: &str,
) -> Result<(), ServiceError> {
    connection.execute("UPDATE consumer_actions SET state='stale',reason=?2 WHERE notification_id=?1 AND state='pending'", params![id,reason]).map_err(unavailable)?;
    discard_cancelled_jobs(connection)
}

pub(super) fn cancel_for_publisher(
    connection: &Connection,
    publisher: i64,
) -> Result<(), ServiceError> {
    connection.execute("UPDATE consumer_actions SET state='rejected',reason='producerRevoked' WHERE state='pending' AND notification_id IN(SELECT id FROM notifications WHERE publisher_id=?1)", [publisher]).map_err(unavailable)?;
    connection.execute("UPDATE producer_action_connections SET disabled_at_millis=COALESCE(disabled_at_millis,?2) WHERE publisher_id=?1", params![publisher,now()]).map_err(unavailable)?;
    discard_cancelled_jobs(connection)
}

fn discard_cancelled_jobs(connection: &Connection) -> Result<(), ServiceError> {
    connection.execute("DELETE FROM consumer_action_outbox WHERE started_at_millis IS NULL AND dispatch_id IN(SELECT dispatch_id FROM consumer_actions WHERE state IN('stale','rejected'))", []).map_err(unavailable)?;
    Ok(())
}

fn receipt(row: &Row<'_>) -> rusqlite::Result<ActionReceipt> {
    let state: String = row.get("state")?;
    let state = serde_json::from_value(serde_json::Value::String(state)).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            row.as_ref().column_index("state").unwrap_or(0),
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })?;
    Ok(ActionReceipt {
        operation_id: row.get("operation_id")?,
        state,
        reason: row.get("reason")?,
    })
}

fn active_producer(connection: &Connection, consumer: &Consumer) -> Result<(), ServiceError> {
    let active: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM consumers c JOIN integrations i ON i.consumer_id=c.id WHERE c.id=?1 AND c.inbox=?2 AND c.revoked_at_millis IS NULL AND c.can_read=1 AND c.can_publish=1)", params![consumer.id,consumer.inbox], |row| row.get(0)).map_err(unavailable)?;
    if active {
        Ok(())
    } else {
        Err(ServiceError::Forbidden)
    }
}

fn read_connection(
    connection: &Connection,
    publisher: i64,
) -> Result<Option<ProducerActionConnection>, ServiceError> {
    connection.query_row("SELECT route_key,credential_ref,key_hash,disabled_at_millis FROM producer_action_connections WHERE publisher_id=?1", [publisher], |row| Ok(ProducerActionConnection {
        route_key:row.get(0)?,credential_ref:row.get(1)?,key_hash:row.get(2)?,disabled:row.get::<_,Option<i64>>(3)?.is_some(),
    })).optional().map_err(unavailable)
}

impl SqliteInbox {
    pub(super) async fn read_producer_action_connection(
        &self,
        consumer: &Consumer,
    ) -> Result<Option<ProducerActionConnection>, ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection.transaction().map_err(unavailable)?;
            active_producer(&tx, &consumer)?;
            let result = read_connection(&tx, consumer.id)?;
            tx.commit().map_err(unavailable)?;
            Ok(result)
        })
        .await
    }

    pub(super) async fn save_producer_action_connection(
        &self,
        consumer: &Consumer,
        binding: ProducerActionConnection,
    ) -> Result<(), ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            active_producer(&tx,&consumer)?;
            if let Some(saved) = read_connection(&tx,consumer.id)? {
                if saved.disabled || saved.route_key != binding.route_key || saved.key_hash != binding.key_hash || saved.credential_ref != binding.credential_ref {
                    return Err(ServiceError::Conflict);
                }
            } else {
                if binding.disabled { return Err(ServiceError::Invalid("New callback connection cannot be disabled")); }
                tx.execute("INSERT INTO producer_action_connections(publisher_id,route_key,credential_ref,key_hash) VALUES(?1,?2,?3,?4)",params![consumer.id,binding.route_key,binding.credential_ref,binding.key_hash]).map_err(unavailable)?;
            }
            tx.commit().map_err(unavailable)
        }).await
    }

    pub(super) async fn disable_action_connection(
        &self,
        consumer: &Consumer,
    ) -> Result<(), ServiceError> {
        let consumer = consumer.clone();
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            active_producer(&tx,&consumer)?;
            tx.execute("UPDATE producer_action_connections SET disabled_at_millis=COALESCE(disabled_at_millis,?2) WHERE publisher_id=?1",params![consumer.id,now()]).map_err(unavailable)?;
            tx.execute("UPDATE consumer_actions SET state='rejected',reason='callbackDisabled' WHERE state='pending' AND notification_id IN(SELECT id FROM notifications WHERE publisher_id=?1)",[consumer.id]).map_err(unavailable)?;
            discard_cancelled_jobs(&tx)?;
            tx.commit().map_err(unavailable)
        }).await
    }
    pub(super) async fn admit_consumer_action(
        &self,
        client: &InboxClient,
        id: i64,
        draft: ConsumerActionDraft,
    ) -> Result<PublishedAction, ServiceError> {
        draft.validate().map_err(ServiceError::Invalid)?;
        let client = client.id;
        self.call(move |connection| {
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(unavailable)?;
            active_client(&tx, client)?;
            let current = entries(&tx, client, 0, 1, true, Some(id))?.pop().ok_or(ServiceError::NotFound)?;
            // Read permission and action permission are independent and are rechecked
            // before returning even an already-admitted repeat.
            let (can_task, can_answer): (bool,bool) = tx.query_row("SELECT g.can_create_task,g.can_answer_questions FROM inbox_client_grants g JOIN consumers p ON p.inbox=g.inbox JOIN notifications n ON n.publisher_id=p.id WHERE g.client_id=?1 AND n.id=?2", params![client,id], |row| Ok((row.get(0)?,row.get(1)?))).map_err(unavailable)?;
            let kind = draft.kind();
            if !match kind { ActionKind::NewTask => can_task, ActionKind::AnswerQuestion => can_answer } { return Err(ServiceError::Forbidden); }
            let payload = serde_json::to_string(&draft).map_err(|_| ServiceError::Unavailable)?;
            let previous = tx.query_row("SELECT notification_id,payload FROM consumer_actions WHERE client_id=?1 AND operation_id=?2", params![client,draft.operation_id()], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?))).optional().map_err(unavailable)?;
            if let Some((previous_id, previous_payload)) = previous {
                if previous_id != id || previous_payload != payload { return Err(ServiceError::Conflict); }
                let result = tx.query_row("SELECT operation_id,state,reason FROM consumer_actions WHERE client_id=?1 AND operation_id=?2", params![client,draft.operation_id()], receipt).map_err(unavailable)?;
                tx.commit().map_err(unavailable)?;
                return Ok(PublishedAction { created: false, receipt: result });
            }
            if current.state != ConsumerItemState::Active || !current.available_actions.contains(&kind) {
                return Err(ServiceError::Conflict);
            }
            if let ConsumerActionDraft::AnswerQuestion { answer, .. } = &draft {
                validate_answer(current.question.as_ref().ok_or(ServiceError::Conflict)?, answer).map_err(ServiceError::Invalid)?;
            }
            let dispatch_id = generate_token()?.replacen("ainbox_", "dispatch_", 1);
            let timestamp = now();
            tx.execute("INSERT INTO consumer_actions(client_id,operation_id,notification_id,dispatch_id,payload,state,created_at_millis) VALUES(?1,?2,?3,?4,?5,'pending',?6)", params![client,draft.operation_id(),id,dispatch_id,payload,timestamp]).map_err(unavailable)?;
            tx.execute("INSERT INTO consumer_action_outbox(dispatch_id,created_at_millis) VALUES(?1,?2)", params![dispatch_id,timestamp]).map_err(unavailable)?;
            let result = tx.query_row("SELECT operation_id,state,reason FROM consumer_actions WHERE client_id=?1 AND operation_id=?2", params![client,draft.operation_id()], receipt).map_err(unavailable)?;
            tx.commit().map_err(unavailable)?;
            Ok(PublishedAction { created: true, receipt: result })
        }).await
    }

    pub(super) async fn read_consumer_action(
        &self,
        client: &InboxClient,
        id: i64,
        operation_id: &str,
    ) -> Result<ActionReceipt, ServiceError> {
        let client = client.id;
        let operation_id = operation_id.to_owned();
        self.call(move |connection| {
            let tx = connection.transaction().map_err(unavailable)?;
            active_client(&tx, client)?;
            if entries(&tx, client, 0, 1, true, Some(id))?.is_empty() { return Err(ServiceError::NotFound); }
            let result = tx.query_row("SELECT operation_id,state,reason FROM consumer_actions WHERE client_id=?1 AND operation_id=?2 AND notification_id=?3", params![client,operation_id,id], receipt).optional().map_err(unavailable)?.ok_or(ServiceError::NotFound)?;
            tx.commit().map_err(unavailable)?;
            Ok(result)
        }).await
    }
}
