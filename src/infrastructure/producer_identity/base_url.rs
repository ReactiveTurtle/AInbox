use crate::service::ServiceError;

// Registration reference policy, not the stricter enrolled action-callback policy.
pub(crate) fn normalize_base_url(value: &str) -> Result<String, ServiceError> {
    const INVALID: ServiceError = ServiceError::Invalid(
        "apiBaseUrl must be an absolute HTTPS or loopback HTTP URL without credentials, query or fragment",
    );
    if value.len() > 2048 || value.chars().any(char::is_control) {
        return Err(INVALID);
    }
    let mut url = reqwest::Url::parse(value).map_err(|_| INVALID)?;
    let loopback = url.host_str().is_some_and(|host| {
        let address = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host);
        host.eq_ignore_ascii_case("localhost")
            || address
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if url.host().is_none()
        || !(url.scheme() == "https" || url.scheme() == "http" && loopback)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(INVALID);
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_base_is_a_reference_not_an_unrestricted_callback_or_secret_container() {
        assert_eq!(
            normalize_base_url("https://example.test/api").unwrap(),
            "https://example.test/api/"
        );
        for value in [
            "http://127.0.0.1:123/api",
            "http://[::1]:123/",
            "http://localhost:123/",
        ] {
            assert!(normalize_base_url(value).is_ok());
        }
        for value in [
            "file:///C:/data",
            "/relative",
            "http://example.test/",
            "https://user:secret@example.test/",
            "https://example.test/?token=secret",
            "https://example.test/#secret",
            "https://example.test/\n",
        ] {
            assert!(normalize_base_url(value).is_err());
        }
    }

    #[test]
    fn existing_parser_keeps_reference_normalization_and_boundary_cases() {
        for (input, expected) in [
            ("HTTPS://EXAMPLE.test:443/a/../b", "https://example.test/b/"),
            ("http://LOCALHOST:123/api", "http://localhost:123/api/"),
            ("http://127.2.3.4:123/api", "http://127.2.3.4:123/api/"),
            ("http://[::1]:123/api", "http://[::1]:123/api/"),
            ("https://example.test/a%20b", "https://example.test/a%20b/"),
        ] {
            assert_eq!(normalize_base_url(input).unwrap(), expected);
        }
        for value in [
            "https://user@example.test/",
            "https://:secret@example.test/",
            "https://example.test/?",
            "https://example.test/#",
            "http://[::2]/",
            "https://example.test/a\0b",
            "https://example.test/a\tb",
        ] {
            assert!(normalize_base_url(value).is_err());
        }
        let max = format!("https://example.test/{}", "a".repeat(2027));
        assert_eq!(max.len(), 2048);
        assert!(normalize_base_url(&max).is_ok());
        assert!(normalize_base_url(&(max + "a")).is_err());
    }
}
