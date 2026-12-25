//! Shared typed-question interaction fixture; used by legacy and project-context scenarios.
use super::*;
use ainbox::service::action_dispatch::ActionDispatcher;
#[derive(Clone)]
pub(super) struct Card {
    pub id: i64,
    pub text: String,
    pub markup: Value,
}
pub(super) fn card(f: &Fixture, entry: i64) -> Card {
    let (index, body) = f
        .calls("sendMessage")
        .into_iter()
        .enumerate()
        .find(|(_, body)| {
            body["text"].as_str().is_some_and(|text| {
                text.starts_with(&format!("❓ Вопрос от агента · AInbox #{entry}\n"))
            })
        })
        .unwrap();
    let id = 101 + index as i64;
    let body = f
        .calls("editMessageText")
        .into_iter()
        .rev()
        .find(|body| body["message_id"] == id)
        .unwrap_or(body);
    Card {
        id,
        text: body["text"].as_str().unwrap().into(),
        markup: body["reply_markup"].clone(),
    }
}
pub(super) fn button(card: &Card, label: &str) -> String {
    card.markup["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .find(|button| button["text"].as_str().unwrap().ends_with(label))
        .unwrap()["callback_data"]
        .as_str()
        .unwrap()
        .into()
}
pub(super) fn callback(id: i64, user: i64, card: &Card, label: &str) -> Value {
    json!({"update_id":id,"callback_query":{"id":format!("callback_{id}"),"from":{"id":user,"is_bot":false},"data":button(card,label),
        "message":{"message_id":card.id,"from":{"id":7,"is_bot":true},"chat":{"id":42,"type":"private"},"text":card.text}}})
}
pub(super) fn text(id: i64, card: &Card, value: &str) -> Value {
    json!({"update_id":id,"message":{"message_id":200+id,"date":now()/1000,"from":{"id":42,"is_bot":false},"chat":{"id":42,"type":"private"},"text":value,
        "reply_to_message":{"message_id":card.id,"from":{"id":7,"is_bot":true},"text":card.text}}})
}
pub(super) async fn tick(f: &Fixture, adapter: &mut Adapter) {
    expire_fixture_deadlines(f);
    adapter.tick().await.unwrap();
}
pub(super) async fn input(f: &Fixture, adapter: &mut Adapter, update: Value) {
    f.state.lock().unwrap().updates = vec![update];
    tick(f, adapter).await;
}
pub(super) async fn setup(f: &Fixture) -> (minimum_reply::Native, PathBuf, Adapter, Vec<i64>) {
    let (native, output) = minimum_reply::native_questions(f, false).await;
    let mut adapter = f.adapter().await.unwrap();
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
        .map(|entry| entry["id"].as_i64().unwrap())
        .collect();
    (native, output, adapter, ids)
}
pub(super) async fn finish(f: &Fixture, adapter: &mut Adapter) {
    let mut dispatcher = ActionDispatcher::new(f.db.clone(), f.callback_secrets.clone()).unwrap();
    for _ in 0..5 {
        tick(f, adapter).await;
        dispatcher.tick().await.unwrap();
    }
}
