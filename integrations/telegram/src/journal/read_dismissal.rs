//! Consumer read acknowledgement retires delivery, never the source interaction.
use super::storage;
use crate::Error;
use rusqlite::{Transaction, params};

pub(super) const SCHEMA: &str = "
ALTER TABLE items ADD COLUMN read_at_millis INTEGER CHECK(read_at_millis>0);
PRAGMA user_version=9;";

pub(super) fn observe(tx: &Transaction<'_>, id: i64, timestamp: i64) -> Result<(), Error> {
    tx.execute(
        "UPDATE items SET read_at_millis=COALESCE(read_at_millis,?2) WHERE id=?1",
        params![id, timestamp],
    )
    .map_err(storage)?;
    // Cancel only an unsubmitted local draft. Submitted/unknown actions still reconcile
    // through their original operation IDs; read does not undo an accepted action.
    tx.execute("UPDATE question_drafts SET allowed=0,outcome=CASE WHEN submitted=0 AND outcome IN('editing','pending') THEN 'rejected' ELSE outcome END WHERE entry_id=?1", [id]).map_err(storage)?;
    Ok(())
}
