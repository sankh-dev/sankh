//! The `#` header block: `@` annotations.

use crate::request::*;
use regex::Regex;
use std::sync::LazyLock;

static VAR_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z_][A-Z0-9_]*$").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9_-]+$").unwrap());

const LATER_ANNOTATIONS: &[&str] = &["require", "secret", "skip", "delay", "depends"];

/// Parses a duration such as `500ms`, `10s`, `2m` or a bare number of
/// seconds, returning milliseconds.
pub fn parse_duration(text: &str) -> Result<u64, String> {
    let t = text.trim();
    let (num, mult) = if let Some(n) = t.strip_suffix("ms") {
        (n, 1)
    } else if let Some(n) = t.strip_suffix('s') {
        (n, 1000)
    } else if let Some(n) = t.strip_suffix('m') {
        (n, 60_000)
    } else {
        (t, 1000)
    };
    match num.trim().parse::<u64>() {
        Ok(n) if n > 0 => n
            .checked_mul(mult)
            .ok_or_else(|| format!("duration `{t}` is too large")),
        _ => Err(format!(
            "invalid duration `{t}`: use e.g. `500ms`, `10s` or `2m`"
        )),
    }
}

/// Renders milliseconds in the largest whole unit: `2m`, `10s`, `500ms`.
pub fn format_duration(ms: u64) -> String {
    if ms % 60_000 == 0 {
        format!("{}m", ms / 60_000)
    } else if ms % 1000 == 0 {
        format!("{}s", ms / 1000)
    } else {
        format!("{ms}ms")
    }
}

/// Display name derived from a filename: `02-create-order.sh` -> "create order".
pub fn default_name(file_name: &str) -> String {
    let stem = file_name.strip_suffix(".sh").unwrap_or(file_name);
    let stem = strip_order_prefix(stem);
    stem.replace(['-', '_'], " ").trim().to_string()
}

/// Strips a numeric ordering prefix such as `01-` or `3_`.
pub fn strip_order_prefix(name: &str) -> &str {
    let digits = name.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let rest = &name[digits..];
        if let Some(r) = rest.strip_prefix(['-', '_', '.', ' ']) {
            return r;
        }
    }
    name
}

pub(crate) fn annotation_of(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start().strip_prefix('#')?.trim_start();
    let rest = rest.strip_prefix('@')?;
    let (name, args) = match rest.find(char::is_whitespace) {
        Some(p) => (&rest[..p], rest[p..].trim()),
        None => (rest, ""),
    };
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    Some((name, args))
}

pub(crate) fn parse_header_line(req: &mut Request, line: &str, line_no: usize) {
    let Some((name, args)) = annotation_of(line) else {
        req.extra_header_lines.push(line.to_string());
        return;
    };
    let mut err = |msg: String| {
        req.diagnostics
            .push(Diagnostic::line(line_no, Severity::Error, msg))
    };
    match name {
        "name" => {
            if args.is_empty() {
                err("`@name` needs a value".into());
            } else {
                req.name = args.to_string();
            }
        }
        "description" => {
            req.description = Some(match req.description.take() {
                Some(prev) => format!("{prev}\n{args}"),
                None => args.to_string(),
            })
        }
        "timeout" => match parse_duration(args) {
            Ok(ms) => req.timeout_ms = Some(ms),
            Err(m) => err(format!("`@timeout`: {m}")),
        },
        "retry" => {
            req.extra_header_lines.push(line.to_string());
            match parse_retry(args) {
                Ok(r) => req.retry = Some(r),
                Err(m) => err(m),
            }
        }
        "always" => {
            req.extra_header_lines.push(line.to_string());
            if args.is_empty() {
                req.always = true;
            } else {
                err("`@always` takes no arguments".into());
            }
        }
        "safe" => {
            req.extra_header_lines.push(line.to_string());
            if args.is_empty() {
                req.safe = true;
            } else {
                err("`@safe` takes no arguments".into());
            }
        }
        "skip-if-set" => {
            req.extra_header_lines.push(line.to_string());
            if args.is_empty() {
                err("`@skip-if-set` needs a variable name".into());
            }
            for name in args.split_whitespace() {
                if !VAR_NAME.is_match(name) {
                    err(format!(
                        "invalid `@skip-if-set` name `{name}`: use uppercase letters, digits and `_`"
                    ));
                } else if !req.skip_if_set.iter().any(|n| n == name) {
                    req.skip_if_set.push(name.to_string());
                }
            }
        }
        "tags" => {
            for tag in args.split_whitespace() {
                if !TAG.is_match(tag) {
                    err(format!(
                        "invalid tag `{tag}`: use lowercase letters, digits, `-` and `_`"
                    ));
                } else if !req.tags.iter().any(|t| t == tag) {
                    req.tags.push(tag.to_string());
                }
            }
        }
        "capture" => match parse_capture(args) {
            Ok(c) => req.captures.push(c),
            Err(m) => err(m),
        },
        "expect" => match parse_expect(args) {
            Ok(Some(e)) => req.expects.push(e),
            Ok(None) => {
                req.extra_header_lines.push(line.to_string());
                req.diagnostics.push(Diagnostic::line(
                    line_no,
                    Severity::Warning,
                    format!("`@expect {args}` is not supported in this version; ignored"),
                ));
            }
            Err(m) => err(m),
        },
        other => {
            req.extra_header_lines.push(line.to_string());
            let message = if LATER_ANNOTATIONS.contains(&other) {
                format!("`@{other}` is not supported in this version; ignored")
            } else {
                format!("unknown annotation `@{other}`; ignored")
            };
            req.diagnostics
                .push(Diagnostic::line(line_no, Severity::Warning, message));
        }
    }
}

