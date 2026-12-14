//! Small VK settings adapter. Never expose upstream bodies, token URLs or reqwest errors.
use crate::vk::{Group, Recipient};
use serde_json::{Value, json};

#[derive(Clone)]
pub struct VkApi {
    client: reqwest::Client,
    origin: String,
    fixture: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct VkError {
    pub method: &'static str,
    pub code: Option<i64>,
    pub http: Option<u16>,
    reason: Option<&'static str>,
}
impl VkError {
    fn unavailable(method: &'static str) -> Self {
        Self {
            method,
            code: None,
            http: None,
            reason: None,
        }
    }
    pub fn message(self) -> String {
        let hint = match self.code {
            Some(5 | 27 | 28) => "VK отклонил ключ. Используйте ключ доступа нужного сообщества.",
            Some(7 | 15 | 100) => {
                "Проверьте ID сообщества, право messages, сообщения сообщества и Bots Long Poll/message_new."
            }
            Some(6 | 9 | 29) => "VK ограничил частоту запросов. Повторите проверку позднее.",
            Some(901) => "Разрешите сообщения от сообщества в личном диалоге VK.",
            _ => "VK недоступен или вернул неожиданный ответ. Проверьте подключение сообщества.",
        };
        let hint = self.reason.unwrap_or(hint);
        format!(
            "{hint} [Метод: {}; код VK: {}; HTTP: {}.]",
            self.method,
            self.code
                .map(|n| n.to_string())
                .unwrap_or_else(|| "неизвестен".into()),
            self.http
                .map(|n| n.to_string())
                .unwrap_or_else(|| "неизвестен".into())
        )
    }
}

pub struct Server {
    url: reqwest::Url,
    key: String,
    pub ts: String,
}
pub struct Proof {
    pub code: String,
    pub recipient: Recipient,
    pub sent_at: i64,
}
pub enum Poll {
    Events { ts: String, proofs: Vec<Proof> },
    Reset(String),
    Renew,
    Expired,
}

fn timestamp(value: &Value) -> Option<String> {
    let s = value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|v| v.to_string()))?;
    (!s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_digit())).then_some(s)
}
fn enabled(value: &Value) -> bool {
    value == &Value::Bool(true) || value == &json!(1)
}

