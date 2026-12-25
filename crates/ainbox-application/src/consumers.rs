use ainbox_domain::consumers::ConsumerName;
use std::future::Future;

pub mod actions;
pub mod inbox;
pub mod owner_access;
pub mod self_access;

/// A newly committed identity. The secret is returned only by this operation.
pub struct RegisteredConsumer {
    pub id: i64,
    pub token: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegistrationUnavailable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegisterConsumerError {
    InvalidName,
    Unavailable,
}

pub trait ConsumerRegistrationStore: Send + Sync {
    /// Atomically create a fresh Consumer with an active key and NO inbox grants.
    /// Never reuse an identity or recover a previous secret, even for the same name.
    fn create_consumer(
        &self,
        name: ConsumerName<'_>,
    ) -> impl Future<Output = Result<RegisteredConsumer, RegistrationUnavailable>> + Send;
}

pub async fn register_consumer(
    store: &impl ConsumerRegistrationStore,
    name: &str,
) -> Result<RegisteredConsumer, RegisterConsumerError> {
    let name = ConsumerName::parse(name).map_err(|_| RegisterConsumerError::InvalidName)?;
    store
        .create_consumer(name)
        .await
        .map_err(|_| RegisterConsumerError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        pin::pin,
        sync::Mutex,
        task::{Context, Poll, Waker},
    };

    #[derive(Default)]
    struct Store {
        names: Mutex<Vec<String>>,
        unavailable: bool,
    }

    impl ConsumerRegistrationStore for Store {
        async fn create_consumer(
            &self,
            name: ConsumerName<'_>,
        ) -> Result<RegisteredConsumer, RegistrationUnavailable> {
            self.names.lock().unwrap().push(name.as_str().to_owned());
            if self.unavailable {
                return Err(RegistrationUnavailable);
            }
            Ok(RegisteredConsumer {
                id: 17,
                token: "one-time-fixture".into(),
            })
        }
    }

    // The fake is immediately ready; no executor, runtime or I/O dependency is needed.
    fn ready<T>(future: impl Future<Output = T>) -> T {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("the in-memory fixture must complete immediately"),
        }
    }

    #[test]
    fn only_a_registration_port_is_needed_and_it_receives_the_validated_name() {
        let store = Store::default();
        let result = ready(register_consumer(&store, "  Клиент 😀 \n")).unwrap();
        assert_eq!(result.id, 17);
        assert_eq!(result.token, "one-time-fixture");
        assert_eq!(*store.names.lock().unwrap(), ["Клиент 😀"]);
    }

    #[test]
    fn invalid_names_do_not_reach_the_store() {
        let store = Store::default();
        assert!(matches!(
            ready(register_consumer(&store, "bad\nname")),
            Err(RegisterConsumerError::InvalidName)
        ));
        assert!(store.names.lock().unwrap().is_empty());
    }

    #[test]
    fn storage_failure_is_not_reported_as_a_registration() {
        let store = Store {
            unavailable: true,
            ..Store::default()
        };
        assert!(matches!(
            ready(register_consumer(&store, "Client")),
            Err(RegisterConsumerError::Unavailable)
        ));
    }
}
