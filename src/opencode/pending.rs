//! Native pending-request reader, not AInbox's consumer API or domain model.
//! No replies, external URL fetching, or inference from ordinary message text.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

use super::{OpenCodeClient, ReadError, valid_identifier, validate_session_id};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingRequests {
    pub session_id: String,
    pub forms: Vec<PendingForm>,
    pub permissions: Vec<PendingPermission>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PendingForm {
    pub id: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Map<String, Value>>,
    pub fields: Vec<FormField>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FormField {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<Vec<FieldCondition>>,
    #[serde(flatten)]
    pub kind: FormFieldKind,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum FormFieldKind {
    String {
        #[serde(skip_serializing_if = "Option::is_none")]
        format: Option<StringFormat>,
        #[serde(skip_serializing_if = "Option::is_none")]
        min_length: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_length: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        options: Option<Vec<FormOption>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        custom: Option<bool>,
    },
    Number {
        #[serde(skip_serializing_if = "Option::is_none")]
        minimum: Option<NativeNumber>,
        #[serde(skip_serializing_if = "Option::is_none")]
        maximum: Option<NativeNumber>,
        #[serde(skip_serializing_if = "Option::is_none")]
        default: Option<NativeNumber>,
    },
    Integer {
        #[serde(skip_serializing_if = "Option::is_none")]
        minimum: Option<NativeNumber>,
        #[serde(skip_serializing_if = "Option::is_none")]
        maximum: Option<NativeNumber>,
        #[serde(skip_serializing_if = "Option::is_none")]
        default: Option<NativeNumber>,
    },
    Boolean {
        #[serde(skip_serializing_if = "Option::is_none")]
        default: Option<bool>,
    },
    Multiselect {
        options: Vec<FormOption>,
        #[serde(skip_serializing_if = "Option::is_none")]
        min_items: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_items: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        custom: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        default: Option<Vec<String>>,
    },
    External {
        /// Display-only data. The adapter never fetches this URL.
        url: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StringFormat {
    Email,
    Uri,
    Date,
    DateTime,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum NativeNumber {
    Finite(Number),
    Special(SpecialNumber),
}

#[derive(Debug, Deserialize, Serialize)]
pub enum SpecialNumber {
    Infinity,
    #[serde(rename = "-Infinity")]
    NegativeInfinity,
    NaN,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FormOption {
    pub value: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FieldCondition {
    pub key: String,
    pub op: ConditionOperator,
    pub value: ConditionValue,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConditionOperator {
    Eq,
    Neq,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ConditionValue {
    Text(String),
    Number(Number),
    Boolean(bool),
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PendingPermission {
    pub id: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub action: String,
    pub resources: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<PermissionSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum PermissionSource {
    Tool {
        #[serde(rename = "messageID")]
        message_id: String,
        id: String,
    },
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
}

#[derive(Deserialize)]
struct SessionIdentity {
    id: String,
    location: Option<SessionLocation>,
}

#[derive(Deserialize)]
struct SessionLocation {
    directory: String,
}

impl OpenCodeClient {
    /// Two sequential GETs, not an atomic snapshot or a durable subscription.
    /// A disappearing/answered request must be reconciled before any future reply.
    pub async fn pending_requests(&self, session_id: &str) -> Result<PendingRequests, ReadError> {
        self.read_pending_requests(session_id, None).await
    }

    pub(super) async fn loaded_permission_locations(&self) -> Result<HashSet<String>, ReadError> {
        let locations: Vec<SessionLocation> =
            self.get_json(self.url("api/debug/location")?).await?;
        if locations.iter().any(|entry| entry.directory.is_empty()) {
            return Err(ReadError::InconsistentPendingRequests);
        }
        // These are native Location cache keys, not filesystem identities. Do not
        // resolve symlinks or merge differently cased locations on the client.
        Ok(locations.into_iter().map(|entry| entry.directory).collect())
    }

    pub(super) async fn passive_pending_requests(
        &self,
        session_id: &str,
        locations: &HashSet<String>,
    ) -> Result<PendingRequests, ReadError> {
        self.read_pending_requests(session_id, Some(locations))
            .await
    }

    async fn read_pending_requests(
        &self,
        session_id: &str,
        locations: Option<&HashSet<String>>,
    ) -> Result<PendingRequests, ReadError> {
        validate_session_id(session_id)?;
        self.check_version().await?;
        let session: Envelope<SessionIdentity> = self
            .get_json(self.url(&format!("api/session/{session_id}"))?)
            .await?;
        if session.data.id != session_id {
            return Err(ReadError::InconsistentPendingRequests);
        }
        let read_permissions = match locations {
            None => true,
            Some(locations) => {
                let location = session
                    .data
                    .location
                    .filter(|location| !location.directory.is_empty())
                    .ok_or(ReadError::InconsistentPendingRequests)?;
                locations.contains(&location.directory)
            }
        };
        let forms: Envelope<Vec<PendingForm>> = self
            .get_json(self.url(&format!("api/session/{session_id}/form"))?)
            .await?;
        let mut form_ids = HashSet::new();
        for form in &forms.data {
            let mut field_keys = HashSet::new();
            if form.session_id != session_id
                || !valid_identifier(&form.id, "frm_")
                || !form_ids.insert(&form.id)
                || form.fields.is_empty()
                || form
                    .fields
                    .iter()
                    .any(|field| !field_keys.insert(&field.key))
            {
                return Err(ReadError::InconsistentPendingRequests);
            }
        }
        // Native v2 permissions are owned by the loaded location's in-memory map.
        // Shutdown rejects/clears them; querying an absent map would boot a fresh
        // graph just to return []. Forms are read regardless of location activity.
        // A concurrent native eviction can still race the snapshot and this GET.
        let permissions = if read_permissions {
            self.get_json::<Envelope<Vec<PendingPermission>>>(
                self.url(&format!("api/session/{session_id}/permission"))?,
            )
            .await?
            .data
        } else {
            Vec::new()
        };
        let mut permission_ids = HashSet::new();
        for permission in &permissions {
            if permission.session_id != session_id
                || !valid_identifier(&permission.id, "per")
                || !permission_ids.insert(&permission.id)
            {
                return Err(ReadError::InconsistentPendingRequests);
            }
        }
        Ok(PendingRequests {
            session_id: session_id.to_owned(),
            forms: forms.data,
            permissions,
        })
    }
}
