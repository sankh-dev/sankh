//! `@capture` extraction.

use crate::jq;
use crate::request::CaptureSource;
use crate::runner::Response;
use serde_json::Value;

pub fn extract(
    source: &CaptureSource,
    response: &Response,
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    match source {
        CaptureSource::Status => Ok(response.status.to_string()),
        CaptureSource::Header { name } => response
            .header(name)
            .map(str::to_string)
            .ok_or_else(|| format!("response has no `{name}` header")),
        CaptureSource::Jq { expr } => {
            let outputs = jq::run(expr, &response.body, lookup).map_err(|e| e.to_string())?;
            match outputs.as_slice() {
                [] | [Value::Null] => Err(format!("`{expr}` is null or missing")),
                [Value::String(s)] => Ok(s.clone()),
                [other] => Ok(other.to_string()),
                many => Err(format!(
                    "`{expr}` produced {} values; expected one",
                    many.len()
                )),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp() -> Response {
        Response {
            status: 201,
            headers: vec![("X-Request-Id".into(), "r-1".into())],
            body: br#"{"data":{"token":"t0k3n","id":7,"obj":{"a":1},"items":[1,2]}}"#.to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn extracts_values() {
        let r = resp();
        let jq = |e: &str| CaptureSource::Jq { expr: e.into() };
        assert_eq!(extract(&jq(".data.token"), &r, &|_| None).unwrap(), "t0k3n");
        assert_eq!(extract(&jq(".data.id"), &r, &|_| None).unwrap(), "7");
        assert_eq!(
            extract(&jq(".data.obj"), &r, &|_| None).unwrap(),
            r#"{"a":1}"#
        );
        assert!(extract(&jq(".data.missing"), &r, &|_| None).is_err());
        assert!(extract(&jq(".data.items[]"), &r, &|_| None).is_err());
        assert_eq!(
            extract(
                &CaptureSource::Header {
                    name: "x-request-id".into()
                },
                &r,
                &|_| None
            )
            .unwrap(),
            "r-1"
        );
        assert_eq!(
            extract(&CaptureSource::Status, &r, &|_| None).unwrap(),
            "201"
        );
    }

    #[test]
    fn extracts_from_arrays() {
        let r = Response {
            body: br#"{"data":[{"id":"u_1"},{"id":"u_2"}]}"#.to_vec(),
            ..Default::default()
        };
        let jq = |e: &str| CaptureSource::Jq { expr: e.into() };
        assert_eq!(extract(&jq(".data[0].id"), &r, &|_| None).unwrap(), "u_1");
        let top = Response {
            body: br#"[{"id":"PROD001"}]"#.to_vec(),
            ..Default::default()
        };
        assert_eq!(extract(&jq(".[0].id"), &top, &|_| None).unwrap(), "PROD001");
        assert_eq!(
            extract(&jq(".data"), &r, &|_| None).unwrap(),
            r#"[{"id":"u_1"},{"id":"u_2"}]"#
        );
        assert_eq!(
            extract(
                &jq(".data | map(select(.id == \"u_2\")) | .[0].id"),
                &r,
                &|_| None
            )
            .unwrap(),
            "u_2"
        );
    }
}