pub fn parse_capture(args: &str) -> Result<Capture, String> {
    let (var, source, if_unset) = if let Some((var, source)) = args.split_once("?=") {
        (var, source, true)
    } else if let Some((var, source)) = args.split_once('=') {
        (var, source, false)
    } else {
        return Err(format!(
            "`@capture {args}`: expected `NAME=<source>` or `NAME?=<source>`, e.g. `@capture TOKEN=.data.token`"
        ));
    };
    let var = var.trim();
    let source = source.trim();
    if !VAR_NAME.is_match(var) {
        return Err(format!(
            "invalid capture name `{var}`: use uppercase letters, digits and `_`"
        ));
    }
    let source = if source == "status" {
        CaptureSource::Status
    } else if let Some(h) = source.strip_prefix("header ") {
        let name = h.trim();
        if name.is_empty() {
            return Err("`header` capture needs a header name".into());
        }
        CaptureSource::Header {
            name: name.to_string(),
        }
    } else if crate::jq::validate(source).is_ok() {
        CaptureSource::Jq {
            expr: source.to_string(),
        }
    } else {
        return Err(format!(
            "capture source `{source}` must be a jq expression, `header <Name>` or `status`"
        ));
    };
    Ok(Capture {
        var: var.to_string(),
        source,
        if_unset,
    })
}

/// `@retry 5 every 2s` (at most 20 tries) or `@retry until 5m every 2s`.
pub fn parse_retry(args: &str) -> Result<crate::request::Retry, String> {
    let parts: Vec<&str> = args.split_whitespace().collect();
    if parts.first() == Some(&"until") {
        if parts.len() != 4 || parts[2] != "every" {
            return Err(
                "`@retry until` needs `until <duration> every <duration>`, e.g. `@retry until 5m every 2s`"
                    .into(),
            );
        }
        let until_ms = parse_duration(parts[1])?;
        let every_ms = parse_duration(parts[3])?;
        if until_ms == 0 {
            return Err("`@retry until` needs a duration longer than 0".into());
        }
        return Ok(crate::request::Retry {
            attempts: 0,
            until_ms: Some(until_ms),
            every_ms,
        });
    }
    if parts.len() != 3 || parts[1] != "every" {
        return Err(
            "`@retry` needs `<attempts> every <duration>`, e.g. `@retry 5 every 2s`".into(),
        );
    }
    let attempts: u32 = parts[0].parse().map_err(|_| {
        format!(
            "`@retry` attempts `{}` is not a number; use e.g. `@retry 5 every 2s`",
            parts[0]
        )
    })?;
    if !(1..=20).contains(&attempts) {
        return Err("`@retry` allows 1 to 20 attempts".into());
    }
    let every_ms = parse_duration(parts[2])?;
    Ok(crate::request::Retry {
        attempts,
        until_ms: None,
        every_ms,
    })
}

