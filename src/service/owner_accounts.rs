//! Local installation owner credentials; not Producer/Consumer identities or wire DTOs.
use std::future::Future;

use argon2::{
    Argon2, Params,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use tokio::sync::Semaphore;

use super::ServiceError;

// Global across service instances. The permit stays in the blocking task even if
// its async caller is cancelled. Password work never occupies the SQLite actor.
static PASSWORD_WORKERS: Semaphore = Semaphore::const_new(2);

/// Deliberately neither Debug nor Serialize. Only validated PHC values reach storage.
pub struct OwnerAccount {
    pub(crate) login: String,
    pub(crate) password_phc: String,
    pub(crate) created_at_millis: i64,
}

impl OwnerAccount {
    pub async fn create(
        login: String,
        password: String,
        created_at_millis: i64,
    ) -> Result<Self, ServiceError> {
        validate_login(&login)?;
        validate_password(&password)?;
        let permit = PASSWORD_WORKERS
            .acquire()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        let password_phc = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            Argon2::default()
                .hash_password(password.as_bytes())
                .map(|hash| hash.to_string())
                .map_err(|_| ServiceError::Unavailable)
        })
        .await
        .map_err(|_| ServiceError::Unavailable)??;
        Self::from_storage(login, password_phc, created_at_millis)
    }

    pub fn login(&self) -> &str {
        &self.login
    }

    pub fn created_at_millis(&self) -> i64 {
        self.created_at_millis
    }

    pub async fn verify_password(&self, password: String) -> Result<bool, ServiceError> {
        validate_password(&password)?;
        let phc = self.password_phc.clone();
        let permit = PASSWORD_WORKERS
            .acquire()
            .await
            .map_err(|_| ServiceError::Unavailable)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let parsed = PasswordHash::new(&phc).map_err(|_| ServiceError::Unavailable)?;
            Ok(Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok())
        })
        .await
        .map_err(|_| ServiceError::Unavailable)?
    }

    pub(crate) fn from_storage(
        login: String,
        password_phc: String,
        created_at_millis: i64,
    ) -> Result<Self, ServiceError> {
        validate_login(&login).map_err(|_| ServiceError::Unavailable)?;
        let parsed = PasswordHash::new(&password_phc).map_err(|_| ServiceError::Unavailable)?;
        let params = Params::try_from(&parsed).map_err(|_| ServiceError::Unavailable)?;
        // Only this installation's supported Argon2id defaults. Reject corrupt or
        // unexpectedly expensive stored parameters rather than executing them.
        if parsed.algorithm.as_str() != "argon2id"
            || parsed.version != Some(19)
            || params.m_cost() != Params::DEFAULT_M_COST
            || params.t_cost() != Params::DEFAULT_T_COST
            || params.p_cost() != Params::DEFAULT_P_COST
            || !params.keyid().is_empty()
            || !params.data().is_empty()
            || parsed.salt.is_none()
            || parsed.hash.as_ref().map(|hash| hash.len()) != Some(Params::DEFAULT_OUTPUT_LEN)
        {
            return Err(ServiceError::Unavailable);
        }
        Ok(Self {
            login,
            password_phc,
            created_at_millis,
        })
    }
}

pub trait OwnerAccountRepository: Send + Sync {
    fn owner_account(
        &self,
    ) -> impl Future<Output = Result<Option<OwnerAccount>, ServiceError>> + Send;
    /// Atomic create-only operation. No reset, replace or credential update.
    fn insert_owner_account(
        &self,
        account: OwnerAccount,
    ) -> impl Future<Output = Result<(), ServiceError>> + Send;
}

// Exact, case-sensitive login; surrounding whitespace is rejected, not silently
// normalized. Unicode printable characters are allowed, control chars are not.
fn validate_login(login: &str) -> Result<(), ServiceError> {
    if !(3..=64).contains(&login.chars().count())
        || login.trim() != login
        || login.chars().any(char::is_control)
    {
        return Err(ServiceError::Invalid(
            "Login must contain 3 to 64 printable characters without surrounding whitespace",
        ));
    }
    Ok(())
}

fn validate_password(password: &str) -> Result<(), ServiceError> {
    if password.len() > 512 || !(12..=128).contains(&password.chars().count()) {
        return Err(ServiceError::Invalid(
            "Password must contain 12 to 128 characters and at most 512 bytes",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn owner_password_roundtrip_salt_and_no_trimming() {
        let first = OwnerAccount::create("Owner".into(), " fixture password ".into(), 1)
            .await
            .unwrap();
        let second = OwnerAccount::create("Owner".into(), " fixture password ".into(), 1)
            .await
            .unwrap();
        assert!(
            first.password_phc != second.password_phc,
            "Each PHC must have an independent random salt"
        );
        assert!(
            first.password_phc != " fixture password ",
            "Plaintext must not be stored"
        );
        assert!(
            first
                .verify_password(" fixture password ".into())
                .await
                .unwrap()
        );
        assert!(
            !first
                .verify_password("fixture password".into())
                .await
                .unwrap()
        );
        assert!(
            !first
                .verify_password("another password".into())
                .await
                .unwrap()
        );
        assert!(OwnerAccount::from_storage("Owner".into(), "not a PHC".into(), 1).is_err());
    }

    #[tokio::test]
    async fn owner_credentials_validation_boundaries() {
        for login in [
            "ab".to_owned(),
            " Owner".into(),
            "Owner ".into(),
            "Own\ner".into(),
            "a".repeat(65),
        ] {
            assert!(validate_login(&login).is_err());
        }
        for login in ["abc".to_owned(), "Владелец".into(), "a".repeat(64)] {
            assert!(validate_login(&login).is_ok());
        }
        for password in ["a".repeat(11), "a".repeat(129), "😀".repeat(129)] {
            assert!(
                OwnerAccount::create("Owner".into(), password, 1)
                    .await
                    .is_err()
            );
        }
        for password in ["a".repeat(12), "a".repeat(128), "😀".repeat(128)] {
            assert!(validate_password(&password).is_ok());
        }
    }
}
