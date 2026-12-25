use axum::http::HeaderMap;

use crate::service::ServiceError;

pub(crate) fn bearer(headers: &HeaderMap) -> Result<&str, ServiceError> {
    if headers.contains_key("origin") || headers.contains_key("sec-fetch-site") {
        return Err(ServiceError::Forbidden);
    }
    let authorization = headers.get_all("authorization");
    let mut values = authorization.iter();
    let token = values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(ServiceError::Unauthorized)?;
    if values.next().is_some() {
        return Err(ServiceError::Unauthorized);
    }
    Ok(token)
}
