//! Thin wrapper around the embedded `jaq` interpreter.

use jaq_core::load::{Arena, File, Loader};
use jaq_core::{Compiler, Ctx, Vars, data, unwrap_valr};
use jaq_json::Val;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

static JQ_VAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$([A-Za-z_][A-Za-z0-9_]*)").unwrap());

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum JqError {
    #[error("invalid jq expression `{0}`")]
    Compile(String),
    #[error("response body is not valid JSON")]
    InvalidJson,
    #[error("jq error: {0}")]
    Runtime(String),
    #[error("variable {0} is not defined")]
    MissingVar(String),
}

/// Names referenced as `$NAME` in a jq expression, in order, without duplicates.
pub fn referenced_vars(expr: &str) -> Vec<String> {
    let mut names = Vec::new();
    for cap in JQ_VAR.captures_iter(expr) {
        let name = cap[1].to_string();
        if !names.iter().any(|n| n == &name) {
            names.push(name);
        }
    }
    names
}

/// Checks that an expression parses and compiles, without running it.
/// `$NAME` references are accepted; their values are supplied when it runs.
pub fn validate(expr: &str) -> Result<(), JqError> {
    let names = referenced_vars(expr);
    let bound = bind(expr, &names, |_| Some(String::new()))?;
    compile(&bound).map(|_| ())
}

fn compile(expr: &str) -> Result<jaq_core::Filter<data::JustLut<Val>>, JqError> {
    let defs = jaq_core::defs()
        .chain(jaq_std::defs())
        .chain(jaq_json::defs());
    let funs = jaq_core::funs()
        .chain(jaq_std::funs())
        .chain(jaq_json::funs());
    let loader = Loader::new(defs);
    let arena = Arena::default();
    let program = File {
        code: expr,
        path: (),
    };
    let modules = loader
        .load(&arena, program)
        .map_err(|_| JqError::Compile(expr.to_string()))?;
    Compiler::default()
        .with_funs(funs)
        .compile(modules)
        .map_err(|_| JqError::Compile(expr.to_string()))
}

/// Binds each `$NAME` to a JSON string so the value is inserted once and not
/// re-read as a jq program. Names that the lookup cannot resolve are an error.
fn bind(
    expr: &str,
    names: &[String],
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<String, JqError> {
    let mut out = String::new();
    for name in names {
        let Some(value) = lookup(name) else {
            return Err(JqError::MissingVar(name.clone()));
        };
        let lit = serde_json::to_string(&value).unwrap_or_else(|_| "\"\"".into());
        out.push_str(&lit);
        out.push_str(" as $");
        out.push_str(name);
        out.push_str(" | ");
    }
    out.push_str(expr);
    Ok(out)
}

/// Runs `expr` against a JSON document given as raw bytes and returns all outputs.
/// `$NAME` in the expression is the string value from `lookup`.
pub fn run(
    expr: &str,
    body: &[u8],
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<Vec<Value>, JqError> {
    let names = referenced_vars(expr);
    let bound = bind(expr, &names, lookup)?;
    let filter = compile(&bound)?;
    let input = jaq_json::read::parse_single(body).map_err(|_| JqError::InvalidJson)?;
    let ctx = Ctx::<data::JustLut<Val>>::new(&filter.lut, Vars::new([]));
    let mut out = Vec::new();
    for item in filter.id.run((ctx, input)).map(unwrap_valr) {
        let val = item.map_err(|e| JqError::Runtime(e.to_string()))?;
        let text = val.to_string();
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        out.push(value);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn runs_simple_paths() {
        let body = br#"{"data":{"id":7,"name":"x","tags":["a","b"]}}"#;
        assert_eq!(run(".data.id", body, &|_| None).unwrap(), vec![json!(7)]);
        assert_eq!(
            run(".data.name", body, &|_| None).unwrap(),
            vec![json!("x")]
        );
        assert_eq!(
            run(".data.tags | length", body, &|_| None).unwrap(),
            vec![json!(2)]
        );
        assert_eq!(
            run(".data.tags[]", body, &|_| None).unwrap(),
            vec![json!("a"), json!("b")]
        );
        assert_eq!(run(".missing", body, &|_| None).unwrap(), vec![json!(null)]);
    }

    #[test]
    fn reports_errors() {
        assert!(matches!(
            run(".[", b"{}", &|_| None),
            Err(JqError::Compile(_))
        ));
        assert_eq!(run(".a", b"not json", &|_| None), Err(JqError::InvalidJson));
        assert!(validate(".a | length").is_ok());
        assert!(validate("map(select(.id == $E2E_TAG_ID))").is_ok());
    }

    #[test]
    fn variables_are_strings_from_the_environment() {
        let body = br#"[{"id":"tag-1"},{"id":"tag-2"}]"#;
        let lookup = |name: &str| (name == "E2E_TAG_ID").then(|| "tag-2".to_string());
        assert_eq!(
            run(".[] | select(.id == $E2E_TAG_ID) | .id", body, &lookup).unwrap(),
            vec![json!("tag-2")]
        );
        assert!(matches!(
            run(".id == $MISSING", b"{}", &|_| None),
            Err(JqError::MissingVar(_))
        ));
    }
}