impl VkApi {
    pub fn new() -> Result<Self, VkError> {
        Self::build("https://api.vk.com".into(), false)
    }
    /// Explicit isolated-test injection. Deployed CLI always uses new().
    pub fn loopback_fixture(origin: String) -> Result<Self, VkError> {
        let url =
            reqwest::Url::parse(&origin).map_err(|_| VkError::unavailable("configuration"))?;
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || url.port().is_none()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(VkError::unavailable("configuration"));
        }
        Self::build(origin.trim_end_matches('/').into(), true)
    }
    fn build(origin: String, fixture: bool) -> Result<Self, VkError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|_| VkError::unavailable("configuration"))?;
        Ok(Self {
            client,
            origin,
            fixture,
        })
    }
    async fn call(
        &self,
        token: &str,
        method: &'static str,
        mut body: Vec<(&str, String)>,
    ) -> Result<Value, VkError> {
        body.push(("access_token", token.into()));
        body.push(("v", "5.199".into()));
        let response = self
            .client
            .post(format!("{}/method/{method}", self.origin))
            .form(&body)
            .send()
            .await
            .map_err(|_| VkError::unavailable(method))?;
        let http = response.status().as_u16();
        let data: Value = response.json().await.map_err(|_| VkError {
            method,
            code: None,
            http: Some(http),
            reason: None,
        })?;
        if (200..300).contains(&http)
            && data.get("error").is_none()
            && let Some(value) = data.get("response")
        {
            return Ok(value.clone());
        }
        Err(VkError {
            method,
            code: data["error"]["error_code"].as_i64(),
            http: Some(http),
            reason: None,
        })
    }
    pub async fn identify(&self, token: &str, group: i64) -> Result<Group, VkError> {
        let permissions = self
            .call(token, "groups.getTokenPermissions", vec![])
            .await?;
        if !permissions["permissions"].as_array().is_some_and(|items| {
            items
                .iter()
                .any(|p| p["name"] == "messages" && enabled(&p["setting"]))
        }) {
            return Err(VkError {
                method: "groups.getTokenPermissions",
                code: None,
                http: Some(200),
                reason: Some(
                    "У ключа сообщества нет права messages. Выдайте это право в VK и повторите подключение.",
                ),
            });
        }
        let data = self
            .call(
                token,
                "groups.getById",
                vec![("group_ids", group.to_string())],
            )
            .await?;
        let groups = data
            .as_array()
            .or_else(|| data["groups"].as_array())
            .filter(|a| a.len() == 1)
            .ok_or(VkError::unavailable("groups.getById"))?;
        let value = &groups[0];
        if value["id"].as_i64() != Some(group) {
            return Err(VkError::unavailable("groups.getById"));
        }
        let name = value["name"]
            .as_str()
            .filter(|name| !name.trim().is_empty() && name.len() <= 1024)
            .ok_or(VkError::unavailable("groups.getById"))?;
        let settings = self
            .call(
                token,
                "groups.getLongPollSettings",
                vec![("group_id", group.to_string())],
            )
            .await?;
        if !enabled(&settings["is_enabled"])
            || !enabled(&settings["events"]["message_new"])
            || settings["api_version"] != "5.199"
        {
            return Err(VkError {
                method: "groups.getLongPollSettings",
                code: None,
                http: Some(200),
                reason: Some(
                    "Включите Bots Long Poll, событие message_new и версию API 5.199 в настройках VK.",
                ),
            });
        }
        self.server(token, group).await?;
        Ok(Group {
            id: group,
            name: name.into(),
        })
    }
    pub async fn server(&self, token: &str, group: i64) -> Result<Server, VkError> {
        let method = "groups.getLongPollServer";
        let data = self
            .call(token, method, vec![("group_id", group.to_string())])
            .await?;
        let url = reqwest::Url::parse(
            data["server"]
                .as_str()
                .ok_or(VkError::unavailable(method))?,
        )
        .map_err(|_| VkError::unavailable(method))?;
        let trusted = if self.fixture {
            url.origin().ascii_serialization() == self.origin && url.path() == "/longpoll"
        } else {
            url.scheme() == "https"
                && url.port_or_known_default() == Some(443)
                && url
                    .host_str()
                    .is_some_and(|h| h.ends_with(".vk.com") || h.ends_with(".vk.ru"))
        };
        if !trusted
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(VkError::unavailable(method));
        }
        let key = data["key"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .ok_or(VkError::unavailable(method))?;
        Ok(Server {
            url,
            key: key.into(),
            ts: timestamp(&data["ts"]).ok_or(VkError::unavailable(method))?,
        })
    }
    pub async fn poll(&self, server: &Server, cursor: &str, group: i64) -> Result<Poll, VkError> {
        let method = "BotsLongPoll";
        let response = self
            .client
            .get(server.url.clone())
            .query(&[
                ("act", "a_check"),
                ("key", server.key.as_str()),
                ("ts", cursor),
                ("wait", "10"),
            ])
            .send()
            .await
            .map_err(|_| VkError::unavailable(method))?;
        let status = response.status();
        if !status.is_success() {
            return Err(VkError {
                method,
                code: None,
                http: Some(status.as_u16()),
                reason: None,
            });
        }
        let data: Value = response
            .json()
            .await
            .map_err(|_| VkError::unavailable(method))?;
        match data.get("failed").and_then(Value::as_i64) {
            Some(1) => {
                return Ok(Poll::Reset(
                    timestamp(&data["ts"]).ok_or(VkError::unavailable(method))?,
                ));
            }
            Some(2) => return Ok(Poll::Renew),
            Some(3) => return Ok(Poll::Expired),
            Some(_) => return Err(VkError::unavailable(method)),
            None if data.get("failed").is_some() => return Err(VkError::unavailable(method)),
            None => (),
        }
        let ts = timestamp(&data["ts"]).ok_or(VkError::unavailable(method))?;
        let updates = data["updates"]
            .as_array()
            .ok_or(VkError::unavailable(method))?;
        let proofs = updates.iter().filter_map(|u| proof(u, group)).collect();
        Ok(Poll::Events { ts, proofs })
    }
    pub async fn test_message(
        &self,
        token: &str,
        recipient: &Recipient,
        random_id: i32,
    ) -> Result<i64, VkError> {
        let value = self.call(token,"messages.send",vec![("peer_id",recipient.peer_id.to_string()),("message","AInbox: тестовое сообщение. Сообщество и личный получатель подключены. Автодоставка и ответы VK ещё не включены.".into()),("random_id",random_id.to_string()),("dont_parse_links","1".into())]).await?;
        value
            .as_i64()
            .filter(|n| *n > 0)
            .ok_or(VkError::unavailable("messages.send"))
    }
}

fn proof(update: &Value, group: i64) -> Option<Proof> {
    if update["type"] != "message_new" || update["group_id"].as_i64() != Some(group) {
        return None;
    }
    let m = &update["object"]["message"];
    let user = m["from_id"].as_i64()?;
    let peer = m["peer_id"].as_i64()?;
    if !(1..2_000_000_000).contains(&user)
        || peer != user
        || m["out"] != 0
        || m.get("reply_message").is_some_and(|v| !v.is_null())
        || m.get("fwd_messages")
            .is_some_and(|v| !v.as_array().is_some_and(|a| a.is_empty()))
    {
        return None;
    }
    Some(Proof {
        code: m["text"].as_str()?.trim().strip_prefix("/start ")?.into(),
        recipient: Recipient {
            user_id: user,
            peer_id: peer,
        },
        sent_at: m["date"].as_i64()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vk_pairing_proofs_reject_foreign_outgoing_forwarded_and_non_private_messages() {
        let good = json!({"type":"message_new","group_id":123,"object":{"message":{"from_id":42,"peer_id":42,"out":0,"date":10,"text":"/start proof","fwd_messages":[]}}});
        assert_eq!(proof(&good, 123).unwrap().code, "proof");
        assert!(proof(&good, 124).is_none());
        for (key, value) in [
            ("from_id", json!(-1)),
            ("peer_id", json!(2_000_000_001i64)),
            ("out", json!(1)),
            ("reply_message", json!({})),
            ("fwd_messages", json!([{}])),
            ("fwd_messages", json!("invalid")),
            ("text", json!("forward /start proof")),
        ] {
            let mut bad = good.clone();
            bad["object"]["message"][key] = value;
            assert!(proof(&bad, 123).is_none());
        }
    }
}
