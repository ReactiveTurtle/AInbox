use super::*;
use ainbox::consumers::CreatedInboxClient;

pub(super) async fn assert_read_history(path: &std::path::Path, expected: [(i64, i64); 2]) {
    let reopened = SqliteInbox::open(path).await.unwrap();
    let page = reopened
        .workspace(&WorkspaceQuery {
            history: true,
            ..WorkspaceQuery::default()
        })
        .await
        .unwrap();
    assert!(
        reopened
            .workspace(&WorkspaceQuery::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );
    for (number, timestamp) in expected {
        let entry = page
            .items
            .iter()
            .find(|item| item.id == format!("n:{number}"))
            .unwrap();
        assert_eq!(entry.read_at_millis, Some(timestamp));
        assert_eq!(entry.status, "read");
    }
    reopened.close().await;
}

pub(super) async fn shared_fixture() -> (Fixture, Value, Value, Value, CreatedInboxClient) {
    let f = Fixture::new().await;
    let a = f.register("A").await;
    let b = f.register("B").await;
    let one = f
        .post(
            "/v1/notifications",
            &a,
            json!({"externalId":"one","title":"One","message":"One"}),
        )
        .await;
    let two = f
        .post(
            "/v1/notifications",
            &b,
            json!({"externalId":"two","title":"Two","message":"Two"}),
        )
        .await;
    let three = f
        .post(
            "/v1/notifications",
            &a,
            json!({"externalId":"three","title":"Three","message":"Three"}),
        )
        .await;
    let probe = native::open(&f.path, true).await;
    let inbox: String = native::scalar(
        &probe,
        "SELECT c.inbox FROM consumers c JOIN notifications n ON n.publisher_id=c.id WHERE n.id=?1",
        vec![one["id"].as_i64().unwrap().into()],
    )
    .await
    .unwrap();
    probe.close().await.unwrap();
    let reader =
        f.db.admin_create_inbox_client(
            "Reader",
            &[InboxGrant {
                inbox,
                can_mark_read: true,
                ..InboxGrant::default()
            }],
        )
        .await
        .unwrap();
    assert!(
        f.page("").await["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["readAtMillis"].is_null())
    );
    let feed: Value = f
        .client
        .get(format!("{}/v1/consumers/inbox", f.base))
        .bearer_auth(&reader.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        feed["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["readAtMillis"].is_null())
    );
    (f, one, two, three, reader)
}

#[tokio::test]
async fn successful_read_hides_only_its_active_row_in_all_authorized_projections_and_preserves_history()
 {
    let (f, one, _, _, reader) = shared_fixture().await;
    let receipt = f.mark(&format!("n:{}", one["id"])).await;
    assert!(
        !f.page("").await["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == receipt["id"])
    );
    for route in ["/v1/consumers/inbox", "/v1/consumer/inbox"] {
        let feed: Value = f
            .client
            .get(format!("{}{route}", f.base))
            .bearer_auth(&reader.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            feed["items"].as_array().unwrap().len(),
            1,
            "parallel unread entry remains"
        );
        assert_ne!(feed["items"][0]["id"], one["id"]);
        let history: Value = f
            .client
            .get(format!("{}{route}?includeInactive=true", f.base))
            .bearer_auth(&reader.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let read = history["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == one["id"])
            .unwrap();
        assert_eq!(read["readAtMillis"], receipt["readAtMillis"]);
        assert_eq!(read["state"], "active");
    }
    f.db.close().await;
    let reopened = SqliteInbox::open(&f.path).await.unwrap();
    assert_eq!(
        reopened
            .workspace(&WorkspaceQuery::default())
            .await
            .unwrap()
            .items
            .len(),
        2
    );
    reopened.close().await;
}
