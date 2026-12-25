use super::*;

#[tokio::test]
async fn mark_read_is_shared_idempotent_and_requires_the_current_per_inbox_write_grant() {
    let mut f = Fixture::new().await;
    let one = f.source().await;
    let two = f.source().await;
    let a = f.notice(&one, "one").await;
    let b = f.notice(&two, "two").await;
    let writer =
        f.db.admin_create_inbox_client("Channel", &[grant(&one, true), grant(&two, false)])
            .await
            .unwrap();
    let other =
        f.db.admin_create_inbox_client("Other channel", &[grant(&one, false)])
            .await
            .unwrap();
    let path = format!("{FEED}/{}/read", a["id"]);
    let marked: Value = f
        .call(Method::PUT, &path, &writer.token, None)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(marked["readAtMillis"].is_number());
    let repeated: Value = f
        .call(Method::PUT, &path, &writer.token, None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(marked["readAtMillis"], repeated["readAtMillis"]);
    assert_eq!(
        f.feed(&other.token, "?includeInactive=true").await["items"][0]["readAtMillis"],
        marked["readAtMillis"]
    );
    let owner: Value = f
        .call(
            Method::GET,
            "/v1/inbox?includeInactive=true",
            &one.token,
            None,
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(owner["items"][0]["readAtMillis"], marked["readAtMillis"]);
    assert!(owner["items"][0]["supersededAtMillis"].is_null());
    assert_eq!(
        f.call(
            Method::PUT,
            &format!("{FEED}/{}/read", b["id"]),
            &writer.token,
            None
        )
        .await
        .status(),
        403
    );
    assert_eq!(
        f.call(Method::PUT, &path, &other.token, None)
            .await
            .status(),
        403
    );
    f.db.admin_replace_inbox_grants(writer.id, &[grant(&two, false)])
        .await
        .unwrap();
    assert_eq!(
        f.call(Method::PUT, &path, &writer.token, None)
            .await
            .status(),
        404
    );
    assert_eq!(
        f.feed(&writer.token, "").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.db.admin_replace_inbox_grants(writer.id, &[])
        .await
        .unwrap();
    assert_eq!(
        f.call(Method::GET, FEED, &writer.token, None)
            .await
            .status(),
        403
    );
    f.db.admin_replace_inbox_grants(writer.id, &[grant(&one, false)])
        .await
        .unwrap();
    assert_eq!(
        f.call(Method::PUT, &path, &writer.token, None)
            .await
            .status(),
        403
    );
    f.stop().await;
}