/// Parses the arguments of `@expect`. `Ok(None)` means a known-but-later kind.
pub fn parse_expect(args: &str) -> Result<Option<Expect>, String> {
    let (kind, rest) = match args.find(char::is_whitespace) {
        Some(p) => (&args[..p], args[p..].trim()),
        None => (args, ""),
    };
    match kind {
        "status" => parse_status(rest).map(Some),
        "json" => parse_json_expect(rest).map(Some),
        "header" | "time" | "body" => Ok(None),
        "" => Err("`@expect` needs `status` or `json`".into()),
        other => Err(format!(
            "unknown expectation `{other}`; expected `status` or `json`"
        )),
    }
}

fn parse_status(rest: &str) -> Result<Expect, String> {
    if rest.is_empty() {
        return Err("`@expect status` needs a code, e.g. `200`, `2xx` or `200|201`".into());
    }
    let mut patterns = Vec::new();
    for part in rest.split('|').map(str::trim) {
        let lower = part.to_ascii_lowercase();
        let pattern = if let Some(c) = lower.strip_suffix("xx") {
            match c.parse::<u8>() {
                Ok(class @ 1..=5) if c.len() == 1 => StatusPattern::Class { class },
                _ => return Err(format!("invalid status class `{part}`; use 1xx to 5xx")),
            }
        } else {
            match part.parse::<u16>() {
                Ok(code @ 100..=599) => StatusPattern::Exact { code },
                _ => return Err(format!("invalid status code `{part}`")),
            }
        };
        patterns.push(pattern);
    }
    Ok(Expect::Status { patterns })
}

