//! Opt-in, one model call in a newly owned TodoGraph fixture; no Telegram worker.
#![cfg(feature = "legacy-postgres")]
use ainbox::{
    opencode::OpenCodeClient,
    postgres::PostgresInbox,
    service::{generate_token, native_permissions::NativePermissions},
};

#[tokio::test]
#[ignore = "requires approved ainbox_test, configured native service, TodoGraph source and one owned live model request"]
async fn workshop_native_read_request_uses_ainbox_and_real_human_decision_contract() {
    let url = std::env::var("AINBOX_TEST_DATABASE_URL").expect("Approved test DB required");
    let native_url =
        std::env::var("AINBOX_NATIVE_FIXTURE_URL").expect("Configured native URL required");
    let password = std::env::var("AINBOX_NATIVE_FIXTURE_PASSWORD")
        .expect("Configured native authentication required");
    let source = std::env::var("AINBOX_TODOGRAPH_SOURCE")
        .expect("Pass the TodoGraph source checkout explicitly");
    let repository = PostgresInbox::connect(&url)
        .await
        .unwrap_or_else(|_| panic!("Test migration failed; credentials redacted"));
    let nonce = generate_token().unwrap();
    let name = format!("workshop_live_{}", &nonce[7..23]);
    let (consumer, key) = repository
        .create_consumer(&name, "personal", true, true)
        .await
        .unwrap();
    let native = OpenCodeClient::new(&native_url, Some(&password))
        .expect("Native fixture configuration invalid");
    let app = NativePermissions::new(repository.clone(), Some(native))
        .allow_consumer(name)
        .routes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let status = tokio::task::spawn_blocking(move || {
        std::process::Command::new("dotnet")
            .args([
                "run",
                "--project",
                "tests/PluginWorkshopSmoke",
                "--",
                "--read-native",
            ])
            .current_dir(source)
            .env("WORKSHOP_AINBOX_FIXTURE_URL", origin)
            .env("WORKSHOP_AINBOX_FIXTURE_KEY", key)
            .status()
            .expect("Could not start owned TodoGraph live fixture")
    })
    .await
    .unwrap();
    repository.revoke_consumer(consumer).await.unwrap();
    server.abort();
    assert!(
        status.success(),
        "Owned workshop native permission fixture failed"
    );
}
