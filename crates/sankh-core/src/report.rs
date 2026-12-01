//! Run summaries and machine-readable reports.

use crate::diag::ErrorKind;
use crate::runner::{Outcome, RequestResult};
use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Summary {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub errors: usize,
    pub cancelled: usize,
    pub skipped: usize,
    pub duration_ms: f64,
}

impl Summary {
    pub fn of(results: &[RequestResult]) -> Summary {
        let mut s = Summary {
            total: results.len(),
            ..Default::default()
        };
        for r in results {
            match r.outcome {
                Outcome::Passed => s.passed += 1,
                Outcome::Failed => s.failed += 1,
                Outcome::Error => s.errors += 1,
                Outcome::Cancelled => s.cancelled += 1,
                Outcome::Skipped => s.skipped += 1,
            }
            s.duration_ms += r.duration_ms;
        }
        s
    }

    pub fn success(&self) -> bool {
        self.failed == 0 && self.errors == 0 && self.cancelled == 0
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FolderSummary {
    pub path: String,
    #[serde(flatten)]
    pub summary: Summary,
}

/// One summary per folder, in the order folders first appear. The collection
/// root is an empty `path`.
pub fn folder_summaries(results: &[RequestResult]) -> Vec<FolderSummary> {
    let mut order: Vec<String> = Vec::new();
    for r in results {
        let folder = r
            .path
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_default();
        if !order.iter().any(|name| name == &folder) {
            order.push(folder);
        }
    }
    order
        .into_iter()
        .map(|path| {
            let owned: Vec<RequestResult> = results
                .iter()
                .filter(|r| folder_of(&r.path) == path)
                .cloned()
                .collect();
            FolderSummary {
                path,
                summary: Summary::of(&owned),
            }
        })
        .collect()
}

fn folder_of(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
        .unwrap_or_default()
}

#[derive(Serialize)]
struct JsonReport<'a> {
    collection: &'a str,
    summary: Summary,
    folders: Vec<FolderSummary>,
    results: Vec<RequestResult>,
}

pub fn json(collection: &str, results: &[RequestResult]) -> String {
    let summary = Summary::of(results);
    let folders = folder_summaries(results);
    let results = results
        .iter()
        .cloned()
        .map(|mut r| {
            if let Some(resp) = r.response.as_mut() {
                resp.body_base64 = None;
            }
            r
        })
        .collect();
    serde_json::to_string_pretty(&JsonReport {
        collection,
        summary,
        folders,
        results,
    })
    .unwrap_or_default()
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\n' | '\r' | '\t') => {}
            c => out.push(c),
        }
    }
    out
}

/// JUnit XML: one test suite per folder, one test case per request.
pub fn junit(collection: &str, results: &[RequestResult]) -> String {
    let mut suites: Vec<(String, Vec<&RequestResult>)> = Vec::new();
    for r in results {
        let folder = r
            .path
            .rsplit_once('/')
            .map(|(f, _)| f)
            .unwrap_or("")
            .to_string();
        match suites.iter_mut().find(|(f, _)| *f == folder) {
            Some((_, list)) => list.push(r),
            None => suites.push((folder, vec![r])),
        }
    }
    let total = Summary::of(results);
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<testsuites name=\"{}\" tests=\"{}\" failures=\"{}\" errors=\"{}\" time=\"{:.3}\">\n",
        xml_escape(collection),
        total.total,
        total.failed,
        total.errors,
        total.duration_ms / 1000.0
    ));
    for (folder, list) in suites {
        let owned: Vec<RequestResult> = list.iter().map(|r| (*r).clone()).collect();
        let s = Summary::of(&owned);
        let name = if folder.is_empty() {
            collection.to_string()
        } else {
            folder
        };
        out.push_str(&format!(
            "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{}\" errors=\"{}\" time=\"{:.3}\">\n",
            xml_escape(&name),
            s.total,
            s.failed,
            s.errors,
            s.duration_ms / 1000.0
        ));
        for r in list {
            out.push_str(&format!(
                "    <testcase name=\"{}\" classname=\"{}\" time=\"{:.3}\"",
                xml_escape(&r.name),
                xml_escape(&r.path),
                r.duration_ms / 1000.0
            ));
            let details = failure_details(r);
            match r.outcome {
                Outcome::Passed => out.push_str(" />\n"),
                Outcome::Failed => out.push_str(&format!(
                    ">\n      <failure message=\"{}\">{}</failure>\n    </testcase>\n",
                    xml_escape(details.lines().next().unwrap_or("failed")),
                    xml_escape(&details)
                )),
                Outcome::Error => out.push_str(&format!(
                    ">\n      <error message=\"{}\">{}</error>\n    </testcase>\n",
                    xml_escape(details.lines().next().unwrap_or("error")),
                    xml_escape(&details)
                )),
                Outcome::Cancelled => {
                    out.push_str(">\n      <skipped message=\"cancelled\" />\n    </testcase>\n")
                }
                Outcome::Skipped => {
                    let message = r.error.as_deref().unwrap_or("skipped");
                    out.push_str(&format!(
                        ">\n      <skipped message=\"{}\" />\n    </testcase>\n",
                        xml_escape(message)
                    ));
                }
            }
        }
        out.push_str("  </testsuite>\n");
    }
    out.push_str("</testsuites>\n");
    out
}

