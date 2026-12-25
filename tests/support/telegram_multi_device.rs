//! Two independent real core HTTP/SQLite instances, one fake Telegram API, real hub HTTP.
use super::*;
use ainbox_telegram::hub::{Enrollment, Hub};
use std::io::Write;
use std::time::Duration;

struct Host {
    hub: Hub,
    origin: String,
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}
impl Host {
    async fn start(f: &Fixture, origin: Option<&str>) -> Self {
        let directory = f.path.parent().unwrap().join("hub");
        std::fs::create_dir_all(&directory).unwrap();
        let hub = Hub::open(
            &directory,
            Bot::loopback_fixture(7, BOT_TOKEN.into(), &f.bot).unwrap(),
            42,
        )
        .await
        .unwrap();
        let address = origin
            .map(|s| s.strip_prefix("http://").unwrap().trim_end_matches('/'))
            .unwrap_or("127.0.0.1:0");
        let listener = tokio::net::TcpListener::bind(address).await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let (stop, rx) = tokio::sync::oneshot::channel();
        let routes = hub.routes();
        let task = tokio::spawn(async move {
            axum::serve(listener, routes)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await
                .unwrap();
        });
        Self {
            hub,
            origin,
            stop,
            task,
        }
    }
    async fn close(self) {
        self.stop.send(()).unwrap();
        self.task.await.unwrap();
        self.hub.close().await.unwrap();
    }
    async fn call(&self, key: &str, method: &str, body: Value) -> reqwest::Response {
        Client::new()
            .post(format!("{}v1/device/bot/{method}", self.origin))
            .bearer_auth(key)
            .json(&body)
            .send()
            .await
            .unwrap()
    }
    async fn updates(&self, device: &Enrollment, offset: i64) -> Value {
        self.call(&device.key, "getUpdates", json!({"offset":offset}))
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    async fn adapter(&self, f: &Fixture, device: &Enrollment) -> Adapter {
        Adapter::open(
            &f.path,
            Consumer::new(&f.core, f.reader_id, &f.reader_token).unwrap(),
            Bot::via_hub(7, &self.origin, &device.device_id, &device.key).unwrap(),
            42,
            42,
        )
        .await
        .unwrap()
    }
}
#[derive(Clone)]
struct Card {
    id: i64,
    text: String,
    markup: Value,
}
fn card(f: &Fixture, label: &str, entry: i64) -> Card {
    let (index, body) = f
        .calls("sendMessage")
        .into_iter()
        .enumerate()
        .find(|(_, b)| {
            let text = b["text"].as_str().unwrap_or("");
            text.starts_with(&format!("🖥 {label} · "))
                && text.contains(&format!("❓ Вопрос от агента · AInbox #{entry}\n"))
        })
        .unwrap();
    let id = 101 + index as i64;
    let body = f
        .calls("editMessageText")
        .into_iter()
        .rev()
        .find(|b| b["message_id"] == id)
        .unwrap_or(body);
    Card {
        id,
        text: body["text"].as_str().unwrap().into(),
        markup: body["reply_markup"].clone(),
    }
}
fn callback(id: i64, card: &Card, label: &str) -> Value {
    let data = card.markup["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r.as_array().unwrap())
        .find(|b| b["text"].as_str().unwrap().ends_with(label))
        .unwrap_or_else(|| {
            panic!(
                "Missing fixture button {label} at update {id}; card: {}",
                card.text
            )
        })["callback_data"]
        .clone();
    json!({"update_id":id,"callback_query":{"id":format!("cb_{id}"),"from":{"id":42,"is_bot":false},"data":data,
        "message":{"message_id":card.id,"from":{"id":7,"is_bot":true},"chat":{"id":42,"type":"private"},"text":card.text}}})
}
fn text(id: i64, card: &Card, value: &str) -> Value {
    json!({"update_id":id,"message":{"message_id":10000+id,"date":now()/1000,"from":{"id":42,"is_bot":false},"chat":{"id":42,"type":"private"},"text":value,
        "reply_to_message":{"message_id":card.id,"from":{"id":7,"is_bot":true},"text":card.text}}})
}
async fn tick(f: &Fixture, adapter: &mut Adapter) {
    expire_fixture_deadlines(f);
    adapter.tick().await.unwrap();
}
async fn prepare(
    f: &Fixture,
    host: &Host,
    device: &Enrollment,
) -> (minimum_reply::Native, PathBuf, Adapter, Vec<i64>) {
    let (native, output) = minimum_reply::native_questions(f, false).await;
    let mut adapter = host.adapter(f, device).await;
    adapter.set_enabled(true, 1).await.unwrap();
    adapter.set_replies_enabled(true, 0).await.unwrap();
    for _ in 0..8 {
        tick(f, &mut adapter).await;
        if adapter.status().await.unwrap().pending == 0 {
            break;
        }
    }
    let ids = f.feed().await["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_i64().unwrap())
        .collect();
    (native, output, adapter, ids)
}
async fn ingest(host: &Host, f: &Fixture, updates: Vec<Value>) {
    f.state.lock().unwrap().updates = updates;
    host.hub.poll_once().await.unwrap();
}
async fn finish(f: &Fixture, adapter: &mut Adapter) {
    let mut dispatcher = ainbox::service::action_dispatch::ActionDispatcher::new(
        f.db.clone(),
        f.callback_secrets.clone(),
    )
    .unwrap();
    for _ in 0..6 {
        tick(f, adapter).await;
        dispatcher.tick().await.unwrap();
    }
}
#[tokio::test]
async fn two_independent_instances_with_colliding_ids_route_buttons_and_text_to_exact_native_question()
 {
    let a = Fixture::new().await;
    let b = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let da = host.hub.enroll("Рабочий ПК").await.unwrap();
    let db = host.hub.enroll("Ноутбук").await.unwrap();
    let (_na, out_a, mut aa, ids_a) = prepare(&a, &host, &da).await;
    let (_nb, out_b, mut ab, ids_b) = prepare(&b, &host, &db).await;
    assert_eq!(
        ids_a, ids_b,
        "Fixture must exercise identical local IDs, not globally unique ones"
    );
    assert_ne!(a.core, b.core);
    assert_ne!(a.path, b.path);
    let ca = card(&a, "Рабочий ПК", ids_a[0]);
    let cb = card(&a, "Ноутбук", ids_b[0]);
    assert_ne!(ca.id, cb.id);
    ingest(
        &host,
        &a,
        vec![callback(1, &ca, "Тест"), callback(2, &cb, "Тест")],
    )
    .await;
    tick(&a, &mut aa).await; // B has not read its own queue yet.
    assert_eq!(std::fs::read_to_string(&out_b).unwrap(), "[]");
    tick(&b, &mut ab).await;
    ingest(
        &host,
        &a,
        vec![
            text(
                3,
                &card(&a, "Рабочий ПК", ids_a[0]),
                "  Ответ ПК A\n🖥 Не подпись 😀  ",
            ),
            text(4, &card(&a, "Ноутбук", ids_b[0]), "Ответ ПК B"),
        ],
    )
    .await;
    tick(&b, &mut ab).await;
    tick(&a, &mut aa).await;
    ingest(
        &host,
        &a,
        vec![
            callback(5, &card(&a, "Рабочий ПК", ids_a[0]), "Короткая"),
            callback(6, &card(&a, "Ноутбук", ids_b[0]), "Короткая"),
        ],
    )
    .await;
    tick(&a, &mut aa).await;
    tick(&b, &mut ab).await;
    ingest(
        &host,
        &a,
        vec![
            callback(7, &card(&a, "Рабочий ПК", ids_a[0]), "Далее"),
            callback(8, &card(&a, "Ноутбук", ids_b[0]), "Далее"),
        ],
    )
    .await;
    tick(&b, &mut ab).await;
    tick(&a, &mut aa).await;
    let final_a = callback(9, &card(&a, "Рабочий ПК", ids_a[0]), "Отправить");
    ingest(
        &host,
        &a,
        vec![
            final_a.clone(),
            callback(10, &card(&a, "Ноутбук", ids_b[0]), "Отправить"),
        ],
    )
    .await;
    finish(&a, &mut aa).await;
    finish(&b, &mut ab).await;
    for (out, note) in [
        (&out_a, "  Ответ ПК A\n🖥 Не подпись 😀  "),
        (&out_b, "Ответ ПК B"),
    ] {
        let calls: Vec<Value> = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["sessionID"], "ses_one");
        assert_eq!(calls[0]["formID"], "frm_1");
        assert_eq!(calls[0]["answer"]["note"], note);
    }
    ingest(&host, &a, vec![final_a]).await; // Earlier global update cannot be applied twice.
    finish(&a, &mut aa).await;
    assert_eq!(
        serde_json::from_slice::<Vec<Value>>(&std::fs::read(&out_a).unwrap())
            .unwrap()
            .len(),
        1
    );
    assert!(
        a.calls("deleteMessage")
            .iter()
            .any(|v| v["message_id"] == 10003)
    );
    assert!(
        a.calls("deleteMessage")
            .iter()
            .any(|v| v["message_id"] == 10004)
    );
    assert!(
        b.state.lock().unwrap().calls.is_empty(),
        "Device B must never poll/send directly to Telegram"
    );
    aa.close().await.unwrap();
    ab.close().await.unwrap();
    host.close().await;
}

#[tokio::test]
async fn offline_device_queue_and_message_ownership_survive_hub_and_adapter_restart() {
    let a = Fixture::new().await;
    let b = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let da = host.hub.enroll("A").await.unwrap();
    let db = host.hub.enroll("B").await.unwrap();
    let (_na, _outa, mut aa, ids_a) = prepare(&a, &host, &da).await;
    let (_nb, _outb, ab, ids_b) = prepare(&b, &host, &db).await;
    ab.close().await.unwrap();
    ingest(
        &host,
        &a,
        vec![
            callback(20, &card(&a, "B", ids_b[0]), "Тест"),
            callback(21, &card(&a, "A", ids_a[0]), "Тест"),
        ],
    )
    .await;
    tick(&a, &mut aa).await;
    tick(&a, &mut aa).await;
    let origin = host.origin.clone();
    aa.close().await.unwrap();
    host.close().await;
    let host = Host::start(&a, Some(&origin)).await;
    let mut ab = host.adapter(&b, &db).await;
    tick(&b, &mut ab).await;
    assert!(card(&a, "B", ids_b[0]).text.contains("Комментарий"));
    assert!(
        host.updates(&da, 22).await["result"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // B's cursor did not move to A's higher global update, nor did A steal B's update.
    assert_eq!(host.updates(&db, 20).await["result"][0]["update_id"], 20);
    ab.close().await.unwrap();
    host.close().await;
}

#[tokio::test]
async fn device_credentials_cannot_read_or_edit_foreign_messages_callbacks_or_ack_unseen_updates() {
    let a = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let da = host.hub.enroll("A").await.unwrap();
    let db = host.hub.enroll("B").await.unwrap();
    let sent: Value = host
        .call(&da.key, "sendMessage", json!({"chat_id":42,"text":"Own A"}))
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = sent["result"]["message_id"].as_i64().unwrap();
    assert_eq!(
        host.call(
            &db.key,
            "deleteMessage",
            json!({"chat_id":42,"message_id":id})
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        host.call(
            &db.key,
            "editMessageText",
            json!({"chat_id":42,"message_id":id,"text":"FORGED"})
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        host.call(
            &da.key,
            "sendMessage",
            json!({"chat_id":99,"text":"WRONG CHAT"})
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        host.call(
            &da.key,
            "setWebhook",
            json!({"url":"https://wrong.invalid"})
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        host.call("bad-key", "getUpdates", json!({"offset":0}))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        Client::new()
            .get(format!("{}v1/device", host.origin))
            .bearer_auth(&da.key)
            .header("authorization", format!("Bearer {}", db.key))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let target = Card {
        id,
        text: "Own A".into(),
        markup: json!({"inline_keyboard":[[{"text":"Go","callback_data":"q:opaque:0:s"}]]}),
    };
    let own = callback(100, &target, "Go");
    let mut foreign = callback(101, &target, "Go");
    foreign["callback_query"]["from"]["id"] = json!(99);
    ingest(
        &host,
        &a,
        vec![
            own,
            foreign,
            text(
                102,
                &Card {
                    id: 999,
                    text: "Forged signature A".into(),
                    markup: Value::Null,
                },
                "ignored",
            ),
        ],
    )
    .await;
    assert!(
        host.updates(&db, 0).await["result"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        host.call(&da.key, "getUpdates", json!({"offset":104}))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        host.updates(&da, 0).await["result"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        host.call(
            &db.key,
            "answerCallbackQuery",
            json!({"callback_query_id":"cb_100","text":"No"})
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        host.call(
            &da.key,
            "answerCallbackQuery",
            json!({"callback_query_id":"cb_100","text":"OK"})
        )
        .await
        .status(),
        StatusCode::OK
    );
    host.hub.revoke(&da.device_id).await.unwrap();
    let registrations = host.hub.devices().await.unwrap();
    assert_eq!(registrations.len(), 2);
    assert!(
        registrations
            .iter()
            .any(|d| d.device_id == da.device_id && d.revoked)
    );
    assert!(
        registrations
            .iter()
            .any(|d| d.device_id == db.device_id && !d.revoked)
    );
    assert_eq!(
        host.call(&da.key, "getUpdates", json!({"offset":0}))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        host.call(&db.key, "getMe", json!({})).await.status(),
        StatusCode::OK
    );
    let origin = host.origin.clone();
    host.close().await;
    let host = Host::start(&a, Some(&origin)).await;
    assert_eq!(
        host.call(&da.key, "getMe", json!({})).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        host.call(&db.key, "getMe", json!({})).await.status(),
        StatusCode::OK
    );
    host.close().await;
}

#[tokio::test]
async fn hub_transport_ambiguous_send_is_unknown_and_never_automatically_replayed() {
    let a = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let device = host.hub.enroll("A").await.unwrap();
    let mut adapter = host.adapter(&a, &device).await;
    adapter.set_enabled(true, 1).await.unwrap();
    a.active("a", "Only once").await;
    a.state.lock().unwrap().unknown = true;
    assert_eq!(adapter.tick().await.unwrap().unknown_parts, 1);
    adapter.close().await.unwrap();
    let mut adapter = host.adapter(&a, &device).await;
    a.state.lock().unwrap().unknown = false;
    tick(&a, &mut adapter).await;
    assert_eq!(a.calls("sendMessage").len(), 1);
    assert_eq!(adapter.status().await.unwrap().unknown, 1);
    adapter.close().await.unwrap();
    host.close().await;
}

#[tokio::test]
async fn hub_pairing_routes_only_matching_one_use_challenge_to_its_device_and_stores_no_raw_key() {
    let a = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let da = host.hub.enroll("A").await.unwrap();
    let db = host.hub.enroll("B").await.unwrap();
    let directory = setup_directory(&a);
    let secrets = FixtureSecrets::default();
    let mut setup = ainbox_telegram::setup::Setup::open(&directory, Some(&a.core), secrets.clone())
        .await
        .unwrap();
    let status = setup
        .connect_hub(&host.origin, da.key.clone())
        .await
        .unwrap();
    assert_eq!(status.device_id, da.device_id);
    let challenge = setup.begin_pairing(true, now()).await.unwrap();
    ingest(
        &host,
        &a,
        (1..=3)
            .map(|id| {
                let mut message = pairing_message(
                    id,
                    if id == 1 { 99 } else { 42 },
                    &challenge.command,
                    now() / 1000,
                );
                message["message"]["message_id"] = json!(200 + id);
                message
            })
            .collect(),
    )
    .await;
    assert!(
        host.updates(&db, 0).await["result"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let candidate = setup.poll_pairing(now()).await.unwrap();
    assert_eq!(candidate.candidate.unwrap().user_id, 42);
    setup
        .confirm_pairing(&challenge.id, 42, 42, now())
        .await
        .unwrap();
    setup.close().await.unwrap();
    let bytes = std::fs::read(a.path.parent().unwrap().join("hub/telegram-hub.sqlite3")).unwrap();
    assert!(!bytes.windows(da.key.len()).any(|s| s == da.key.as_bytes()));
    let setup = ainbox_telegram::setup::Setup::open(&directory, None, secrets)
        .await
        .unwrap();
    assert_eq!(
        setup.status(now()).await.unwrap().hub.unwrap().device_id,
        da.device_id
    );
    setup.close().await.unwrap();
    host.close().await;
}

#[tokio::test]
async fn accepted_send_outlives_client_disconnect_and_commits_reply_address_before_polling() {
    let a = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let device = host.hub.enroll("A").await.unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    a.state.lock().unwrap().send_gate = Some((started.clone(), release.clone()));
    let endpoint = format!("{}v1/device/bot/sendMessage", host.origin);
    let key = device.key.clone();
    let caller = tokio::spawn(async move {
        Client::new()
            .post(endpoint)
            .bearer_auth(key)
            .json(&json!({"chat_id":42,"text":"Once"}))
            .send()
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    caller.abort();
    let _ = caller.await;
    release.notify_one();
    let target = Card {
        id: 101,
        text: "Once".into(),
        markup: Value::Null,
    };
    tokio::time::timeout(
        Duration::from_secs(10),
        ingest(
            &host,
            &a,
            vec![text(40, &target, "Reply after lost caller")],
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        host.updates(&device, 0).await["result"][0]["message"]["text"],
        "Reply after lost caller"
    );
    assert_eq!(a.calls("sendMessage").len(), 1);
    host.close().await;
}

#[tokio::test]
async fn stale_and_removed_local_grants_never_become_native_answers_through_the_hub() {
    let a = Fixture::new().await;
    let b = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let da = host.hub.enroll("A").await.unwrap();
    let db = host.hub.enroll("B").await.unwrap();
    let (mut na, outa, mut aa, ia) = prepare(&a, &host, &da).await;
    let (_nb, outb, mut ab, ib) = prepare(&b, &host, &db).await;
    for (index, label) in ["Тест", "Пропустить", "Короткая", "Далее"]
        .iter()
        .enumerate()
    {
        ingest(
            &host,
            &a,
            vec![
                callback(50 + index as i64 * 2, &card(&a, "A", ia[0]), label),
                callback(51 + index as i64 * 2, &card(&a, "B", ib[0]), label),
            ],
        )
        .await;
        tick(&a, &mut aa).await;
        tick(&b, &mut ab).await;
    }
    let final_a = card(&a, "A", ia[0]);
    let final_b = card(&a, "B", ib[0]);
    na.0.stdin
        .as_mut()
        .unwrap()
        .write_all(b"cancel:ses_one\n")
        .unwrap();
    // Wait for this own source to publish confirmed inactivity; no working sessions are touched.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let page = a.feed().await;
            if page["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["id"] == ia[0] && e["state"] == "inactive")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    b.grants(false).await;
    ingest(
        &host,
        &a,
        vec![
            callback(60, &final_a, "Отправить"),
            callback(61, &final_b, "Отправить"),
        ],
    )
    .await;
    tick(&a, &mut aa).await;
    assert_eq!(ab.tick().await, Err(Error::Forbidden));
    assert_eq!(std::fs::read_to_string(outa).unwrap(), "[]");
    assert_eq!(std::fs::read_to_string(outb).unwrap(), "[]");
    assert!(
        a.calls("deleteMessage")
            .iter()
            .any(|body| body["message_id"] == final_a.id)
    );
    aa.close().await.unwrap();
    ab.close().await.unwrap();
    host.close().await;
}

#[tokio::test]
async fn hub_rejects_plaintext_remote_urls_browser_requests_and_foreign_webhooks_without_takeover()
{
    for origin in [
        "http://remote.invalid/",
        "https://user:pass@remote.invalid/",
        "https://remote.invalid/path",
        "https://remote.invalid/?x=1",
    ] {
        assert!(matches!(
            Bot::via_hub(
                7,
                origin,
                &"a".repeat(64),
                &format!("ainbox_device_{}", "b".repeat(64))
            ),
            Err(Error::Configuration)
        ));
    }
    let a = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let da = host.hub.enroll("A").await.unwrap();
    let status = Client::new()
        .get(format!("{}v1/device", host.origin))
        .bearer_auth(&da.key)
        .header("Origin", "https://evil.invalid")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::FORBIDDEN);
    host.close().await;
    a.state.lock().unwrap().webhook = true;
    let directory = a.path.parent().unwrap().join("foreign-webhook");
    std::fs::create_dir(&directory).unwrap();
    assert!(matches!(
        Hub::open(
            &directory,
            Bot::loopback_fixture(7, BOT_TOKEN.into(), &a.bot).unwrap(),
            42
        )
        .await,
        Err(Error::PollingConflict)
    ));
    assert!(!directory.join("telegram-hub.sqlite3").exists());
    assert!(a.calls("getUpdates").is_empty());
}

#[tokio::test]
async fn hub_rate_limit_is_shared_and_persisted_without_replaying_unknown_sends() {
    let a = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let da = host.hub.enroll("A").await.unwrap();
    let db = host.hub.enroll("B").await.unwrap();
    {
        let mut s = a.state.lock().unwrap();
        s.rate_method = Some("sendMessage");
        s.rate_seconds = Some(60);
        s.rate_remaining = 1;
    }
    assert_eq!(
        host.call(&da.key, "sendMessage", json!({"chat_id":42,"text":"A"}))
            .await
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    let origin = host.origin.clone();
    host.close().await;
    let host = Host::start(&a, Some(&origin)).await;
    assert_eq!(
        host.call(&db.key, "sendMessage", json!({"chat_id":42,"text":"B"}))
            .await
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(a.calls("sendMessage").len(), 1);
    host.close().await;
}

#[tokio::test]
async fn update_zero_cannot_be_acknowledged_before_it_was_ever_delivered() {
    let a = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let device = host.hub.enroll("A").await.unwrap();
    host.call(&device.key, "sendMessage", json!({"chat_id":42,"text":"A"}))
        .await
        .error_for_status()
        .unwrap();
    ingest(
        &host,
        &a,
        vec![text(
            0,
            &Card {
                id: 101,
                text: "A".into(),
                markup: Value::Null,
            },
            "First update",
        )],
    )
    .await;
    assert_eq!(
        host.call(&device.key, "getUpdates", json!({"offset":1}))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(host.updates(&device, 0).await["result"][0]["update_id"], 0);
    assert!(
        host.updates(&device, 1).await["result"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    host.close().await;
}

#[tokio::test]
async fn managed_hub_server_really_polls_routes_and_releases_its_owner_after_shutdown() {
    let a = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let device = host.hub.enroll("A").await.unwrap();
    let origin = host.origin.clone();
    host.close().await;
    let directory = a.path.parent().unwrap().join("hub");
    let hub = Hub::open(
        &directory,
        Bot::loopback_fixture(7, BOT_TOKEN.into(), &a.bot).unwrap(),
        42,
    )
    .await
    .unwrap();
    let (stop, rx) = tokio::sync::oneshot::channel();
    let serving_origin = origin.clone();
    let server = tokio::spawn(async move {
        ainbox_telegram::hub::serve(hub, &serving_origin, async {
            let _ = rx.await;
        })
        .await
    });
    let client = Client::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(response) = client
                .get(format!("{origin}v1/device"))
                .bearer_auth(&device.key)
                .send()
                .await
                && response.status().is_success()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    client
        .post(format!("{origin}v1/device/bot/sendMessage"))
        .bearer_auth(&device.key)
        .json(&json!({"chat_id":42,"text":"Managed"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    a.state.lock().unwrap().updates = vec![text(
        10,
        &Card {
            id: 101,
            text: "Managed".into(),
            markup: Value::Null,
        },
        "Managed reply",
    )];
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let body: Value = client
                .post(format!("{origin}v1/device/bot/getUpdates"))
                .bearer_auth(&device.key)
                .json(&json!({"offset":0}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if body["result"][0]["update_id"] == 10 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reopened = Hub::open(
        &directory,
        Bot::loopback_fixture(7, BOT_TOKEN.into(), &a.bot).unwrap(),
        42,
    )
    .await
    .unwrap();
    assert_eq!(reopened.devices().await.unwrap().len(), 1);
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn existing_direct_profile_cannot_be_silently_rebound_to_a_device_key() {
    let a = Fixture::new().await;
    let host = Host::start(&a, None).await;
    let device = host.hub.enroll("A").await.unwrap();
    let directory = setup_directory(&a);
    let secrets = FixtureSecrets::default();
    let mut setup = ainbox_telegram::setup::Setup::open(&directory, Some(&a.core), secrets.clone())
        .await
        .unwrap()
        .with_loopback_bot_fixture(&a.bot)
        .unwrap();
    setup.connect_bot(BOT_TOKEN.into()).await.unwrap();
    assert!(matches!(
        setup.connect_hub(&host.origin, device.key.clone()).await,
        Err(Error::Conflict)
    ));
    assert!(setup.status(now()).await.unwrap().hub.is_none());
    assert!(
        !secrets
            .values
            .lock()
            .unwrap()
            .keys()
            .any(|key| key.ends_with("/hub"))
    );
    setup.close().await.unwrap();
    host.close().await;
}