fn parse_json_expect(rest: &str) -> Result<Expect, String> {
    const USAGE: &str =
        "expected `@expect json <jq-expr> <operator> <value>` or `@expect json <jq-expr> exists`";
    if rest.is_empty() {
        return Err(USAGE.into());
    }
    if let Some(expr) = rest.strip_suffix("exists") {
        if expr.ends_with(char::is_whitespace) && !expr.trim().is_empty() {
            let expr = expr.trim();
            crate::jq::validate(expr).map_err(|e| e.to_string())?;
            return Ok(Expect::Json {
                expr: expr.to_string(),
                op: JsonOp::Exists,
                value: None,
            });
        }
    }

    // Scan from the right for the shortest trailing JSON literal that is
    // preceded by an operator token; jq expressions may contain operators too.
    let boundaries: Vec<usize> = rest
        .char_indices()
        .filter(|(_, c)| c.is_whitespace())
        .map(|(i, _)| i)
        .rev()
        .collect();
    for idx in boundaries {
        let rhs = rest[idx..].trim();
        if rhs.is_empty() || serde_json::from_str::<serde_json::Value>(rhs).is_err() {
            continue;
        }
        let lhs = rest[..idx].trim_end();
        let (expr, op_tok) = match lhs.rfind(char::is_whitespace) {
            Some(p) => (lhs[..p].trim(), lhs[p..].trim_start()),
            None => continue,
        };
        if op_tok == "=" {
            return Err("unknown operator `=`, did you mean `==`?".into());
        }
        let Some(op) = JsonOp::from_symbol(op_tok) else {
            continue;
        };
        if op == JsonOp::Exists || expr.is_empty() {
            continue;
        }
        crate::jq::validate(expr).map_err(|e| e.to_string())?;
        let value: serde_json::Value = serde_json::from_str(rhs).unwrap();
        match op {
            JsonOp::Gt | JsonOp::Ge | JsonOp::Lt | JsonOp::Le if !value.is_number() => {
                return Err(format!(
                    "operator `{}` needs a number, got `{rhs}`",
                    op.symbol()
                ));
            }
            JsonOp::Matches => {
                let Some(pattern) = value.as_str() else {
                    return Err(format!("`matches` needs a quoted regex, got `{rhs}`"));
                };
                if !pattern.contains('$') || pattern.ends_with('$') {
                    Regex::new(pattern).map_err(|e| format!("invalid regex: {e}"))?;
                }
            }
            JsonOp::In if !value.is_array() => {
                return Err(format!("`in` needs a JSON array, got `{rhs}`"));
            }
            _ => {}
        }
        return Ok(Expect::Json {
            expr: expr.to_string(),
            op,
            value: Some(rhs.to_string()),
        });
    }

    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() >= 3 {
        let op_tok = tokens[tokens.len() - 2];
        let last = tokens[tokens.len() - 1];
        if op_tok == "=" {
            return Err("unknown operator `=`, did you mean `==`?".into());
        }
        if JsonOp::from_symbol(op_tok).is_some() {
            return Err(format!(
                "value `{last}` must be a JSON literal (\"text\", 42, true, null); did you mean \"{last}\"?"
            ));
        }
    }
    Err(USAGE.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_names() {
        assert_eq!(default_name("02-create-order.sh"), "create order");
        assert_eq!(default_name("list.sh"), "list");
        assert_eq!(default_name("10_get_user.sh"), "get user");
    }

    #[test]
    fn json_expect_forms() {
        let ok = [
            (
                r#".data.name == "test""#,
                ".data.name",
                JsonOp::Eq,
                Some(r#""test""#),
            ),
            (".data.qty >= 1", ".data.qty", JsonOp::Ge, Some("1")),
            (
                ".items | length > 0",
                ".items | length",
                JsonOp::Gt,
                Some("0"),
            ),
            (".data.id exists", ".data.id", JsonOp::Exists, None),
            (
                r#".data.email matches "^.+@.+$""#,
                ".data.email",
                JsonOp::Matches,
                Some(r#""^.+@.+$""#),
            ),
            (
                r#".data.tags contains "new""#,
                ".data.tags",
                JsonOp::Contains,
                Some(r#""new""#),
            ),
            (
                ".data.deleted_at == null",
                ".data.deleted_at",
                JsonOp::Eq,
                Some("null"),
            ),
            (r#".a == "x == y""#, ".a", JsonOp::Eq, Some(r#""x == y""#)),
            (
                r#".a == (.b == 1) != false"#,
                ".a == (.b == 1)",
                JsonOp::Ne,
                Some("false"),
            ),
            (
                r#".status in ["COMPLETED","COMPLETED_WITH_ERRORS"]"#,
                ".status",
                JsonOp::In,
                Some(r#"["COMPLETED","COMPLETED_WITH_ERRORS"]"#),
            ),
            (
                r#".owner == "$USER_ID""#,
                ".owner",
                JsonOp::Eq,
                Some(r#""$USER_ID""#),
            ),
        ];
        for (src, expr, op, value) in ok {
            let e = parse_json_expect(src).unwrap_or_else(|e| panic!("{src}: {e}"));
            assert_eq!(
                e,
                Expect::Json {
                    expr: expr.into(),
                    op,
                    value: value.map(String::from)
                },
                "{src}"
            );
        }
    }

    #[test]
    fn json_expect_errors() {
        let e = parse_json_expect(".a = 1").unwrap_err();
        assert!(e.contains("did you mean `==`"), "{e}");
        let e = parse_json_expect(".a == test").unwrap_err();
        assert!(e.contains("did you mean \"test\""), "{e}");
        let e = parse_json_expect(".a > \"x\"").unwrap_err();
        assert!(e.contains("needs a number"), "{e}");
        let e = parse_json_expect(".a in \"x\"").unwrap_err();
        assert!(e.contains("`in` needs a JSON array"), "{e}");
    }

    #[test]
    fn status_forms() {
        assert!(parse_status("2xx").is_ok());
        assert!(parse_status("200|201|204").is_ok());
        assert!(parse_status("6xx").is_err());
        assert!(parse_status("abc").is_err());
    }

    #[test]
    fn parses_timeouts() {
        assert_eq!(parse_duration("500ms"), Ok(500));
        assert_eq!(parse_duration("10s"), Ok(10_000));
        assert_eq!(parse_duration("2m"), Ok(120_000));
        assert_eq!(parse_duration("7"), Ok(7000));
        assert!(parse_duration("0s").is_err());
        assert!(parse_duration("soon").is_err());
        assert_eq!(format_duration(120_000), "2m");
        assert_eq!(format_duration(10_000), "10s");
        assert_eq!(format_duration(1500), "1500ms");
    }
}
