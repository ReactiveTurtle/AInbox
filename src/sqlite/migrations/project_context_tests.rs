use super::*;

fn previous_database() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    db.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    db.execute_batch(HISTORY).unwrap();
    for migration in &MIGRATIONS[..MIGRATIONS.len() - 1] {
        db.execute_batch(migration.sql).unwrap();
        db.execute("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time,installed_on) VALUES(?1,?2,1,?3,123,'original')",
            params![migration.version,migration.description,checksum(migration.sql)]).unwrap();
    }
    db.execute_batch("INSERT INTO consumers(id,name,inbox,key_hash,can_read,can_publish) VALUES(1,'Old source','original',zeroblob(32),1,1);
        INSERT INTO integrations(consumer_id,api_base_url,created_at_millis) VALUES(1,'http://127.0.0.1:1/provider/',1);
        INSERT INTO notifications(id,publisher_id,external_id,title,message,created_at_millis,read_at_millis) VALUES(7,1,'old','Original title','Exact text',123,456);
        INSERT INTO integration_items(publisher_id,external_id,notification_id,source_ref,created_at_millis,session_title) VALUES(1,'old',7,'{\"projectId\":\"old_project\",\"sessionId\":\"ses_old\"}',123,'Old session');").unwrap();
    db
}
fn old_history(db: &Connection) -> Vec<(i64, String, Vec<u8>, i64)> {
    db.prepare("SELECT version,installed_on,checksum,execution_time FROM _sqlx_migrations WHERE version<202612240001 ORDER BY version").unwrap()
        .query_map([],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).unwrap().collect::<Result<_,_>>().unwrap()
}

#[test]
fn project_context_migration_is_additive_preserves_history_and_never_enriches_old_items() {
    let mut db = previous_database();
    let history = old_history(&db);
    prepare(&mut db).unwrap();
    assert_eq!(old_history(&db), history);
    assert_eq!(
        db.query_row("SELECT count(*) FROM _sqlx_migrations", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        MIGRATIONS.len() as i64
    );
    assert_eq!(db.query_row("SELECT project_context,source_ref,session_title FROM integration_items WHERE notification_id=7",[],
        |row|Ok((row.get::<_,Option<String>>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?))).unwrap(),
        (None,"{\"projectId\":\"old_project\",\"sessionId\":\"ses_old\"}".into(),"Old session".into()));
    assert_eq!(
        db.query_row(
            "SELECT message,read_at_millis FROM notifications WHERE id=7",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        )
        .unwrap(),
        ("Exact text".into(), 456)
    );
    for invalid in ["not-json", "[]", "1", "null"] {
        assert!(
            db.execute(
                "UPDATE integration_items SET project_context=?1 WHERE notification_id=7",
                [invalid]
            )
            .is_err()
        );
    }
    prepare(&mut db).unwrap();
    assert_eq!(old_history(&db), history);
}

#[test]
fn failed_project_context_history_commit_rolls_back_column_without_touching_old_rows() {
    let mut db = previous_database();
    let history = old_history(&db);
    db.execute_batch("CREATE TRIGGER reject_project_history BEFORE INSERT ON _sqlx_migrations BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert_eq!(prepare(&mut db), Err(MigrationError::Database));
    assert_eq!(old_history(&db), history);
    assert_eq!(db.query_row("SELECT count(*) FROM pragma_table_info('integration_items') WHERE name='project_context'",[],|row|row.get::<_,i64>(0)).unwrap(),0);
    db.execute_batch("DROP TRIGGER reject_project_history")
        .unwrap();
    prepare(&mut db).unwrap();
    assert_eq!(old_history(&db), history);
}
