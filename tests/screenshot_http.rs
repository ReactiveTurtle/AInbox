//! Local Bot API fixture only: no real bot, model, credentials or PostgreSQL.
use ainbox::telegram_api::{TelegramApi, TelegramError};
use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use serde_json::json;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Fixture {
    requests: Vec<(String, Vec<u8>)>,
    response: u16,
}

#[derive(Default)]
struct CompletionFixture {
    requests: Vec<(String, Vec<u8>)>,
    fail: bool,
    invalid_album: bool,
}

async fn completion_method(
    axum::extract::Path(method): axum::extract::Path<String>,
    State(state): State<Arc<Mutex<CompletionFixture>>>,
    body: Bytes,
) -> Json<serde_json::Value> {
    let mut state = state.lock().unwrap();
    state.requests.push((method.clone(), body.to_vec()));
    if state.fail {
        return Json(json!({"ok":false,"error_code":503}));
    }
    let result = match method.as_str() {
        "sendMediaGroup" if state.invalid_album => json!([{"message_id":81}]),
        "sendMediaGroup" => json!([{"message_id":81},{"message_id":82}]),
        "deleteMessage" => {
            return Json(
                json!({"ok":false,"error_code":400,"description":"Bad Request: message can't be deleted for everyone"}),
            );
        }
        _ => json!({"message_id":81}),
    };
    Json(json!({"ok":true,"result":result}))
}

