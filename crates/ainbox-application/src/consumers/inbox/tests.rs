use super::*;
use std::{
    pin::pin,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

#[derive(Default)]
struct Store {
    events: Mutex<Vec<String>>,
    auth_error: Option<ConsumerInboxError>,
    operation_error: Option<ConsumerInboxError>,
}

impl ConsumerInboxStore for Store {
    async fn authenticate(
        &self,
        credential: ConsumerCredential<'_>,
    ) -> Result<AuthenticatedConsumer, ConsumerInboxError> {
        self.events
            .lock()
            .unwrap()
            .push(format!("auth:{}", credential.as_str()));
        self.auth_error
            .map_or(Ok(AuthenticatedConsumer { id: 17 }), Err)
    }

    async fn list(
        &self,
        consumer: AuthenticatedConsumer,
        window: InboxWindow,
        include_inactive: bool,
    ) -> Result<ConsumerInboxPage, ConsumerInboxError> {
        assert_eq!(consumer.id, 17);
        self.events.lock().unwrap().push(format!(
            "list:{}/{}/{}",
            window.after(),
            window.limit(),
            include_inactive
        ));
        self.operation_error.map_or(
            Ok(ConsumerInboxPage {
                items: vec![],
                next_after: None,
            }),
            Err,
        )
    }

    async fn mark_read(
        &self,
        consumer: AuthenticatedConsumer,
        id: InboxEntryId,
    ) -> Result<ConsumerInboxEntry, ConsumerInboxError> {
        assert_eq!(consumer.id, 17);
        self.events
            .lock()
            .unwrap()
            .push(format!("read:{}", id.get()));
        Err(self.operation_error.unwrap_or(ConsumerInboxError::NotFound))
    }
}

fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("Pure fixture must complete immediately"),
    }
}

fn token() -> String {
    format!("ainbox_{}", "aB".repeat(32))
}

#[test]
fn malformed_credentials_never_reach_authentication_even_with_invalid_arguments() {
    let store = Store::default();
    for token in ["", "bad", "ainbox_abc", " ainbox_bad"] {
        assert!(matches!(
            ready(list(&store, token, -1, 0, false)),
            Err(ConsumerInboxError::Unauthorized)
        ));
        assert!(matches!(
            ready(mark_read(&store, token, 0)),
            Err(ConsumerInboxError::Unauthorized)
        ));
    }
    assert!(store.events.lock().unwrap().is_empty());
}

#[test]
fn active_key_lookup_errors_win_over_page_and_id_validation() {
    for error in [
        ConsumerInboxError::Unauthorized,
        ConsumerInboxError::Unavailable,
    ] {
        let store = Store {
            auth_error: Some(error),
            ..Store::default()
        };
        assert!(matches!(ready(list(&store, &token(), -1, 0, true)), Err(e) if e == error));
        assert!(matches!(ready(mark_read(&store, &token(), 0)), Err(e) if e == error));
        assert_eq!(
            *store.events.lock().unwrap(),
            [format!("auth:{}", token()), format!("auth:{}", token())]
        );
    }
}

#[test]
fn authenticated_invalid_arguments_precede_operation_grant_checks() {
    let store = Store {
        operation_error: Some(ConsumerInboxError::Forbidden),
        ..Store::default()
    };
    assert!(matches!(
        ready(list(&store, &token(), -1, 50, false)),
        Err(ConsumerInboxError::InvalidPagination)
    ));
    assert!(matches!(
        ready(mark_read(&store, &token(), -1)),
        Err(ConsumerInboxError::NotFound)
    ));
    assert_eq!(
        *store.events.lock().unwrap(),
        [format!("auth:{}", token()), format!("auth:{}", token())]
    );
    assert!(matches!(
        ready(list(&store, &token(), 0, 50, false)),
        Err(ConsumerInboxError::Forbidden)
    ));
    assert_eq!(
        store.events.lock().unwrap().last().unwrap(),
        "list:0/50/false"
    );
}

#[test]
fn exact_credential_and_validated_window_are_forwarded_without_auto_read() {
    let store = Store::default();
    let page = ready(list(&store, &token(), i64::MAX, 100, true)).unwrap();
    assert!(page.items.is_empty());
    assert_eq!(page.next_after, None);
    assert_eq!(
        *store.events.lock().unwrap(),
        [
            format!("auth:{}", token()),
            "list:9223372036854775807/100/true".into()
        ]
    );
}

#[test]
fn operation_recheck_failures_are_never_suppressed_by_authenticated_identity() {
    for error in [
        ConsumerInboxError::Unauthorized,
        ConsumerInboxError::Forbidden,
        ConsumerInboxError::NotFound,
        ConsumerInboxError::Unavailable,
    ] {
        let store = Store {
            operation_error: Some(error),
            ..Store::default()
        };
        assert!(matches!(ready(list(&store, &token(), 0, 1, false)), Err(e) if e == error));
        assert!(matches!(ready(mark_read(&store, &token(), 1)), Err(e) if e == error));
        assert_eq!(
            *store.events.lock().unwrap(),
            [
                format!("auth:{}", token()),
                "list:0/1/false".into(),
                format!("auth:{}", token()),
                "read:1".into()
            ]
        );
    }
}

#[test]
fn consumer_query_projection_is_constructible_with_only_std_and_domain_dependencies() {
    use projection::*;
    let fields = vec![
        QuestionField::Text {
            key: "t".into(),
            title: " T ".into(),
            description: None,
            required: false,
        },
        QuestionField::SingleChoice {
            key: "s".into(),
            title: "S".into(),
            description: Some("  Exact\n🦀 ".into()),
            required: true,
            options: vec![QuestionOption {
                value: " b ".into(),
                label: " B ".into(),
                description: None,
            }],
            allow_custom: false,
        },
        QuestionField::MultipleChoice {
            key: "m".into(),
            title: "M".into(),
            description: None,
            required: false,
            options: vec![QuestionOption {
                value: "a".into(),
                label: "A".into(),
                description: Some(" D ".into()),
            }],
            allow_custom: true,
        },
    ];
    let page = ConsumerInboxPage {
        items: vec![ConsumerInboxEntry {
            id: 1,
            source: InboxSource {
                id: 2,
                name: " Source ".into(),
            },
            title: " T ".into(),
            message: " Exact\n🦀 ".into(),
            source_ref: Some(SourceReference {
                project_id: Some("p".into()),
                session_id: Some("s".into()),
                execution_id: Some("e".into()),
                message_id: Some("m".into()),
                request_id: Some("r".into()),
            }),
            created_at_millis: 123,
            read_at_millis: None,
            state: ConsumerItemState::Inactive,
            can_mark_read: false,
            question: Some(Question { fields }),
            completion: Some(Completion {}),
            session_title: Some(" Session ".into()),
            project_context: Some(ProjectContext {
                title: " Project ".into(),
                icon_text: Some("🦀".into()),
            }),
            available_actions: vec![ActionKind::AnswerQuestion, ActionKind::NewTask],
        }],
        next_after: Some(1),
    };
    assert_eq!(page.items[0].question.as_ref().unwrap().fields.len(), 3);
    assert_eq!(page.items[0].message, " Exact\n🦀 ");
    assert_eq!(page.next_after, Some(1));
}
