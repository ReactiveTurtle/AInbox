use super::*;
use serde_json::json;

fn snapshot() -> serde_json::Value {
    json!({
        "id":19,"source":{"id":4,"name":"  источник 🦀  "},"title":"  Title  ","message":"  Exact\nданные 🦀  ",
        "sourceRef":{"projectId":" p ","sessionId":" s ","executionId":" e ","messageId":" m ","requestId":" r "},
        "createdAtMillis":123,"readAtMillis":456,"state":"inactive","canMarkRead":false,
        "question":{"fields":[
            {"type":"text","key":" t ","title":" T ","description":"  desc\n🦀 ","required":false},
            {"type":"singleChoice","key":"s","title":"S","required":true,"allowCustom":false,
             "options":[{"value":" b ","label":" B ","description":"  exact  "},{"value":"a","label":"A"}]},
            {"type":"multipleChoice","key":"m","title":"M","description":" M ","required":false,"allowCustom":true,
             "options":[{"value":"z","label":"Z"},{"value":"y","label":"Y","description":" Y "}]}
        ]},
        "completion":{},"sessionTitle":"  Session 🦀 ","projectContext":{"title":"  Project ","iconText":" 🦀 "},
        "availableActions":["answerQuestion","newTask"]
    })
}

#[test]
fn every_projection_field_moves_losslessly_in_both_boundary_directions() {
    let value = snapshot();
    let wire: wire::ConsumerInboxEntry = serde_json::from_value(value.clone()).unwrap();
    let before = serde_json::to_string(&wire).unwrap();
    let pure = crate::infrastructure::consumer_inbox::entry(wire);
    let result = entry(pure);
    assert_eq!(
        serde_json::to_string(&result).unwrap(),
        before,
        "Includes field order, exact Unicode/whitespace, nullable and omitted fields"
    );
    assert_eq!(serde_json::to_value(result).unwrap(), value);
}

#[test]
fn absent_marker_and_display_optional_fields_keep_wire_omissions_and_nulls() {
    let mut value = snapshot();
    let object = value.as_object_mut().unwrap();
    for key in ["question", "completion", "sessionTitle", "projectContext"] {
        object.remove(key);
    }
    object.insert("sourceRef".into(), serde_json::Value::Null);
    object.insert("readAtMillis".into(), serde_json::Value::Null);
    object.insert("availableActions".into(), json!([]));
    object.insert("state".into(), json!("active"));
    object.insert("canMarkRead".into(), json!(true));
    let wire: wire::ConsumerInboxEntry = serde_json::from_value(value.clone()).unwrap();
    let before = serde_json::to_string(&wire).unwrap();
    let result = entry(crate::infrastructure::consumer_inbox::entry(wire));
    assert_eq!(serde_json::to_string(&result).unwrap(), before);
    assert_eq!(serde_json::to_value(result).unwrap(), value);
}

#[test]
fn partial_source_reference_and_absent_project_icon_preserve_omission() {
    let mut value = snapshot();
    value["sourceRef"] = json!({"sessionId":" s "});
    value["projectContext"] = json!({"title":" Project "});
    let wire: wire::ConsumerInboxEntry = serde_json::from_value(value.clone()).unwrap();
    let result = entry(crate::infrastructure::consumer_inbox::entry(wire));
    assert_eq!(serde_json::to_value(result).unwrap(), value);
}
