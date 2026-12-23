use rusqlite::{ErrorCode, OptionalExtension, params};

use crate::service::{
    ServiceError,
    owner_accounts::{OwnerAccount, OwnerAccountRepository},
};

use super::{SqliteInbox, unavailable};

impl OwnerAccountRepository for SqliteInbox {
    async fn owner_account(&self) -> Result<Option<OwnerAccount>, ServiceError> {
        self.call(|connection| {
            let row = connection
                .query_row(
                    "SELECT login,password_phc,created_at_millis FROM owner_account WHERE id=1",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(unavailable)?;
            row.map(|(login, phc, created)| OwnerAccount::from_storage(login, phc, created))
                .transpose()
        })
        .await
    }

    async fn insert_owner_account(&self, account: OwnerAccount) -> Result<(), ServiceError> {
        // Revalidate at the repository boundary; no raw PHC string insert API.
        let account = OwnerAccount::from_storage(
            account.login,
            account.password_phc,
            account.created_at_millis,
        )?;
        self.call(move |connection| {
            connection.execute(
                "INSERT INTO owner_account(id,login,password_phc,created_at_millis) VALUES(1,?1,?2,?3)",
                params![account.login, account.password_phc, account.created_at_millis],
            ).map(|_| ()).map_err(|error| match error {
                rusqlite::Error::SqliteFailure(code, _) if code.code == ErrorCode::ConstraintViolation => ServiceError::Conflict,
                _ => ServiceError::Unavailable,
            })
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn owner_storage_create_only_parallel_reopen_and_read_are_nonmutating() {
        let path = super::super::tests::fixture_file("owner-account");
        let db = SqliteInbox::open(&path).await.unwrap();
        assert!(db.owner_account().await.unwrap().is_none());
        let publisher = super::super::tests::publisher(&db.connection).await;
        db.call(move |c| {
            super::super::tests::pair(c, publisher, "owner-fixture").map_err(unavailable)?;
            Ok(())
        })
        .await
        .unwrap();
        let history_before = history(&db).await;
        let second = SqliteInbox::open(&path).await.unwrap();
        let first_account = OwnerAccount::create("Owner".into(), "fixture password".into(), 123)
            .await
            .unwrap();
        let second_account =
            OwnerAccount::create("Other".into(), "other fixture password".into(), 456)
                .await
                .unwrap();
        let (one, two) = tokio::join!(
            db.insert_owner_account(first_account),
            second.insert_owner_account(second_account)
        );
        assert!(matches!(
            (one, two),
            (Ok(()), Err(ServiceError::Conflict)) | (Err(ServiceError::Conflict), Ok(()))
        ));
        let saved = db.owner_account().await.unwrap().unwrap();
        let login = saved.login().to_owned();
        let created = saved.created_at_millis();
        let password = if login == "Owner" {
            "fixture password"
        } else {
            "other fixture password"
        };
        assert!(saved.verify_password(password.into()).await.unwrap());
        assert!(
            saved.password_phc != password,
            "Stored value must be a PHC, not plaintext"
        );
        let replacement =
            OwnerAccount::create("Replacement".into(), "replacement fixture".into(), 789)
                .await
                .unwrap();
        assert_eq!(
            db.insert_owner_account(replacement).await,
            Err(ServiceError::Conflict)
        );
        for _ in 0..3 {
            assert_eq!(db.owner_account().await.unwrap().unwrap().login(), login);
        }
        second.close().await;
        db.close().await;
        let reopened = SqliteInbox::open(&path).await.unwrap();
        let account = reopened.owner_account().await.unwrap().unwrap();
        assert_eq!(account.login(), login);
        assert_eq!(account.created_at_millis(), created);
        assert!(account.verify_password(password.into()).await.unwrap());
        assert!(
            account.password_phc == saved.password_phc,
            "Reads/reopen must not rehash or mutate credentials"
        );
        assert_eq!(history(&reopened).await, history_before);
        reopened
            .call(|c| {
                assert_eq!(
                    c.query_row("SELECT count(*) FROM owner_account", [], |r| r
                        .get::<_, i64>(0))
                        .map_err(unavailable)?,
                    1
                );
                assert_eq!(
                    c.query_row("SELECT message FROM notifications", [], |r| r
                        .get::<_, String>(0))
                        .map_err(unavailable)?,
                    "Точный текст 😀\n'sql' — данные"
                );
                assert_eq!(
                    c.query_row("SELECT count(*) FROM notification_outbox", [], |r| r
                        .get::<_, i64>(0))
                        .map_err(unavailable)?,
                    1
                );
                Ok(())
            })
            .await
            .unwrap();
        reopened.close().await;
    }

    async fn history(db: &SqliteInbox) -> Vec<(i64, String, String, i64, Vec<u8>, i64)> {
        db.call(|c| {
            let mut statement = c.prepare("SELECT version,description,installed_on,success,checksum,execution_time FROM _sqlx_migrations ORDER BY version").map_err(unavailable)?;
            statement.query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).map_err(unavailable)?.collect::<Result<Vec<_>, _>>().map_err(unavailable)
        }).await.unwrap()
    }
}
