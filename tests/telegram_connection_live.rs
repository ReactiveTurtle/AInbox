//! Explicit read-only diagnostics: no getUpdates, messages, callbacks or native actions.
#![cfg(feature = "legacy-postgres")]
use std::{str::FromStr, time::Instant};

use ainbox::{
    secrets::{SecretStore, WindowsSecrets},
    telegram::TelegramState,
    telegram_api::TelegramApi,
};
use sqlx::{ConnectOptions, Connection, postgres::PgConnectOptions};

#[tokio::test]
#[ignore = "opt-in live read-only Telegram getMe timing; never polls or sends messages"]
async fn telegram_connection_readonly() {
    let url = std::env::var("AINBOX_DIAGNOSTICS_DATABASE_URL")
        .unwrap_or_else(|_| panic!("Explicit diagnostic connection required"));
    let options = PgConnectOptions::from_str(&url)
        .unwrap_or_else(|_| panic!("Invalid diagnostic connection (details redacted)"))
        .disable_statement_logging();
    let started = Instant::now();
    let mut database = sqlx::PgConnection::connect_with(&options)
        .await
        .unwrap_or_else(|_| panic!("Diagnostic database unavailable (details redacted)"));
    sqlx::query("SET default_transaction_read_only=on")
        .execute(&mut database)
        .await
        .unwrap_or_else(|_| panic!("Read-only mode unavailable"));
    let raw: String =
        sqlx::query_scalar("SELECT payload::text FROM ainbox.telegram_settings WHERE id=1")
            .fetch_one(&mut database)
            .await
            .unwrap_or_else(|_| panic!("Settings read unavailable (details redacted)"));
    println!("database_millis={}", started.elapsed().as_millis());
    database.close().await.expect("Close diagnostic connection");
    let state: TelegramState =
        serde_json::from_str(&raw).unwrap_or_else(|_| panic!("Settings format unavailable"));
    let connection = state.connection.expect("Telegram is not connected");
    let started = Instant::now();
    let token = WindowsSecrets
        .get(&connection.token_ref)
        .unwrap_or_else(|_| panic!("Credential read unavailable"))
        .expect("Telegram credential missing");
    println!("credential_millis={}", started.elapsed().as_millis());
    let api = TelegramApi::new().expect("Telegram client unavailable");
    for attempt in 1..=2 {
        let started = Instant::now();
        let outcome = api.identify(&token).await;
        let status = match outcome {
            Ok(bot) if bot.id == connection.bot.id => "ok_same_bot".to_owned(),
            Ok(_) => "different_bot".to_owned(),
            Err(error) => format!("{error:?}"),
        };
        println!(
            "get_me_attempt={attempt} millis={} status={status}",
            started.elapsed().as_millis()
        );
    }
}
