//! Read-only adapter for the native OpenCode 2.x HTTP contract.

mod anchored_completion;
mod events;
mod observation;
pub mod pending;

pub use anchored_completion::{AnchorRejection, AnchoredCompletion};
pub use events::{CompletedExecution, CompletionSubscription};

use std::{collections::HashSet, error::Error, fmt, net::IpAddr, time::Duration};

use futures_util::{StreamExt, stream};
use reqwest::{StatusCode, Url, redirect};
use serde::{Deserialize, de::DeserializeOwned};

use crate::latest_reply::{ExecutionOutcome, LatestReply, ReplySelector, TimelineEntry};

#[derive(Clone)]
pub struct OpenCodeClient {
    http: reqwest::Client,
    base_url: Url,
    password: Option<String>,
}

impl OpenCodeClient {
    /// Session routes are global by ID; /api/form and /api/permission/request
    /// without a location only cover the server's default directory.
    pub async fn interactions(
        &self,
        sessions: &[String],
    ) -> Result<(Vec<String>, Vec<serde_json::Value>), ReadError> {
        self.read_interactions(sessions, None).await
    }

    /// Background reconciliation must not boot old locations just to list their
    /// absent in-memory permissions. Explicit addressed reads keep their contract.
    pub async fn passive_interactions(
        &self,
        sessions: &[String],
    ) -> Result<(Vec<String>, Vec<serde_json::Value>), ReadError> {
        if sessions.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        for session in sessions {
            validate_session_id(session)?;
        }
        self.check_version().await?;
        // One native cache snapshot per pass, not another request per historical
        // session. Failure must not become an empty successful reconciliation.
        let locations = self.loaded_permission_locations().await?;
        self.read_interactions(sessions, Some(&locations)).await
    }

    async fn read_interactions(
        &self,
        sessions: &[String],
        locations: Option<&HashSet<String>>,
    ) -> Result<(Vec<String>, Vec<serde_json::Value>), ReadError> {
        // Reconcile only successfully read sessions. A deleted/missing location in
        // one selected session must not block all other projects or close its requests.
        let pending: Vec<_> = stream::iter(sessions.iter().cloned())
            .map(|session| async move {
                let result = match locations {
                    Some(locations) => self.passive_pending_requests(&session, locations).await,
                    None => self.pending_requests(&session).await,
                };
                (session, result)
            })
            .buffered(8)
            .collect()
            .await;
        let mut out = Vec::new();
        let mut observed = Vec::new();
        let mut failures = 0;
        let mut first_error = None;
        for (session, requests) in pending {
            let requests = match requests {
                Ok(requests) => requests,
                Err(error) => {
                    failures += 1;
                    first_error.get_or_insert_with(|| error.to_string());
                    continue;
                }
            };
            observed.push(session);
            for form in requests.forms {
                let mut form = serde_json::to_value(form)
                    .map_err(|_| ReadError::InconsistentPendingRequests)?;
                form["kind"] = "form".into();
                out.push(form);
            }
            for permission in requests.permissions {
                let mut permission = serde_json::to_value(permission)
                    .map_err(|_| ReadError::InconsistentPendingRequests)?;
                permission["kind"] = "permission".into();
                out.push(permission);
            }
        }
        if let Some(error) = first_error {
            // Display is explicitly redacted; never Debug-print reqwest errors or payloads.
            eprintln!(
                "AInbox: {failures} pending session(s) unread; preserving their state ({error})"
            );
        }
        Ok((observed, out))
    }
    pub async fn answer(
        &self,
        session: &str,
        kind: &str,
        id: &str,
        value: serde_json::Value,
    ) -> Result<(), ReadError> {
        validate_session_id(session)?;
        let path = match kind {
            "form" => format!("api/session/{session}/form/{id}/reply"),
            "permission" => format!("api/session/{session}/permission/{id}/reply"),
            _ => return Err(ReadError::InconsistentPendingRequests),
        };
        let mut q = self
            .http
            .post(self.url(&path)?)
            .json(&value)
            .timeout(Duration::from_secs(15));
        if let Some(p) = &self.password {
            q = q.basic_auth("opencode", Some(p));
        }
        let r = q.send().await.map_err(ReadError::Transport)?;
        if !r.status().is_success() {
            return Err(ReadError::Http(r.status()));
        }
        Ok(())
    }
    pub fn origin(&self) -> &str {
        self.base_url.as_str()
    }
    /// The password is kept in memory only and never included in URLs or errors.
    pub fn new(server_url: &str, password: Option<&str>) -> Result<Self, ReadError> {
        let base_url = Url::parse(server_url).map_err(|_| ReadError::InvalidServer)?;
        let loopback = base_url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        if !matches!(base_url.scheme(), "http" | "https")
            || (base_url.scheme() == "http" && !loopback)
            || !base_url.username().is_empty()
            || base_url.password().is_some()
            || base_url.query().is_some()
            || base_url.fragment().is_some()
            || base_url.path() != "/"
        {
            return Err(ReadError::InvalidServer);
        }

        let mut builder = reqwest::Client::builder()
            .user_agent(concat!(
                env!("CARGO_PKG_NAME"),
                "/",
                env!("CARGO_PKG_VERSION")
            ))
            .connect_timeout(Duration::from_secs(5))
            .redirect(redirect::Policy::none());
        if loopback {
            builder = builder.no_proxy();
        }

        Ok(Self {
            http: builder.build().map_err(ReadError::Transport)?,
            base_url,
            password: password.map(str::to_owned),
        })
    }

