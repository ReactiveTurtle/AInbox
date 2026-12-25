//! Narrow authenticated Bot transport; no remote Consumer or arbitrary callback access.
use crate::{Error, http, setup::BotIdentity};
use reqwest::Url;
use serde::{Deserialize, Serialize};

pub(crate) fn valid_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(crate) fn valid_key(value: &str) -> bool {
    value.strip_prefix("ainbox_device_").is_some_and(valid_id)
}
pub(crate) fn origin(value: &str) -> Result<Url, Error> {
    let url = Url::parse(value).map_err(|_| Error::Configuration)?;
    if url.scheme() != "https"
        && !(url.scheme() == "http" && url.host_str() == Some("127.0.0.1") && url.port().is_some())
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Configuration);
    }
    Ok(url)
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Binding {
    pub origin: String,
    pub device_id: String,
    pub label: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Identity {
    protocol_version: u8,
    device_id: String,
    label: String,
    bot: BotIdentity,
}
pub(crate) async fn connect(
    origin_value: &str,
    key: &str,
) -> Result<(Binding, BotIdentity), Error> {
    if !valid_key(key) {
        return Err(Error::Configuration);
    }
    let base = origin(origin_value)?;
    let response = http::client()?
        .get(base.join("v1/device").map_err(|_| Error::Configuration)?)
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    if response.status().as_u16() == 401 {
        return Err(Error::Unauthorized);
    }
    if !response.status().is_success() {
        return Err(Error::Unavailable);
    }
    let identity: Identity = http::decode(response, 16384).await?;
    if identity.protocol_version != 1
        || !valid_id(&identity.device_id)
        || !super::hub::valid_label(&identity.label)
        || identity.bot.id <= 0
    {
        return Err(Error::InvalidResponse);
    }
    Ok((
        Binding {
            origin: base.to_string(),
            device_id: identity.device_id,
            label: identity.label,
        },
        identity.bot,
    ))
}
