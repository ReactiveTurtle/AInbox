use crate::service::ServiceError;

pub(crate) fn callback_base(value: &str) -> Result<(), ServiceError> {
    let url = reqwest::Url::parse(value).map_err(|_| {
        ServiceError::Invalid("Callback requires an explicit IPv4 loopback HTTP root")
    })?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || url.as_str() != value
    {
        return Err(ServiceError::Invalid(
            "Callback requires an explicit IPv4 loopback HTTP root",
        ));
    }
    Ok(())
}