    pub async fn latest_reply(&self, session_id: &str) -> Result<Option<LatestReply>, ReadError> {
        validate_session_id(session_id)?;
        self.check_version().await?;

        let mut selector = ReplySelector::default();
        let mut cursor: Option<String> = None;
        let mut seen_cursors = HashSet::new();
        loop {
            let mut url = self.url(&format!("api/session/{session_id}/message"))?;
            {
                let mut query = url.query_pairs_mut();
                query.append_pair("limit", "50");
                if let Some(cursor) = &cursor {
                    query.append_pair("cursor", cursor);
                } else {
                    query.append_pair("order", "desc");
                }
            }

            let page: MessagePage = self.get_json(url).await?;
            for message in page.data {
                selector.push(message.into_entry());
                if selector.is_finished() {
                    return Ok(selector.into_reply());
                }
            }

            match page.cursor.next {
                Some(next) if seen_cursors.insert(next.clone()) => cursor = Some(next),
                Some(_) => return Err(ReadError::RepeatedCursor),
                None => return Ok(None),
            }
        }
    }

    pub async fn sessions(&self) -> Result<serde_json::Value, ReadError> {
        self.check_version().await?;
        self.get_json(self.url("api/session?limit=100&order=desc")?)
            .await
    }
    pub async fn context(&self, id: &str) -> Result<(String, String, String), ReadError> {
        validate_session_id(id)?;
        let v: serde_json::Value = self
            .get_json(self.url(&format!("api/session/{id}"))?)
            .await?;
        let d = &v["data"];
        if d["id"] != id {
            return Err(ReadError::InconsistentReply);
        }
        Ok((
            d["title"].as_str().unwrap_or(id).to_owned(),
            d["location"]["directory"]
                .as_str()
                .unwrap_or("неизвестен")
                .to_owned(),
            d["agent"].as_str().unwrap_or("OpenCode").to_owned(),
        ))
    }
    pub async fn reply(&self, session: &str, id: &str, text: &str) -> Result<(), ReadError> {
        validate_session_id(session)?;
        let u = self.url(&format!("api/session/{session}/prompt"))?;
        let mut r = self
            .http
            .post(u)
            .json(&serde_json::json!({"id":id,"text":text}));
        if let Some(p) = &self.password {
            r = r.basic_auth("opencode", Some(p));
        }
        let r = r
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(ReadError::Transport)?;
        if !r.status().is_success() {
            return Err(ReadError::Http(r.status()));
        }
        Ok(())
    }
    /// Reconcile an uncertain prompt by its service-generated ID; never infer it
    /// from text or the latest active session and never re-post it blindly.
    pub async fn prompt_received(&self, session: &str, id: &str) -> Result<bool, ReadError> {
        validate_session_id(session)?;
        if !valid_identifier(id, "msg_") {
            return Err(ReadError::InconsistentReply);
        }
        match self
            .get_json::<serde_json::Value>(
                self.url(&format!("api/session/{session}/message/{id}"))?,
            )
            .await
        {
            Ok(v) => {
                return Ok(v["data"]["id"] == id
                    && v["data"]["sessionID"] == session
                    && v["data"]["type"] == "user");
            }
            Err(ReadError::Http(status)) if status == reqwest::StatusCode::NOT_FOUND => {}
            Err(e) => return Err(e),
        }
        let v: serde_json::Value = self
            .get_json(self.url(&format!("api/session/{session}/inbox"))?)
            .await?;
        Ok(v["data"]
            .as_array()
            .ok_or(ReadError::InconsistentReply)?
            .iter()
            .any(|v| v["id"] == id && v["sessionID"] == session && v["type"] == "user"))
    }
    pub async fn all_sessions(&self) -> Result<Vec<String>, ReadError> {
        self.check_version().await?;
        let mut result = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
            let mut u = self.url("api/session")?;
            u.query_pairs_mut().append_pair("limit", "100");
            if let Some(c) = &cursor {
                u.query_pairs_mut().append_pair("cursor", c);
            } else {
                u.query_pairs_mut().append_pair("order", "desc");
            }
            let page: serde_json::Value = self.get_json(u).await?;
            for s in page["data"]
                .as_array()
                .ok_or(ReadError::InconsistentReply)?
            {
                let id = s["id"].as_str().ok_or(ReadError::InconsistentReply)?;
                validate_session_id(id)?;
                if s["time"]["archived"].is_null() {
                    result.push(id.to_owned());
                }
            }
            match page["cursor"]["next"].as_str() {
                Some(c) if seen.insert(c.to_owned()) => cursor = Some(c.to_owned()),
                Some(_) => return Err(ReadError::RepeatedCursor),
                None => break,
            }
        }
        Ok(result)
    }
    fn url(&self, path: &str) -> Result<Url, ReadError> {
        self.base_url
            .join(path)
            .map_err(|_| ReadError::InvalidServer)
    }

    async fn check_version(&self) -> Result<(), ReadError> {
        let info: ServerInfo = self.get_json(self.url("api/info")?).await?;
        if info.version.split('.').next() != Some("2") {
            return Err(ReadError::UnsupportedVersion);
        }
        Ok(())
    }

    fn request(&self, url: Url) -> reqwest::RequestBuilder {
        let mut request = self.http.get(url);
        if let Some(password) = &self.password {
            request = request.basic_auth("opencode", Some(password));
        }
        request
    }

    async fn get_json<T: DeserializeOwned>(&self, url: Url) -> Result<T, ReadError> {
        let response = self
            .request(url)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(ReadError::Transport)?;
        if !response.status().is_success() {
            // Do not expose response bodies: they can contain private session data.
            return Err(ReadError::Http(response.status()));
        }
        response.json().await.map_err(ReadError::Transport)
    }
}

