//! Opt-in regression using ONLY the script's own archived, empty test session.
use std::{env, time::Duration};

use ainbox::opencode::OpenCodeClient;
use reqwest::redirect::Policy;
use serde_json::Value;

#[tokio::test]
#[ignore = "use scripts/verify-idle-location.ps1; creates no prompts or model calls"]
async fn passive_pending_does_not_reload_the_owned_idle_location() {
    let origin = env::var("AINBOX_TEST_OPENCODE_URL").expect("Explicit local origin required");
    let session = env::var("AINBOX_TEST_OPENCODE_SESSION").expect("Owned test session required");
    let directory = env::var("AINBOX_TEST_PASSIVE_DIRECTORY").expect("Owned directory required");
    let password = env::var("AINBOX_OPENCODE_PASSWORD").expect("Existing local auth required");
    let client = OpenCodeClient::new(&origin, Some(&password)).unwrap();
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    let get = |path: String| {
        http.get(format!("{origin}{path}"))
            .basic_auth("opencode", Some(&password))
    };
    let state: Value = get(format!("/api/session/{session}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        state["data"]["title"]
            .as_str()
            .is_some_and(|s| s.starts_with("AInbox passive-read diagnostic "))
            && state["data"]["location"]["directory"] == directory
            && state["data"]["time"]["archived"].is_number(),
        "Only the script's archived diagnostic session is supported"
    );
    for pass in 0..4 {
        let locations: Vec<Value> = get("/api/debug/location".into())
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            !locations
                .iter()
                .any(|entry| entry["directory"] == directory),
            "Passive observation booted the owned idle location on pass {pass}"
        );
        if pass < 3 {
            let (observed, items) = client
                .passive_interactions(std::slice::from_ref(&session))
                .await
                .unwrap();
            assert!(observed == [session.clone()] && items.is_empty());
        }
    }
    println!(
        "PASS three passive observations left the owned location unloaded; no prompts/model calls/replies"
    );
}