#[cfg(windows)]
#[tokio::test]
async fn windows_helper_preserves_utf8_reference_through_document_delivery() {
    use ainbox::{
        screenshots::{attachment_reference, completion_attachments, completion_parts},
        telegram_api::ScreenshotDocument,
    };
    let state = Arc::new(Mutex::new(CompletionFixture::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(
        axum::serve(
            listener,
            Router::new()
                .route(
                    "/helper/status",
                    axum::routing::get(|| async {
                        // Axum sends application/json without charset, just like AInbox.
                        Json(json!({
                            "requestId": "helper-utf8",
                            "state": "staged",
                            "messageId": null,
                            "attachment": attachment_reference("helper-utf8"),
                            "note": "Русский текст 😀"
                        }))
                    }),
                )
                .route("/botfixture/{method}", post(completion_method))
                .with_state(state.clone()),
        )
        .into_future(),
    );
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scripts/screenshot-json.ps1")
        .display()
        .to_string()
        .replace('\'', "''");
    let command = format!(
        "$ErrorActionPreference = 'Stop'; \
         . '{script}'; \
         $view = Invoke-ScreenshotJson @{{ Uri = '{origin}/helper/status'; TimeoutSec = 10 }}; \
         ConvertTo-ScreenshotJson $view"
    );
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &command,
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let view: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(view["attachment"], attachment_reference("helper-utf8"));
    assert_eq!(view["note"], "Русский текст 😀");
    assert!(
        output.stdout.is_ascii(),
        "JSON must survive OEM/ASCII stdout"
    );

    let text = format!(
        "Проверка доставки\n{}",
        view["attachment"].as_str().unwrap()
    );
    let (body, ids) = completion_attachments(&text).unwrap();
    assert_eq!(ids, ["helper-utf8"]);
    let png = b"\x89PNG\r\n\x1a\noriginal\0\xff".to_vec();
    let parts = completion_parts(&body, ids.len());
    let api = TelegramApi::loopback_fixture(origin).unwrap();
    assert_eq!(
        api.send_completion_documents(
            "fixture",
            42,
            vec![ScreenshotDocument {
                caption: parts[0].clone(),
                png: png.clone()
            }],
            false
        )
        .await,
        Ok(vec![81])
    );
    let fixture = state.lock().unwrap();
    assert_eq!(fixture.requests.len(), 1);
    assert_eq!(fixture.requests[0].0, "sendDocument");
    let bytes = &fixture.requests[0].1;
    assert!(bytes.windows(png.len()).any(|part| part == png));
    let delivered = String::from_utf8_lossy(bytes);
    assert!(delivered.contains("Проверка доставки"));
    assert!(!delivered.contains("ainbox://screenshots/"));
    task.abort();
}

#[tokio::test]
async fn completion_pngs_share_caption_or_album_and_long_text_stays_in_chat() {
    use ainbox::{
        screenshots::{attachment_reference, completion_attachments, completion_parts},
        telegram_api::ScreenshotDocument,
    };
    let state = Arc::new(Mutex::new(CompletionFixture::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(
        axum::serve(
            listener,
            Router::new()
                .route("/botfixture/{method}", post(completion_method))
                .with_state(state.clone()),
        )
        .into_future(),
    );
    let api = TelegramApi::loopback_fixture(origin).unwrap();
    let png = b"\x89PNG\r\n\x1a\noriginal\0\xff".to_vec();

    assert_eq!(
        api.send_completion_documents(
            "fixture",
            42,
            vec![ScreenshotDocument {
                caption: "Короткий итог".into(),
                png: png.clone()
            }],
            false
        )
        .await,
        Ok(vec![81])
    );
    {
        let fixture = state.lock().unwrap();
        let (method, bytes) = &fixture.requests[0];
        assert_eq!(method, "sendDocument");
        let body = String::from_utf8_lossy(bytes);
        assert!(body.contains("name=\"caption\"\r\n\r\nКороткий итог\r\n"));
        assert!(body.contains("name=\"chat_id\"\r\n\r\n42\r\n"));
        assert!(body.contains("ainbox:read"));
        assert!(bytes.windows(png.len()).any(|part| part == png));
    }

    let original = "Полный итог 😀 без потерь.\n".repeat(500);
    let final_text = format!(
        "{original}\n{}\n{}",
        attachment_reference("one"),
        attachment_reference("two")
    );
    let (body, refs) = completion_attachments(&final_text).unwrap();
    assert_eq!(refs, ["one", "two"]);
    let parts = completion_parts(&body, refs.len());
    assert_eq!(parts[0].clone() + &parts[2..].concat(), body);
    let docs = parts[..2]
        .iter()
        .map(|caption| ScreenshotDocument {
            caption: ainbox::format::completion_status(caption, false),
            png: png.clone(),
        })
        .collect();
    assert_eq!(
        api.send_completion_documents("fixture", 42, docs, false)
            .await,
        Ok(vec![81, 82])
    );
    for part in &parts[2..] {
        api.send(
            "fixture",
            42,
            &ainbox::format::completion_status(part, false),
        )
        .await
        .unwrap();
    }
    {
        let fixture = state.lock().unwrap();
        assert_eq!(fixture.requests[1].0, "sendMediaGroup");
        let album = String::from_utf8_lossy(&fixture.requests[1].1);
        assert!(album.contains("attach://screenshot0") && album.contains("attach://screenshot1"));
        let media = album
            .split("name=\"media\"\r\n\r\n")
            .nth(1)
            .unwrap()
            .split("\r\n--")
            .next()
            .unwrap();
        let media: serde_json::Value = serde_json::from_str(media).unwrap();
        for (index, part) in parts[..2].iter().enumerate() {
            assert_eq!(
                media[index]["caption"],
                ainbox::format::completion_status(part, false)
            );
            assert_eq!(media[index]["disable_content_type_detection"], true);
        }
        assert!(
            fixture.requests[1]
                .1
                .windows(png.len())
                .filter(|part| *part == png)
                .count()
                == 2
        );
        assert!(!album.contains("ainbox://screenshots/"));
        assert!(
            !album.contains("reply_markup"),
            "albums cannot carry inline markup in sendMediaGroup"
        );
        assert!(fixture.requests[2..].iter().all(|(m, b)| m == "sendMessage"
            && serde_json::from_slice::<serde_json::Value>(b).unwrap()["chat_id"] == 42));
    }

    api.edit_caption_markup(
        "fixture",
        42,
        81,
        "🚀 Продолжение отправлено",
        ainbox::telegram_api::read_markup(false),
    )
    .await
    .unwrap();
    api.remove_completion("fixture", 42, 81, Some(true), true)
        .await
        .unwrap();
    {
        let fixture = state.lock().unwrap();
        let last = fixture.requests.last().unwrap();
        assert_eq!(last.0, "editMessageCaption");
        let body: serde_json::Value = serde_json::from_slice(&last.1).unwrap();
        assert_eq!(body["caption"], "Ответ принят");
        assert_eq!(body["reply_markup"]["inline_keyboard"], json!([]));
        assert!(!fixture.requests.iter().any(|(m, _)| m == "editMessageText"));
    }

    let docs = || {
        vec![
            ScreenshotDocument {
                caption: "a".into(),
                png: png.clone(),
            },
            ScreenshotDocument {
                caption: "b".into(),
                png: png.clone(),
            },
        ]
    };
    for invalid in [false, true] {
        {
            let mut fixture = state.lock().unwrap();
            fixture.fail = !invalid;
            fixture.invalid_album = invalid;
        }
        let before = state.lock().unwrap().requests.len();
        assert_eq!(
            api.send_completion_documents("fixture", 42, docs(), false)
                .await,
            Err(TelegramError::Unavailable)
        );
        assert_eq!(
            state.lock().unwrap().requests.len(),
            before + 1,
            "no retry or fallback to detached uploads"
        );
    }
    let before = state.lock().unwrap().requests.len();
    assert_eq!(
        api.send_completion_documents(
            "fixture",
            42,
            vec![ScreenshotDocument {
                caption: "😀".repeat(513),
                png: png.clone()
            }],
            false
        )
        .await,
        Err(TelegramError::Rejected)
    );
    assert_eq!(state.lock().unwrap().requests.len(), before);
    task.abort();
}

async fn document(
    State(state): State<Arc<Mutex<Fixture>>>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut state = state.lock().unwrap();
    state.requests.push((
        headers["content-type"].to_str().unwrap().into(),
        body.to_vec(),
    ));
    if state.response == 200 {
        (
            StatusCode::OK,
            Json(json!({"ok":true,"result":{"message_id":73}})),
        )
    } else {
        (
            StatusCode::from_u16(state.response).unwrap(),
            Json(
                json!({"ok":false,"error_code":state.response,"description":"upstream details must not leak"}),
            ),
        )
    }
}

#[tokio::test]
async fn original_png_is_multipart_document_to_exact_recipient_and_errors_are_not_retried() {
    let state = Arc::new(Mutex::new(Fixture {
        response: 200,
        ..Default::default()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(
        axum::serve(
            listener,
            Router::new()
                .route("/botfixture/sendDocument", post(document))
                .with_state(state.clone()),
        )
        .into_future(),
    );
    let api = TelegramApi::loopback_fixture(origin).unwrap();
    let png = b"\x89PNG\r\n\x1a\noriginal screenshot payload\0\xff".to_vec();
    assert_eq!(
        api.send_screenshot("fixture", 42, png.clone()).await,
        Ok(73)
    );
    {
        let state = state.lock().unwrap();
        assert_eq!(state.requests.len(), 1);
        let (content_type, body) = &state.requests[0];
        assert!(content_type.starts_with("multipart/form-data; boundary="));
        assert!(body.windows(png.len()).any(|part| part == png));
        let text = String::from_utf8_lossy(body);
        assert!(text.contains("name=\"document\"; filename=\"screenshot.png\""));
        assert!(text.contains("name=\"chat_id\"\r\n\r\n42\r\n"));
        assert!(text.contains("image/png"));
        assert!(!text.contains("file://") && !text.contains("sendPhoto"));
    }
    for (code, expected) in [
        (400, TelegramError::Rejected),
        (403, TelegramError::Rejected),
        (401, TelegramError::InvalidToken),
        (500, TelegramError::Unavailable),
    ] {
        state.lock().unwrap().response = code;
        assert_eq!(
            api.send_screenshot("fixture", 42, png.clone()).await,
            Err(expected)
        );
    }
    assert_eq!(
        state.lock().unwrap().requests.len(),
        5,
        "No automatic retries after uncertain or rejected sends"
    );
    task.abort();
}