fn valid_identifier(value: &str, prefix: &str) -> bool {
    value.starts_with(prefix)
        && value.len() > prefix.len()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn validate_session_id(session_id: &str) -> Result<(), ReadError> {
    if valid_identifier(session_id, "ses_") {
        Ok(())
    } else {
        Err(ReadError::InvalidSession)
    }
}

#[derive(Debug)]
pub enum ReadError {
    InvalidServer,
    InvalidSession,
    InvalidMessage,
    UnsupportedVersion,
    Http(StatusCode),
    Transport(reqwest::Error),
    RepeatedCursor,
    MissingCompletionContext,
    EventSetupTimeout,
    InvalidEventStream,
    StreamClosed,
    InconsistentReply,
    InconsistentPendingRequests,
    ChangedObservation,
    CompletionHistoryLimit,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidServer => f.write_str(
                "Use an HTTPS server origin or loopback HTTP, without credentials, path, query or fragment",
            ),
            Self::InvalidSession => f.write_str("Provide an explicit valid ses_ session identifier"),
            Self::InvalidMessage => f.write_str("Provide an explicit valid msg_ message identifier"),
            Self::UnsupportedVersion => f.write_str("This slice supports the native OpenCode 2.x API only"),
            Self::Http(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                f.write_str("OpenCode denied access; check AINBOX_OPENCODE_PASSWORD")
            }
            Self::Http(StatusCode::NOT_FOUND) => {
                f.write_str("The session or required OpenCode endpoint was not found")
            }
            Self::Http(status) => write!(f, "OpenCode returned HTTP {}", status.as_u16()),
            Self::Transport(error) if error.is_timeout() => f.write_str("OpenCode request timed out"),
            Self::Transport(error) if error.is_connect() => f.write_str("Cannot connect to OpenCode"),
            Self::Transport(error) if error.is_decode() => {
                f.write_str("OpenCode returned an unsupported or malformed response")
            }
            Self::Transport(_) => f.write_str("Could not initialize HTTP or read the OpenCode response"),
            Self::RepeatedCursor => f.write_str("OpenCode repeated a pagination cursor; reading stopped"),
            Self::MissingCompletionContext => f.write_str("The final step was not observed; cannot safely link this completion to a reply"),
            Self::EventSetupTimeout => f.write_str("Timed out establishing the OpenCode event subscription"),
            Self::InvalidEventStream => f.write_str("OpenCode returned an invalid or reset event stream; no automatic replay was attempted"),
            Self::StreamClosed => f.write_str("OpenCode event stream closed; missed events cannot be replayed by this command"),
            Self::InconsistentReply => f.write_str("OpenCode reply did not match the selected session/completion"),
            Self::InconsistentPendingRequests => f.write_str("OpenCode returned inconsistent pending requests; no partial snapshot was returned"),
            Self::ChangedObservation => f.write_str("OpenCode session changed during reconciliation; retry without publishing a partial observation"),
            Self::CompletionHistoryLimit => f.write_str("The completion anchor was not reached within the history read limit; no completion was selected"),
        }
    }
}