/// The process exit code for a run: 0 when everything passed, else the
/// code of the worst failure (parse or config 2, transport 3, assertion 1).
pub fn exit_code(results: &[RequestResult]) -> u8 {
    let kinds: Vec<ErrorKind> = results.iter().filter_map(|r| r.failure_kind()).collect();
    if kinds
        .iter()
        .any(|k| matches!(k, ErrorKind::Parse | ErrorKind::Config))
    {
        ErrorKind::Config.exit_code()
    } else if kinds.contains(&ErrorKind::Transport) {
        ErrorKind::Transport.exit_code()
    } else if kinds.is_empty() {
        0
    } else {
        ErrorKind::Assertion.exit_code()
    }
}

pub fn failure_details(r: &RequestResult) -> String {
    let mut lines: Vec<String> = r
        .assertions
        .iter()
        .filter(|a| !a.passed)
        .map(|a| format!("{}: {}", a.label, a.message.as_deref().unwrap_or("failed")))
        .collect();
    if let Some(e) = &r.error {
        lines.push(e.clone());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::ResponseView;

    #[test]
    fn json_report_omits_image_data() {
        let mut result = RequestResult::new("logo.sh".into(), "logo".into());
        result.response = Some(ResponseView {
            status: 200,
            version: "HTTP/1.1".into(),
            time_ms: 1.0,
            ttfb_ms: None,
            size: 3,
            url: "http://x/logo.png".into(),
            headers: Vec::new(),
            body: "<3 bytes of binary data>".into(),
            body_truncated: false,
            body_capped: false,
            body_binary: true,
            sha256: None,
            body_base64: Some("AAAA".into()),
            redirects: Vec::new(),
        });
        let out = json("api", &[result]);
        assert!(!out.contains("body_base64"));
        assert!(out.contains("binary data"));
    }

    #[test]
    fn exit_codes_follow_the_worst_failure() {
        let with = |outcome, kind| {
            let mut r = RequestResult::new("a.sh".into(), "a".into());
            r.outcome = outcome;
            r.error_kind = kind;
            r
        };
        let ok = with(Outcome::Passed, None);
        let assertion = with(Outcome::Failed, Some(ErrorKind::Assertion));
        let transport = with(Outcome::Error, Some(ErrorKind::Transport));
        let config = with(Outcome::Error, Some(ErrorKind::Config));
        assert_eq!(exit_code(std::slice::from_ref(&ok)), 0);
        assert_eq!(exit_code(&[ok.clone(), assertion.clone()]), 1);
        assert_eq!(exit_code(&[assertion.clone(), transport.clone()]), 3);
        assert_eq!(exit_code(&[transport, config, assertion]), 2);
    }

    #[test]
    fn folder_totals_keep_first_seen_order() {
        let mut root = RequestResult::new("list.sh".into(), "list".into());
        root.outcome = Outcome::Passed;
        let mut nested = RequestResult::new("pets/create.sh".into(), "create".into());
        nested.outcome = Outcome::Skipped;
        let folders = folder_summaries(&[nested.clone(), root.clone(), nested]);
        assert_eq!(folders[0].path, "pets");
        assert_eq!(folders[0].summary.skipped, 2);
        assert_eq!(folders[1].path, "");
        assert_eq!(folders[1].summary.passed, 1);
        let out = json("api", &[root]);
        assert!(out.contains("\"folders\""));
        assert!(out.contains("\"path\": \"\""));
    }
}
