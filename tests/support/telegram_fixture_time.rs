//! Shared fixture-only pacing control; never points to a working adapter.
use super::Fixture;
pub(super) fn expire_fixture_deadlines(f: &Fixture) {
    let db = rusqlite::Connection::open(&f.path).unwrap();
    db.execute(
        "UPDATE adapter SET bot_not_before_millis=0,send_not_before_millis=0",
        [],
    )
    .unwrap();
}