impl Error for ReadError {}

#[derive(Deserialize)]
struct ServerInfo {
    version: String,
}

#[derive(Deserialize)]
struct MessagePage {
    data: Vec<Message>,
    cursor: Cursor,
}

#[derive(Deserialize)]
struct Cursor {
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Message {
    #[serde(rename = "assistant")]
    Assistant {
        id: String,
        time: MessageTime,
        finish: Option<String>,
        content: Vec<Part>,
        error: Option<serde::de::IgnoredAny>,
    },
    #[serde(rename = "idle")]
    Idle { outcome: Outcome },
    #[serde(rename = "user")]
    User,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct MessageTime {
    completed: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Succeeded,
    Failed,
    Interrupted,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Part {
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(other)]
    Other,
}

impl Message {
    fn into_entry(self) -> TimelineEntry {
        match self {
            Self::Assistant {
                id,
                time,
                finish,
                content,
                error,
            } if time.completed.is_some()
                && finish.as_deref() == Some("stop")
                && error.is_none() =>
            {
                let text = content
                    .into_iter()
                    .filter_map(|part| match part {
                        Part::Text { text } => Some(text),
                        Part::Other => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                TimelineEntry::FinalReply(LatestReply {
                    message_id: id,
                    text,
                })
            }
            Self::Idle { outcome } => TimelineEntry::ExecutionFinished(match outcome {
                Outcome::Succeeded => ExecutionOutcome::Succeeded,
                Outcome::Failed => ExecutionOutcome::Failed,
                Outcome::Interrupted => ExecutionOutcome::Interrupted,
                Outcome::Unknown => ExecutionOutcome::Unknown,
            }),
            Self::User => TimelineEntry::UserInput,
            _ => TimelineEntry::Other,
        }
    }
}
