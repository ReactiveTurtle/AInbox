//! Explicit, read-only check of an already selected real session. No model calls.

use std::{env, process::Command, time::Duration};

use reqwest::redirect::Policy;
use serde_json::Value;

#[tokio::test]
#[ignore = "requires an explicitly selected running OpenCode server/session; use scripts/check-opencode-pending.ps1"]
async fn pending_cli_matches_the_selected_real_session() {
    let origin =
        env::var("AINBOX_TEST_OPENCODE_URL").expect("Select the OpenCode server explicitly");
    let session =
        env::var("AINBOX_TEST_OPENCODE_SESSION").expect("Select a real session explicitly");
    let password = env::var("AINBOX_OPENCODE_PASSWORD").ok();
    let output = Command::new(env!("CARGO_BIN_EXE_ainbox"))
        .args(["pending", &origin, &session])
        .output()
        .expect("Cannot run the built AInbox CLI");
    // Never echo stdout/stderr: an assertion must not dump private form contents.
    assert!(output.status.success(), "AInbox pending CLI failed");
    assert!(
        output.stderr.is_empty(),
        "Unexpected pending CLI diagnostics"
    );
    let actual: Value = serde_json::from_slice(&output.stdout).expect("CLI JSON is malformed");
    assert!(
        actual["sessionId"] == session,
        "Unexpected selected session"
    );

    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .expect("Cannot initialize the reference HTTP reader");
    for (endpoint, property) in [("form", "forms"), ("permission", "permissions")] {
        // The CLI has already validated the origin and session ID before any reference GET.
        let mut request = http.get(format!("{origin}/api/session/{session}/{endpoint}"));
        if let Some(password) = &password {
            request = request.basic_auth("opencode", Some(password));
        }
        let response = request.send().await;
        assert!(response.is_ok(), "Reference GET failed");
        let response = response.unwrap();
        assert!(response.status().is_success(), "Reference GET was rejected");
        let reference = response.json::<Value>().await;
        assert!(reference.is_ok(), "Reference JSON is malformed");
        let reference = reference.unwrap();
        assert!(
            reference["data"].is_array(),
            "Reference envelope is malformed"
        );
        assert!(
            actual[property] == reference["data"],
            "Pending snapshot changed or its structured data differs from native OpenCode"
        );
    }
    println!(
        "READ_ONLY_PENDING_PASS forms={} permissions={} exact_native_data_match=true; no prompts/replies/permissions submitted",
        actual["forms"].as_array().unwrap().len(),
        actual["permissions"].as_array().unwrap().len(),
    );
}
