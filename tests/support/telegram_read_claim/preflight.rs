//! Disposable exact-preflight proxy: confirms read only after the local submit was selected.
use super::*;
use axum::{body::to_bytes, extract::Request};
use rusqlite::{OpenFlags, OptionalExtension};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) struct Gate {
    core: String,
    journal: PathBuf,
    entry: i64,
    read_token: String,
    client: Client,
    pub fired: AtomicUsize,
    pub posts: AtomicUsize,
}

impl Gate {
    fn selected_pending(&self, request: &Request) -> bool {
        if request.method() != reqwest::Method::GET || request.uri().path() != "/v1/consumers/inbox"
        {
            return false;
        }
        let after = format!("after={}", self.entry - 1);
        if !request
            .uri()
            .query()
            .is_some_and(|query| query.split('&').any(|part| part == after))
        {
            return false;
        }
        let db =
            rusqlite::Connection::open_with_flags(&self.journal, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        db.query_row(
            "SELECT outcome='pending' AND submitted=0 FROM question_drafts WHERE entry_id=?1",
            [self.entry],
            |row| row.get::<_, bool>(0),
        )
        .optional()
        .unwrap()
        .unwrap_or(false)
    }
}

async fn forward(State(gate): State<Arc<Gate>>, request: Request) -> Response {
    if gate.fired.load(Ordering::SeqCst) == 0 && gate.selected_pending(&request) {
        assert_eq!(gate.fired.fetch_add(1, Ordering::SeqCst), 0);
        let read: Value = gate
            .client
            .put(format!(
                "{}/v1/consumers/inbox/{}/read",
                gate.core, gate.entry
            ))
            .bearer_auth(&gate.read_token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(read["readAtMillis"].as_i64().unwrap() > 0);
        assert_eq!(
            read["state"], "active",
            "read cannot close the source to hide the race"
        );
    }
    if request.method() == reqwest::Method::POST
        && request.uri().path() == format!("/v1/consumers/inbox/{}/actions", gate.entry)
    {
        gate.posts.fetch_add(1, Ordering::SeqCst);
    }
    let url = format!("{}{}", gate.core, request.uri());
    let mut outgoing = gate.client.request(request.method().clone(), url);
    for header in ["authorization", "content-type"] {
        if let Some(value) = request.headers().get(header) {
            outgoing = outgoing.header(header, value);
        }
    }
    let body = to_bytes(request.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    let response = outgoing.body(body).send().await.unwrap();
    let status = response.status();
    let content_type = response.headers().get("content-type").unwrap().clone();
    (
        status,
        [("content-type", content_type)],
        response.bytes().await.unwrap(),
    )
        .into_response()
}

pub(super) async fn start(f: &mut Fixture, entry: i64) -> (String, Arc<Gate>) {
    let inbox =
        f.db.grantable_inboxes()
            .await
            .unwrap()
            .into_iter()
            .find(|inbox| inbox.sources.iter().any(|source| source.name == "OpenCode"))
            .unwrap()
            .inbox;
    let reader =
        f.db.admin_create_inbox_client(
            "Preflight reader",
            &[InboxGrant {
                inbox,
                can_mark_read: true,
                ..InboxGrant::default()
            }],
        )
        .await
        .unwrap();
    let gate = Arc::new(Gate {
        core: f.core.clone(),
        journal: f.path.clone(),
        entry,
        read_token: reader.token,
        client: Client::new(),
        fired: AtomicUsize::new(0),
        posts: AtomicUsize::new(0),
    });
    let (base, task) = serve(Router::new().fallback(forward).with_state(gate.clone())).await;
    f.tasks.push(task);
    (base, gate)
}
