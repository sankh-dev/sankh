//! Downloads one import document from an `http` or `https` URL.
//!
//! Each redirect is checked the same way as the original URL. Nothing inside
//! the document (a `$ref`, a link, a script) is fetched.

use crate::http::HostPolicy;
use crate::http::client::{ClientKey, build};
use crate::import::ImportError;
use crate::parse::spec::HttpVersion;
use std::net::IpAddr;
use std::time::Duration;
use url::Url;

/// Same cap as an uploaded import body.
pub const MAX_DOCUMENT_BYTES: usize = 32 * 1024 * 1024;

const MAX_REDIRECTS: usize = 5;
const TIMEOUT: Duration = Duration::from_secs(20);

/// Fetches `raw` and returns the response body as UTF-8 text.
///
/// `policy` is the server's `--allow-target` / `--deny-target` list. The CLI
/// passes none. Link-local addresses are always refused, including
/// `169.254.169.254`.
pub async fn fetch_text(raw: &str, policy: Option<&HostPolicy>) -> Result<String, ImportError> {
    fetch_limited(raw, policy, MAX_DOCUMENT_BYTES).await
}

async fn fetch_limited(
    raw: &str,
    policy: Option<&HostPolicy>,
    max_bytes: usize,
) -> Result<String, ImportError> {
    let client = import_client()?;
    let mut current = vet(raw, policy).await?;
    let mut redirects = 0;
    loop {
        let response = client
            .get(current.clone())
            .timeout(TIMEOUT)
            .header(reqwest::header::USER_AGENT, "sankh")
            .header(
                reqwest::header::ACCEPT,
                "application/json, application/yaml, text/yaml, text/plain, */*",
            )
            .send()
            .await
            .map_err(|e| invalid(format!("fetching {}: {e}", show(&current))))?;
        if response.status().is_redirection() {
            if redirects == MAX_REDIRECTS {
                return Err(invalid(format!(
                    "too many redirects fetching {}",
                    show(&current)
                )));
            }
            redirects += 1;
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    invalid(format!(
                        "{} redirected without a Location header",
                        show(&current)
                    ))
                })?;
            let next = current
                .join(location)
                .map_err(|e| invalid(format!("invalid redirect: {e}")))?;
            current = vet(next.as_str(), policy).await?;
            continue;
        }
        let status = response.status();
        if !status.is_success() {
            return Err(invalid(format!("{} returned {status}", show(&current))));
        }
        let bytes = read_limited(response, max_bytes).await?;
        return String::from_utf8(bytes).map_err(|_| invalid("document is not UTF-8".into()));
    }
}

async fn vet(raw: &str, policy: Option<&HostPolicy>) -> Result<Url, ImportError> {
    let url = Url::parse(raw.trim()).map_err(|e| invalid(format!("invalid URL: {e}")))?;
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err(invalid("only http and https URLs can be imported".into())),
    }
    let Some(host) = url.host_str() else {
        return Err(invalid("URL has no host".into()));
    };
    if let Some(policy) = policy {
        policy.check(&url).map_err(invalid)?;
    }
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = host.parse::<IpAddr>() {
        reject_link_local(&url, ip)?;
        return Ok(url);
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let addresses = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| invalid(format!("cannot resolve {host}: {e}")))?;
    let mut saw = false;
    for address in addresses {
        saw = true;
        reject_link_local(&url, address.ip())?;
    }
    if !saw {
        return Err(invalid(format!("cannot resolve {host}")));
    }
    Ok(url)
}

fn reject_link_local(url: &Url, ip: IpAddr) -> Result<(), ImportError> {
    if is_link_local(ip) {
        Err(invalid(format!(
            "{} resolves to {ip}, a link-local address, and cannot be imported",
            show(url)
        )))
    } else {
        Ok(())
    }
}

fn is_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.to_ipv4_mapped().is_some_and(|v4| v4.is_link_local()) || v6.is_unicast_link_local()
        }
    }
}

fn show(url: &Url) -> String {
    let mut clean = url.clone();
    let _ = clean.set_password(None);
    let _ = clean.set_username("");
    clean.to_string()
}

fn import_client() -> Result<reqwest::Client, ImportError> {
    build(&ClientKey {
        insecure: false,
        compressed: true,
        http: HttpVersion::Auto,
        proxy: None,
        noproxy: None,
        env_proxy: true,
        ca_cert: None,
        client_cert: None,
        client_key: None,
        resolve: Vec::new(),
        connect_timeout: Some(Duration::from_secs(10)),
    })
    .map_err(invalid)
}

async fn read_limited(mut response: reqwest::Response, max: usize) -> Result<Vec<u8>, ImportError> {
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Err(invalid("document is larger than 32 MB".into()));
    }
    let mut buf = Vec::new();
    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|e| invalid(format!("reading document: {e}")))?;
        let Some(chunk) = chunk else {
            break;
        };
        if buf.len().saturating_add(chunk.len()) > max {
            return Err(invalid("document is larger than 32 MB".into()));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn invalid(message: String) -> ImportError {
    ImportError::Invalid(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_non_http_and_link_local_targets() {
        let err = fetch_text("file:///etc/passwd", None).await.unwrap_err();
        assert!(err.to_string().contains("http and https"), "{err}");

        let err = fetch_text("http://169.254.169.254/latest/meta-data", None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("link-local"), "{err}");

        let err = fetch_text("http://[fe80::1]/", None).await.unwrap_err();
        assert!(err.to_string().contains("link-local"), "{err}");
    }

    #[tokio::test]
    async fn fetches_and_follows_a_redirect() {
        let server = httpmock::MockServer::start();
        let body = "{\"openapi\":\"3.0.3\"}";
        server.mock(|when, then| {
            when.method("GET").path("/openapi.json");
            then.status(200).body(body);
        });
        server.mock(|when, then| {
            when.method("GET").path("/old");
            then.status(302).header("Location", "/openapi.json");
        });

        let text = fetch_text(&server.url("/old"), None).await.unwrap();
        assert_eq!(text, body);
    }

    #[tokio::test]
    async fn refuses_a_redirect_to_link_local_and_an_oversized_document() {
        let server = httpmock::MockServer::start();
        server.mock(|when, then| {
            when.path("/meta");
            then.status(302)
                .header("Location", "http://169.254.169.254/latest");
        });
        let err = fetch_text(&server.url("/meta"), None).await.unwrap_err();
        assert!(err.to_string().contains("link-local"), "{err}");

        server.mock(|when, then| {
            when.path("/big");
            then.status(200).body("hello");
        });
        let err = fetch_limited(&server.url("/big"), None, 4)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("32 MB"), "{err}");
    }

    #[tokio::test]
    async fn honors_the_host_policy() {
        let server = httpmock::MockServer::start();
        let policy = HostPolicy {
            allow: vec![],
            deny: vec!["127.0.0.1".into()],
        };
        let err = fetch_text(&server.url("/x"), Some(&policy))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("blocked"), "{err}");
    }
}
