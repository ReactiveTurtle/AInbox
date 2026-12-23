//! Browser-safe projections of the external control contract, not integration internals.
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AdapterStatus {
    pub protocol_version: u8,
    pub instance_id: String,
    pub setup: SetupStatus,
    pub worker: Option<WorkerStatus>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SetupStatus {
    pub core_origin: String,
    pub consumer_id: Option<i64>,
    pub registration: String,
    pub bot: Option<Bot>,
    pub recipient: Option<Recipient>,
    pub pairing_id: Option<String>,
    pub pairing_expires_at: Option<i64>,
    pub candidate: Option<Recipient>,
    pub delivery: Option<Delivery>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bot {
    pub id: i64,
    pub username: String,
    pub name: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Recipient {
    pub user_id: i64,
    pub chat_id: i64,
    pub name: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WorkerStatus {
    pub active: bool,
    pub last_error: Option<ControlError>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Delivery {
    pub enabled: bool,
    pub cutoff_millis: i64,
    pub pending: i64,
    pub sent: i64,
    pub unknown: i64,
    pub rejected: i64,
    pub cleanup: i64,
    pub sending: i64,
    pub send_not_before_millis: i64,
    pub bot_not_before_millis: i64,
    #[serde(default)]
    pub last_test: Option<TestReceipt>,
    #[serde(default)]
    pub replies_enabled: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PairingChallenge {
    pub id: String,
    pub command: String,
    pub bot_username: String,
    pub expires_at: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TestReceipt {
    pub request_id: String,
    pub outcome: TestOutcome,
    pub message_id: Option<i64>,
    pub retry_at_millis: Option<i64>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum TestOutcome {
    Sending,
    Sent,
    Unknown,
    Rejected,
    RateLimited,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ControlError {
    Configuration,
    Unauthorized,
    Forbidden,
    Unavailable,
    InvalidResponse,
    Storage,
    ForeignState,
    AlreadyRunning,
    ContentConflict,
    SetupIncomplete,
    Conflict,
    RegistrationUnknown,
    CredentialMissing,
    PollingConflict,
    PairingExpired,
    RateLimited(i64),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ControlFailure {
    pub error: ControlError,
}

pub(super) fn profile(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

impl SetupStatus {
    pub fn valid_for(&self, core: &str) -> bool {
        self.core_origin == format!("{core}/")
            && matches!(
                self.registration.as_str(),
                "notRegistered" | "registrationUnconfirmed" | "registered"
            )
            && (self.registration == "registered") == self.consumer_id.is_some()
            && self.consumer_id.is_none_or(|id| id > 0)
            && self.recipient.as_ref().is_none_or(Recipient::valid)
            && self.candidate.as_ref().is_none_or(Recipient::valid)
            && self.bot.as_ref().is_none_or(|bot| {
                bot.id > 0
                    && (5..=64).contains(&bot.username.len())
                    && bot
                        .username
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
            && self.pairing_id.as_ref().is_none_or(|id| profile(id))
            && self.pairing_expires_at.is_none_or(|value| value > 0)
            && self.delivery.as_ref().is_none_or(|delivery| {
                [
                    delivery.cutoff_millis,
                    delivery.pending,
                    delivery.sent,
                    delivery.unknown,
                    delivery.rejected,
                    delivery.cleanup,
                    delivery.sending,
                    delivery.send_not_before_millis,
                    delivery.bot_not_before_millis,
                ]
                .into_iter()
                .all(|value| value >= 0)
                    && delivery.last_test.as_ref().is_none_or(TestReceipt::valid)
            })
    }
}

impl Recipient {
    fn valid(&self) -> bool {
        self.user_id > 0 && self.user_id == self.chat_id
    }
}

impl TestReceipt {
    pub fn valid(&self) -> bool {
        !self.request_id.is_empty()
            && self.request_id.len() <= 128
            && self
                .request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            && (self.outcome == TestOutcome::Sent) == self.message_id.is_some()
            && self.message_id.is_none_or(|id| id > 0)
            && (self.outcome == TestOutcome::RateLimited) == self.retry_at_millis.is_some()
            && self.retry_at_millis.is_none_or(|value| value > 0)
    }
}
