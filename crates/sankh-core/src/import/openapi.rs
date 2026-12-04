//! OpenAPI 3.0 and 3.1 reader (JSON or YAML).
//!
//! One operation becomes one request. Local `#/` references are resolved.
//! Everything that cannot be expressed as a curl command is kept as a warning
//! on the shared import report.

use super::*;
use crate::env::quote_env_value;
use crate::redact::is_secret_name;
use crate::request::Header;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];
const SAMPLE_DEPTH: usize = 4;
const OTHER_FOLDER: &str = "other";

/// Reads an OpenAPI 3.0 or 3.1 document.
pub fn read(text: &str) -> Result<ImportedCollection, ImportError> {
    let root = parse_document(text)?;
    let v31 = openapi_31(&root)?;
    let mut reader = Reader {
        doc: Doc { root, v31 },
        out: ImportedCollection::default(),
        live: BTreeSet::new(),
        schemes: BTreeMap::new(),
    };
    // Requests always use ${BASE_URL}. Reserve it so a parameter of the same
    // name cannot take the server variable.
    reader.out.vars.fresh("BASE_URL");
    reader.out.name = reader
        .doc
        .root
        .pointer("/info/title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported API")
        .to_string();
    reader.out.root.name = reader.out.name.clone();
    reader.convert();
    Ok(reader.out)
}

fn parse_document(text: &str) -> Result<Value, ImportError> {
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err(ImportError::Invalid(
            "empty file; expected an OpenAPI 3.0 or 3.1 document".into(),
        ));
    }
    let value: Value = if text.starts_with('{') {
        serde_json::from_str(text)
            .map_err(|e| ImportError::Invalid(format!("not valid JSON: {e}")))?
    } else {
        serde_norway::from_str(text)
            .map_err(|e| ImportError::Invalid(format!("not valid YAML: {e}")))?
    };
    if !value.is_object() {
        return Err(ImportError::Invalid(
            "expected a JSON object; this is not an OpenAPI document".into(),
        ));
    }
    Ok(value)
}

/// `true` when the document is OpenAPI 3.1 (sibling keys next to `$ref` apply).
fn openapi_31(doc: &Value) -> Result<bool, ImportError> {
    if doc.get("swagger").is_some() {
        return Err(ImportError::Invalid(
            "Swagger 2.0 is not supported; convert the spec to OpenAPI 3 first".into(),
        ));
    }
    let version = doc.get("openapi").and_then(Value::as_str).ok_or_else(|| {
        ImportError::Invalid("missing `openapi`; expected an OpenAPI 3.0 or 3.1 document".into())
    })?;
    if version.starts_with("3.0") {
        Ok(false)
    } else if version.starts_with("3.1") {
        Ok(true)
    } else {
        Err(ImportError::Invalid(format!(
            "unsupported OpenAPI version `{version}`; expected 3.0 or 3.1"
        )))
    }
}

struct Doc {
    root: Value,
    v31: bool,
}

impl Doc {
    /// Resolves local `$ref`s. OpenAPI 3.0 replaces the object. OpenAPI 3.1
    /// lets sibling keywords override the target.
    fn resolve(&self, value: &Value, stack: &mut Vec<String>) -> Result<Value, String> {
        let Some(obj) = value.as_object() else {
            return Ok(value.clone());
        };
        let Some(reference) = obj.get("$ref").and_then(Value::as_str) else {
            return Ok(value.clone());
        };
        if !reference.starts_with('#') {
            return Err(format!("external $ref `{reference}` is not loaded"));
        }
        if stack.iter().any(|seen| seen == reference) {
            return Err(format!("$ref `{reference}` is circular"));
        }
        let target = pointer(&self.root, reference)?;
        stack.push(reference.to_string());
        let mut resolved = self.resolve(&target, stack)?;
        stack.pop();
        if self.v31 {
            if let Some(base) = resolved.as_object_mut() {
                for (key, val) in obj {
                    if key != "$ref" {
                        base.insert(key.clone(), val.clone());
                    }
                }
            }
        }
        Ok(resolved)
    }

    fn resolve_warn(&self, value: &Value, warnings: &mut Vec<String>) -> Value {
        match self.resolve(value, &mut Vec::new()) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(e);
                Value::Null
            }
        }
    }
}

fn pointer(doc: &Value, reference: &str) -> Result<Value, String> {
    if reference == "#" {
        return Ok(doc.clone());
    }
    let Some(rest) = reference.strip_prefix("#/") else {
        return Err(format!("$ref `{reference}` is not a JSON pointer"));
    };
    if rest.is_empty() {
        return Ok(doc.clone());
    }
    let mut cur = doc;
    for raw in rest.split('/') {
        let key = decode_pointer(raw);
        cur = match cur {
            Value::Object(map) => map
                .get(&key)
                .ok_or_else(|| format!("$ref `{reference}` does not exist"))?,
            Value::Array(items) => {
                let index = key
                    .parse::<usize>()
                    .map_err(|_| format!("$ref `{reference}` does not exist"))?;
                items
                    .get(index)
                    .ok_or_else(|| format!("$ref `{reference}` does not exist"))?
            }
            _ => return Err(format!("$ref `{reference}` does not exist")),
        };
    }
    Ok(cur.clone())
}

fn decode_pointer(token: &str) -> String {
    let mut out = String::new();
    let mut chars = token.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '~' {
            match chars.next() {
                Some('0') => out.push('~'),
                Some('1') => out.push('/'),
                Some(other) => {
                    out.push('~');
                    out.push(other);
                }
                None => out.push('~'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

struct Reader {
    doc: Doc,
    out: ImportedCollection,
    /// `${NAME}` strings inserted on purpose, so literal `$` elsewhere is escaped.
    live: BTreeSet<String>,
    /// Security scheme variables, reused across every operation that uses the scheme.
    schemes: BTreeMap<String, String>,
}

struct Built<'a> {
    req: &'a mut ImportedRequest,
    /// Original path template, rewritten as path parameters are bound.
    path: String,
    query: Vec<(String, String)>,
    cookies: Vec<String>,
    user: Option<String>,
}

impl Reader {
    fn convert(&mut self) {
        if self
            .doc
            .root
            .get("webhooks")
            .and_then(Value::as_object)
            .is_some_and(|m| !m.is_empty())
        {
            self.out
                .root
                .warnings
                .push("webhooks are not imported".into());
        }
        self.servers();
        let mut folders = Folders::new(&self.doc.root);
        self.paths(&mut folders);
        self.out.root.items = folders.finish();
    }

    fn servers(&mut self) {
        let Some(list) = self
            .doc
            .root
            .get("servers")
            .and_then(Value::as_array)
            .cloned()
        else {
            self.out
                .add_placeholder("BASE_URL", "spec declares no servers; set the API origin");
            return;
        };
        let mut warnings = Vec::new();
        for (i, server) in list.iter().enumerate() {
            let mut one = Vec::new();
            let server = match self.doc.resolve(server, &mut Vec::new()) {
                Ok(v) => v,
                Err(e) => {
                    warnings.push(format!("server {} was skipped: {e}", i + 1));
                    continue;
                }
            };
            let url = self.fill_server(&server, &mut one);
            warnings.append(&mut one);
            if url.is_empty() {
                warnings.push(format!("server {} has no url", i + 1));
                continue;
            }
            let name = server
                .get("description")
                .and_then(Value::as_str)
                .map(one_line)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if i == 0 {
                        "server".into()
                    } else {
                        format!("server {}", i + 1)
                    }
                });
            self.out.environments.push(ImportedEnv {
                name,
                vars: vec![("BASE_URL".into(), quote_env_value(&url))],
            });
        }
        if self.out.environments.is_empty() {
            self.out.add_placeholder(
                "BASE_URL",
                "spec declares no usable servers; set the API origin",
            );
        }
        self.out.root.warnings.append(&mut warnings);
    }

    fn fill_server(&mut self, server: &Value, warnings: &mut Vec<String>) -> String {
        let url = server.get("url").and_then(Value::as_str).unwrap_or("");
        let variables = server.get("variables").and_then(Value::as_object);
        map_template(url, variables, &mut |name, var| match default_str(var) {
            Some(value) => {
                if let Some(others) = enum_others(var, &value) {
                    warnings.push(format!(
                        "server variable `{name}` also allows {others}; used `{value}`"
                    ));
                }
                value
            }
            None => {
                let sankh = self.out.vars.rename(name);
                let note = format!(
                    "server variable `{name}` has no default and is embedded in BASE_URL; environment values are not expanded again, so set BASE_URL to the full URL"
                );
                self.out.add_placeholder(&sankh, &note);
                warnings.push(note);
                format!("${{{sankh}}}")
            }
        })
    }

    fn paths(&mut self, folders: &mut Folders) {
        let Some(paths) = self.doc.root.get("paths").cloned() else {
            self.out.root.warnings.push("spec has no paths".into());
            return;
        };
        let paths = match self.doc.resolve(&paths, &mut Vec::new()) {
            Ok(v) => v,
            Err(e) => {
                self.out
                    .root
                    .warnings
                    .push(format!("paths could not be read: {e}"));
                return;
            }
        };
        let Some(map) = paths.as_object() else {
            self.out.root.warnings.push("paths is not an object".into());
            return;
        };
        for (path, item) in map {
            if !path.starts_with('/') {
                continue;
            }
            let item = match self.doc.resolve(item, &mut Vec::new()) {
                Ok(v) => v,
                Err(e) => {
                    self.out
                        .root
                        .warnings
                        .push(format!("path `{path}` was skipped: {e}"));
                    continue;
                }
            };
            let Some(item_map) = item.as_object() else {
                continue;
            };
            for (key, op) in item_map {
                if !METHODS.contains(&key.as_str()) {
                    continue;
                }
                if let Some((folder, req)) = self.operation(key, path, &item, op) {
                    folders.push(&folder, req);
                }
            }
        }
    }

    fn operation(
        &mut self,
        method: &str,
        path: &str,
        path_item: &Value,
        op: &Value,
    ) -> Option<(String, ImportedRequest)> {
        let op = match self.doc.resolve(op, &mut Vec::new()) {
            Ok(v) => v,
            Err(e) => {
                self.out
                    .root
                    .warnings
                    .push(format!("{method} `{path}` was skipped: {e}"));
                return None;
            }
        };
        let method_up = method.to_ascii_uppercase();
        let mut req = ImportedRequest {
            name: operation_name(&op, &method_up, path),
            description: op
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.replace("\r\n", "\n")),
            ..Default::default()
        };
        let folder = op_tags(&op)
            .into_iter()
            .next()
            .unwrap_or_else(|| OTHER_FOLDER.into());
        if op.get("deprecated").and_then(Value::as_bool) == Some(true) {
            req.warnings.push("operation is deprecated".into());
        }
        if nonempty_object(op.get("callbacks")) {
            req.warnings.push("callbacks are not imported".into());
        }
        let tags = op_tags(&op);
        if tags.len() > 1 {
            req.warnings.push(format!(
                "also tagged {}; filed under `{}`",
                tags[1..].join(", "),
                tags[0]
            ));
        }
        if let Some(status) = expect_status(&op, &self.doc, &mut req.warnings) {
            req.expects.push(format!("status {status}"));
        }
        if method_up == "GET" || method_up == "HEAD" {
            req.comments.push("# @safe".into());
        }
        self.servers_differ(path_item, &op, &mut req);

        let (url_path, query, cookies, user) = {
            let mut built = Built {
                path: path.to_string(),
                query: Vec::new(),
                cookies: Vec::new(),
                user: None,
                req: &mut req,
            };
            self.parameters(path_item, &op, &mut built);
            self.security(&op, &mut built);
            self.body(&op, &mut built);
            (built.path, built.query, built.cookies, built.user)
        };
        req.curl.flags.push("-sS".into());
        if let Some(user) = user {
            req.curl.flags.push("-u".into());
            req.curl.flags.push(user);
        }
        for cookie in cookies {
            req.curl.flags.push("-b".into());
            req.curl.flags.push(cookie);
        }
        req.curl.method = method_up;
        req.curl.url = format!("${{BASE_URL}}{url_path}");
        if !query.is_empty() {
            req.curl.url.push('?');
            for (i, (key, value)) in query.iter().enumerate() {
                if i > 0 {
                    req.curl.url.push('&');
                }
                req.curl.url.push_str(&encode_query(key));
                req.curl.url.push('=');
                req.curl.url.push_str(value);
            }
        }
        Some((folder, req))
    }

    fn servers_differ(&self, path_item: &Value, op: &Value, req: &mut ImportedRequest) {
        let override_list = op
            .get("servers")
            .or_else(|| path_item.get("servers"))
            .and_then(Value::as_array);
        let Some(list) = override_list else {
            return;
        };
        let default = self
            .doc
            .root
            .get("servers")
            .and_then(Value::as_array)
            .and_then(|s| s.first())
            .map(preview_server);
        let matches = list
            .iter()
            .any(|server| Some(preview_server(server)) == default);
        if !matches {
            req.warnings.push(
                "this operation declares its own servers; the request still uses ${BASE_URL}"
                    .into(),
            );
        }
    }

    fn parameters(&mut self, path_item: &Value, op: &Value, built: &mut Built<'_>) {
        let mut params = Vec::new();
        collect_params(path_item.get("parameters"), &mut params);
        collect_params(op.get("parameters"), &mut params);
        // Operation parameters override path parameters with the same name and location.
        let mut seen = Vec::new();
        let mut ordered = Vec::new();
        for param in params.into_iter().rev() {
            let resolved = self.doc.resolve_warn(&param, &mut built.req.warnings);
            let name = resolved.get("name").and_then(Value::as_str).unwrap_or("");
            let location = resolved.get("in").and_then(Value::as_str).unwrap_or("");
            let key = (name.to_string(), location.to_string());
            if name.is_empty() || seen.contains(&key) {
                if name.is_empty() && !resolved.is_null() {
                    built
                        .req
                        .warnings
                        .push("a parameter with no name was skipped".into());
                }
                continue;
            }
            seen.push(key);
            ordered.push(resolved);
        }
        ordered.reverse();
        for param in ordered {
            self.one_param(&param, built);
        }
    }

    fn one_param(&mut self, param: &Value, built: &mut Built<'_>) {
        let name = param.get("name").and_then(Value::as_str).unwrap_or("");
        let location = param.get("in").and_then(Value::as_str).unwrap_or("");
        if !matches!(location, "path" | "query" | "header" | "cookie") {
            built.req.warnings.push(format!(
                "parameter `{name}` has unsupported location `{location}` and was skipped"
            ));
            return;
        }
        if param.get("deprecated").and_then(Value::as_bool) == Some(true) {
            built
                .req
                .warnings
                .push(format!("parameter `{name}` is deprecated"));
        }
        let schema = param
            .get("schema")
            .map(|s| self.doc.resolve_warn(s, &mut built.req.warnings))
            .unwrap_or_else(|| {
                if param.get("content").is_some() {
                    built
                        .req
                        .warnings
                        .push(format!("parameter `{name}` uses content instead of schema"));
                }
                Value::Null
            });
        let required =
            param.get("required").and_then(Value::as_bool) == Some(true) || location == "path";
        if location == "path" && param.get("required").and_then(Value::as_bool) == Some(false) {
            built.req.warnings.push(format!(
                "path parameter `{name}` is not marked required; included anyway"
            ));
        }
        let hint = literal_hint(param, &schema);
        if !required && hint.is_none() {
            let note = format!("optional {location} parameter `{name}` was left out");
            built.req.comments.push(format!("# {note}"));
            built.req.warnings.push(note);
            return;
        }
        self.style_warning(param, &schema, location, built);
        if location == "query" && style_of(param, location) == "deepObject" {
            self.deep_object(name, &schema, built);
            return;
        }
        let secret = is_secret_name(name);
        let word = self.bind(
            name,
            secret,
            hint.as_deref(),
            &format!("{location} parameter `{name}`"),
        );
        match location {
            "path" => {
                let needle = format!("{{{name}}}");
                if built.path.contains(&needle) {
                    built.path = built.path.replace(&needle, &word);
                } else {
                    built.req.warnings.push(format!(
                        "path parameter `{name}` does not appear in the path"
                    ));
                }
            }
            "query" => built.query.push((name.to_string(), word)),
            "header" => set_header(built.req, name, &word),
            "cookie" => built.cookies.push(format!("{name}={word}")),
            _ => {}
        }
        if schema_type(&schema).as_deref() == Some("array") {
            built.req.warnings.push(format!(
                "array parameter `{name}` is sent as one value; repeat it for more items"
            ));
        }
    }

    fn style_warning(&self, param: &Value, schema: &Value, location: &str, built: &mut Built<'_>) {
        let style = style_of(param, location);
        let default = match location {
            "query" | "cookie" => "form",
            _ => "simple",
        };
        let name = param.get("name").and_then(Value::as_str).unwrap_or("");
        if style != default && style != "deepObject" {
            built.req.warnings.push(format!(
                "parameter `{name}` uses style `{style}`; sent as a single value"
            ));
        }
        if let Some(explode) = param.get("explode").and_then(Value::as_bool) {
            let expected = style == "form";
            if explode != expected {
                built.req.warnings.push(format!(
                    "parameter `{name}` sets explode to {explode}; sent as a single value"
                ));
            }
        }
        if schema_type(schema).as_deref() == Some("object") && style != "deepObject" {
            built.req.warnings.push(format!(
                "parameter `{name}` is an object; sent as a single value"
            ));
        }
    }

    fn deep_object(&mut self, name: &str, schema: &Value, built: &mut Built<'_>) {
        built.req.warnings.push(format!(
            "parameter `{name}` uses style `deepObject`; approximated as query fields"
        ));
        let Some(props) = schema.get("properties").and_then(Value::as_object) else {
            let word = self.bind(
                name,
                is_secret_name(name),
                None,
                &format!("query parameter `{name}`"),
            );
            built.query.push((name.to_string(), word));
            return;
        };
        let required = required_names(schema);
        let mut any = false;
        for (prop, prop_schema) in props {
            let prop_schema = self.doc.resolve_warn(prop_schema, &mut built.req.warnings);
            let hint = literal_hint(&Value::Null, &prop_schema);
            if !required.iter().any(|r| r == prop) && hint.is_none() {
                continue;
            }
            any = true;
            let source = format!("{name}_{prop}");
            let word = self.bind(
                &source,
                is_secret_name(prop) || is_secret_name(name),
                hint.as_deref(),
                &format!("query parameter `{name}[{prop}]`"),
            );
            built.query.push((format!("{name}[{prop}]"), word));
        }
        if !any {
            let word = self.bind(
                name,
                is_secret_name(name),
                None,
                &format!("query parameter `{name}`"),
            );
            built.query.push((name.to_string(), word));
        }
    }

    fn security(&mut self, op: &Value, built: &mut Built<'_>) {
        let requirements = if op.get("security").is_some() {
            op.get("security").cloned()
        } else {
            self.doc.root.get("security").cloned()
        };
        let Some(list) = requirements.and_then(|v| v.as_array().cloned()) else {
            return;
        };
        if list.is_empty() {
            return;
        }
        if list.len() > 1 {
            let names = list
                .iter()
                .skip(1)
                .filter_map(Value::as_object)
                .flat_map(|m| m.keys().cloned())
                .collect::<Vec<_>>();
            if !names.is_empty() {
                built.req.warnings.push(format!(
                    "security alternatives were not applied: {}",
                    names.join(", ")
                ));
            }
        }
        let names: Vec<String> = list
            .first()
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        for name in names {
            self.one_scheme(&name, built);
        }
    }

    fn one_scheme(&mut self, name: &str, built: &mut Built<'_>) {
        let Some(raw) = self
            .doc
            .root
            .pointer(&format!("/components/securitySchemes/{name}"))
        else {
            built
                .req
                .warnings
                .push(format!("security scheme `{name}` is not defined"));
            return;
        };
        let scheme = match self.doc.resolve(raw, &mut Vec::new()) {
            Ok(v) => v,
            Err(e) => {
                built
                    .req
                    .warnings
                    .push(format!("security scheme `{name}`: {e}"));
                return;
            }
        };
        let kind = scheme.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "http" => self.http_scheme(name, &scheme, built),
            "apiKey" => self.api_key_scheme(name, &scheme, built),
            "oauth2" | "openIdConnect" => {
                built.req.warnings.push(format!(
                    "security scheme `{name}` is {kind}; scopes are not applied and it is sent as a bearer token"
                ));
                let token = self.cached_var(
                    &format!("bearer:{name}"),
                    "TOKEN",
                    &format!("bearer token for `{name}`"),
                );
                set_header(built.req, "Authorization", &format!("Bearer {token}"));
            }
            other => built.req.warnings.push(format!(
                "security scheme `{name}` type `{other}` is not converted"
            )),
        }
    }

    fn http_scheme(&mut self, name: &str, scheme: &Value, built: &mut Built<'_>) {
        match scheme
            .get("scheme")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "bearer" => {
                let token = self.cached_var(
                    &format!("bearer:{name}"),
                    "TOKEN",
                    &format!("bearer token from scheme `{name}`"),
                );
                set_header(built.req, "Authorization", &format!("Bearer {token}"));
            }
            "basic" => {
                let user = self.cached_var(
                    &format!("basic:{name}:user"),
                    "USER",
                    &format!("basic auth username from scheme `{name}`"),
                );
                let pass = self.cached_var(
                    &format!("basic:{name}:pass"),
                    "PASSWORD",
                    &format!("basic auth password from scheme `{name}`"),
                );
                if built.user.is_none() {
                    built.user = Some(format!("{user}:{pass}"));
                }
            }
            other => built.req.warnings.push(format!(
                "HTTP auth scheme `{other}` on `{name}` is not converted"
            )),
        }
    }

    fn api_key_scheme(&mut self, name: &str, scheme: &Value, built: &mut Built<'_>) {
        let key = scheme
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(name);
        let var = self.cached_var(
            &format!("apikey:{name}"),
            &upper_snake(key),
            &format!("API key from scheme `{name}`"),
        );
        match scheme.get("in").and_then(Value::as_str).unwrap_or("") {
            "header" => set_header(built.req, key, &var),
            "query" => built.query.push((key.to_string(), var)),
            "cookie" => built.cookies.push(format!("{key}={var}")),
            other => built.req.warnings.push(format!(
                "API key `{name}` has unsupported location `{other}`"
            )),
        }
    }

    fn body(&mut self, op: &Value, built: &mut Built<'_>) {
        let Some(raw) = op.get("requestBody") else {
            return;
        };
        let body = self.doc.resolve_warn(raw, &mut built.req.warnings);
        if body.get("required").and_then(Value::as_bool) == Some(false) {
            built.req.comments.push("# request body is optional".into());
        }
        let Some(content) = body.get("content").and_then(Value::as_object) else {
            built
                .req
                .warnings
                .push("request body has no content and was skipped".into());
            return;
        };
        let Some((ctype, media)) = pick_media(content) else {
            let names = content.keys().cloned().collect::<Vec<_>>().join(", ");
            built.req.warnings.push(format!(
                "request body content type `{names}` is not imported"
            ));
            return;
        };
        let others: Vec<&str> = content
            .keys()
            .filter(|k| k.as_str() != ctype)
            .map(String::as_str)
            .collect();
        if !others.is_empty() {
            built.req.warnings.push(format!(
                "request body also allows {}; sent `{ctype}`",
                others.join(", ")
            ));
        }
        let media = self.doc.resolve_warn(media, &mut built.req.warnings);
        let base = media_base(ctype);
        match base {
            "application/json" => self.json_body(ctype, &media, built),
            "application/x-www-form-urlencoded" => self.form_body(ctype, &media, false, built),
            "multipart/form-data" => self.form_body(ctype, &media, true, built),
            "text/plain" => self.raw_body(ctype, &media, built),
            _ => {
                if media_example(&media).is_some() {
                    built
                        .req
                        .warnings
                        .push(format!("content type `{ctype}` is sent as a raw body"));
                    self.raw_body(ctype, &media, built);
                } else {
                    built
                        .req
                        .warnings
                        .push(format!("content type `{ctype}` is not imported"));
                }
            }
        }
    }

    fn json_body(&mut self, ctype: &str, media: &Value, built: &mut Built<'_>) {
        let value = self.media_value(media, &mut built.req.warnings);
        let json = serde_json::to_string(&value).unwrap_or_else(|_| "null".into());
        built.req.curl.body = Some(escape_dollars(&json, &self.live));
        set_header(built.req, "Content-Type", ctype);
    }

    fn raw_body(&mut self, ctype: &str, media: &Value, built: &mut Built<'_>) {
        let text = match media_example(media) {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => {
                let value = self.media_value(media, &mut built.req.warnings);
                match value {
                    Value::String(s) => s,
                    other => other.to_string(),
                }
            }
        };
        built.req.curl.body = Some(escape_dollars(&text, &self.live));
        set_header(built.req, "Content-Type", ctype);
    }

    fn form_body(&mut self, ctype: &str, media: &Value, multipart: bool, built: &mut Built<'_>) {
        let schema = media
            .get("schema")
            .map(|s| self.prepare_schema(s, &mut built.req.warnings))
            .unwrap_or(Value::Null);
        let Some(props) = schema.get("properties").and_then(Value::as_object) else {
            built.req.warnings.push(format!(
                "`{ctype}` body is not an object; sent as a raw body"
            ));
            self.raw_body(ctype, media, built);
            return;
        };
        let required = required_names(&schema);
        let flag = if multipart {
            "--form-string"
        } else {
            "--data-urlencode"
        };
        for (name, prop) in props {
            let prop = self.doc.resolve_warn(prop, &mut built.req.warnings);
            if prop.get("xml").is_some() {
                built
                    .req
                    .warnings
                    .push(format!("xml encoding on `{name}` is not applied"));
            }
            let hint = literal_hint(&Value::Null, &prop);
            let include = required.iter().any(|r| r == name) || hint.is_some();
            if !include {
                continue;
            }
            if multipart && is_file(&prop) && hint.is_none() {
                built
                    .req
                    .warnings
                    .push(format!("file field `{name}` has no path; add it"));
                built.req.curl.flags.push("--form-string".into());
                built.req.curl.flags.push(format!("{name}="));
                continue;
            }
            if multipart && is_file(&prop) {
                if let Some(path) = hint.as_deref() {
                    built.req.warnings.push(format!(
                        "file field `{name}` points to `{path}`; check the path exists here"
                    ));
                    built.req.curl.flags.push("-F".into());
                    built
                        .req
                        .curl
                        .flags
                        .push(escape_dollars(&format!("{name}=@{path}"), &self.live));
                    continue;
                }
            }
            let value = if is_secret_name(name) {
                self.fresh_var(
                    &upper_snake(name),
                    &format!("field `{name}` looks like a secret"),
                )
            } else if let Some(hint) = hint.as_deref() {
                if let Some(word) = self.remember_example(name, hint) {
                    word
                } else {
                    escape_dollars(hint, &self.live)
                }
            } else {
                let sample = self.sample(&prop, 0, &mut built.req.warnings);
                match sample {
                    Value::String(s) if s.starts_with("${") => s,
                    other => escape_dollars(&scalar_text(&other), &self.live),
                }
            };
            let flag = if multipart && value.starts_with("${") {
                "--form-string"
            } else {
                flag
            };
            built.req.curl.flags.push(flag.into());
            built.req.curl.flags.push(format!("{name}={value}"));
        }
        if !multipart {
            set_header(built.req, "Content-Type", ctype);
        }
    }

    fn media_value(&mut self, media: &Value, warnings: &mut Vec<String>) -> Value {
        if let Some(example) = media_example(media) {
            return self.mask_secrets(example, warnings);
        }
        let schema = media
            .get("schema")
            .cloned()
            .unwrap_or(Value::Object(Map::new()));
        self.sample(&schema, 0, warnings)
    }

    /// Replaces secret-named object fields with variables. Examples are not written.
    fn mask_secrets(&mut self, value: Value, warnings: &mut Vec<String>) -> Value {
        match value {
            Value::Object(map) => {
                let mut out = Map::new();
                for (key, val) in map {
                    if is_secret_name(&key) {
                        let word = self.fresh_var(
                            &upper_snake(&key),
                            &format!("field `{key}` looks like a secret"),
                        );
                        warnings.push(format!(
                            "field `{key}` looks like a secret; the example was not written"
                        ));
                        out.insert(key, Value::String(word));
                    } else {
                        out.insert(key, self.mask_secrets(val, warnings));
                    }
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|v| self.mask_secrets(v, warnings))
                    .collect(),
            ),
            other => other,
        }
    }

    fn prepare_schema(&self, schema: &Value, warnings: &mut Vec<String>) -> Value {
        let resolved = self.doc.resolve_warn(schema, warnings);
        flatten_schema(&self.doc, &resolved, warnings)
    }

    fn sample(&mut self, schema: &Value, depth: usize, warnings: &mut Vec<String>) -> Value {
        if depth > SAMPLE_DEPTH {
            warnings.push("schema nested deeper than 4 levels; used null".into());
            return Value::Null;
        }
        let schema = self.prepare_schema(schema, warnings);
        if schema.get("xml").is_some() {
            warnings.push("xml encoding is not applied".into());
        }
        if let Some(value) = concrete_value(&schema) {
            return self.mask_secrets(value, warnings);
        }
        if let Some(branch) = schema
            .get("oneOf")
            .or_else(|| schema.get("anyOf"))
            .and_then(Value::as_array)
            .and_then(|a| a.first())
        {
            let keyword = if schema.get("oneOf").is_some() {
                "oneOf"
            } else {
                "anyOf"
            };
            warnings.push(format!("{keyword}: used the first schema"));
            return self.sample(branch, depth + 1, warnings);
        }
        if schema.get("properties").is_some() || schema_type(&schema).as_deref() == Some("object") {
            return self.sample_object(&schema, depth, warnings);
        }
        match schema_type(&schema).as_deref() {
            Some("array") => self.sample_array(&schema, depth, warnings),
            Some("string") => Value::String(sample_string(&schema)),
            Some("integer") => sample_number(&schema, true),
            Some("number") => sample_number(&schema, false),
            Some("boolean") => Value::Bool(true),
            Some("null") => Value::Null,
            _ => Value::String("string".into()),
        }
    }

    fn sample_object(&mut self, schema: &Value, depth: usize, warnings: &mut Vec<String>) -> Value {
        let Some(props) = schema.get("properties").and_then(Value::as_object) else {
            return Value::Object(Map::new());
        };
        let required = required_names(schema);
        let mut out = Map::new();
        for name in &required {
            if let Some(prop) = props.get(name) {
                out.insert(name.clone(), self.sample_prop(name, prop, depth, warnings));
            }
        }
        for (name, prop) in props {
            if out.contains_key(name) {
                continue;
            }
            let resolved = self.doc.resolve_warn(prop, warnings);
            if concrete_value(&flatten_schema(&self.doc, &resolved, warnings)).is_some()
                || is_secret_name(name)
            {
                out.insert(name.clone(), self.sample_prop(name, prop, depth, warnings));
            }
        }
        Value::Object(out)
    }

    fn sample_prop(
        &mut self,
        name: &str,
        schema: &Value,
        depth: usize,
        warnings: &mut Vec<String>,
    ) -> Value {
        if is_secret_name(name) {
            let word = self.fresh_var(
                &upper_snake(name),
                &format!("field `{name}` looks like a secret"),
            );
            warnings.push(format!(
                "field `{name}` looks like a secret; the example was not written"
            ));
            return Value::String(word);
        }
        self.sample(schema, depth + 1, warnings)
    }

    fn sample_array(&mut self, schema: &Value, depth: usize, warnings: &mut Vec<String>) -> Value {
        match schema.get("items") {
            Some(items) => Value::Array(vec![self.sample(items, depth + 1, warnings)]),
            None => Value::Array(Vec::new()),
        }
    }

    /// Binds a parameter to `${NAME}`. Secrets and credentials become placeholders.
    /// A non-secret scalar hint is written into every server environment.
    fn bind(&mut self, source: &str, secret: bool, hint: Option<&str>, note: &str) -> String {
        let name = self.out.vars.rename(source);
        self.live.insert(name.clone());
        if secret || is_secret_name(&name) {
            self.out.add_placeholder(&name, note);
            return format!("${{{name}}}");
        }
        if let Some(hint) = hint {
            let value = quote_env_value(hint);
            for env in &mut self.out.environments {
                if !env.vars.iter().any(|(k, _)| k == &name) {
                    env.vars.push((name.clone(), value.clone()));
                }
            }
        }
        format!("${{{name}}}")
    }

    /// A form field example. Returns `${NAME}` when the value is stored in an
    /// environment, or `None` when it should be inlined.
    fn remember_example(&mut self, source: &str, hint: &str) -> Option<String> {
        if self.out.environments.is_empty() {
            return None;
        }
        Some(self.bind(source, false, Some(hint), source))
    }

    fn fresh_var(&mut self, base: &str, note: &str) -> String {
        let name = self.out.vars.fresh(base);
        self.live.insert(name.clone());
        self.out.add_placeholder(&name, note);
        format!("${{{name}}}")
    }

    fn cached_var(&mut self, key: &str, base: &str, note: &str) -> String {
        if let Some(word) = self.schemes.get(key) {
            return word.clone();
        }
        let word = self.fresh_var(base, note);
        self.schemes.insert(key.to_string(), word.clone());
        word
    }
}

fn flatten_schema(doc: &Doc, schema: &Value, warnings: &mut Vec<String>) -> Value {
    let schema = match doc.resolve(schema, &mut Vec::new()) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(e);
            return Value::Null;
        }
    };
    let Some(all) = schema.get("allOf").and_then(Value::as_array) else {
        return schema;
    };
    let mut combined = Map::new();
    for part in all {
        let part = flatten_schema(doc, part, warnings);
        if let Some(obj) = part.as_object() {
            merge_schema(&mut combined, obj);
        }
    }
    if let Some(obj) = schema.as_object() {
        let mut parent = obj.clone();
        parent.remove("allOf");
        merge_schema(&mut combined, &parent);
    }
    Value::Object(combined)
}

fn merge_schema(into: &mut Map<String, Value>, from: &Map<String, Value>) {
    for (key, value) in from {
        match key.as_str() {
            "properties" => {
                let slot = into
                    .entry(String::from("properties"))
                    .or_insert_with(|| Value::Object(Map::new()));
                if let (Some(dst), Some(src)) = (slot.as_object_mut(), value.as_object()) {
                    for (name, schema) in src {
                        dst.insert(name.clone(), schema.clone());
                    }
                }
            }
            "required" => {
                let mut names = required_list(into.get("required"));
                for name in required_list(Some(value)) {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
                into.insert(
                    "required".into(),
                    Value::Array(names.into_iter().map(Value::String).collect()),
                );
            }
            _ => {
                into.insert(key.clone(), value.clone());
            }
        }
    }
}

fn required_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn required_names(schema: &Value) -> Vec<String> {
    required_list(schema.get("required"))
}

fn concrete_value(schema: &Value) -> Option<Value> {
    if let Some(v) = schema.get("example").filter(|v| !v.is_null()) {
        return Some(v.clone());
    }
    if let Some(v) = schema.get("default").filter(|v| !v.is_null()) {
        return Some(v.clone());
    }
    if let Some(v) = schema.get("const").filter(|v| !v.is_null()) {
        return Some(v.clone());
    }
    schema
        .get("enum")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().find(|v| !v.is_null()))
        .cloned()
}

fn sample_string(schema: &Value) -> String {
    if schema.get("format").and_then(Value::as_str) == Some("binary") {
        return String::new();
    }
    match schema.get("format").and_then(Value::as_str) {
        Some("email") => "user@example.com",
        Some("date") => "2020-01-01",
        Some("date-time") => "2020-01-01T00:00:00Z",
        Some("uuid") => "00000000-0000-4000-8000-000000000000",
        _ => "string",
    }
    .to_string()
}

fn sample_number(schema: &Value, integer: bool) -> Value {
    let min = schema.get("minimum").and_then(Value::as_f64);
    let exclusive = schema.get("exclusiveMinimum");
    let start = if let Some(n) = exclusive.and_then(Value::as_f64) {
        Some(n)
    } else if exclusive.and_then(Value::as_bool) == Some(true) {
        min.map(|n| if integer { n + 1.0 } else { n })
    } else {
        min
    };
    match start {
        Some(n) if integer && n.is_finite() => Value::from(n.ceil() as i64),
        Some(n) if n.is_finite() && n.fract() == 0.0 => Value::from(n as i64),
        Some(n) if n.is_finite() => serde_json::Number::from_f64(n)
            .map(Value::Number)
            .unwrap_or(Value::from(0)),
        _ => Value::from(0),
    }
}

fn schema_type(schema: &Value) -> Option<String> {
    match schema.get("type") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .map(str::to_string),
        _ => None,
    }
}

fn is_file(schema: &Value) -> bool {
    matches!(
        schema.get("format").and_then(Value::as_str),
        Some("binary" | "byte")
    )
}

fn literal_hint(param: &Value, schema: &Value) -> Option<String> {
    scalar_text_opt(param.get("example"))
        .or_else(|| first_example(param.get("examples")))
        .or_else(|| scalar_text_opt(schema.get("example")))
        .or_else(|| scalar_text_opt(schema.get("default")))
        .or_else(|| scalar_text_opt(schema.get("const")))
        .or_else(|| {
            schema
                .get("enum")
                .and_then(Value::as_array)
                .and_then(|a| a.iter().find_map(|v| scalar_text_opt(Some(v))))
        })
}

fn first_example(examples: Option<&Value>) -> Option<String> {
    let map = examples?.as_object()?;
    for value in map.values() {
        if let Some(text) = scalar_text_opt(value.get("value").or(Some(value))) {
            return Some(text);
        }
    }
    None
}

fn scalar_text_opt(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        _ => None,
    }
}

fn scalar_text(value: &Value) -> String {
    scalar_text_opt(Some(value)).unwrap_or_else(|| value.to_string())
}

fn media_example(media: &Value) -> Option<Value> {
    if let Some(v) = media.get("example").filter(|v| !v.is_null()) {
        return Some(v.clone());
    }
    let map = media.get("examples")?.as_object()?;
    for value in map.values() {
        if let Some(v) = value.get("value").filter(|v| !v.is_null()) {
            return Some(v.clone());
        }
    }
    None
}

fn pick_media(content: &Map<String, Value>) -> Option<(&str, &Value)> {
    const RANK: &[&str] = &[
        "application/json",
        "application/x-www-form-urlencoded",
        "multipart/form-data",
        "text/plain",
    ];
    for wanted in RANK {
        if let Some((key, value)) = content.iter().find(|(k, _)| media_base(k) == *wanted) {
            return Some((key, value));
        }
    }
    content.iter().find_map(|(key, value)| {
        let resolved = value;
        let has_example = resolved
            .get("example")
            .is_some_and(|v| !v.is_null() && v.is_string())
            || resolved
                .get("examples")
                .and_then(Value::as_object)
                .is_some_and(|m| {
                    m.values()
                        .any(|e| e.get("value").is_some_and(Value::is_string))
                });
        has_example.then_some((key.as_str(), resolved))
    })
}

fn media_base(content_type: &str) -> &str {
    content_type
        .split(';')
        .next()
        .unwrap_or(content_type)
        .trim()
}

fn style_of(param: &Value, location: &str) -> String {
    param
        .get("style")
        .and_then(Value::as_str)
        .unwrap_or(match location {
            "query" | "cookie" => "form",
            _ => "simple",
        })
        .to_string()
}

fn expect_status(op: &Value, doc: &Doc, warnings: &mut Vec<String>) -> Option<String> {
    let responses = op.get("responses")?;
    let responses = match doc.resolve(responses, &mut Vec::new()) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("responses could not be read: {e}"));
            return None;
        }
    };
    let map = responses.as_object()?;
    let mut detail = false;
    for response in map.values() {
        let response = match doc.resolve(response, &mut Vec::new()) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(e);
                continue;
            }
        };
        if nonempty_object(response.get("content"))
            || nonempty_object(response.get("headers"))
            || nonempty_object(response.get("links"))
        {
            detail = true;
        }
    }
    let mut best_2xx: Option<u16> = None;
    let mut first: Option<String> = None;
    for key in map.keys() {
        if let Ok(code) = key.parse::<u16>() {
            if !(100..=599).contains(&code) {
                continue;
            }
            if first.is_none() {
                first = Some(code.to_string());
            }
            if (200..300).contains(&code) {
                best_2xx = Some(best_2xx.map_or(code, |c| c.min(code)));
            }
        } else if first.is_none() && is_status_class(key) {
            first = Some(key.to_ascii_lowercase());
        }
    }
    if detail {
        warnings.push(
            "response body, headers and links are not imported; only the status code is kept"
                .into(),
        );
    }
    if let Some(code) = best_2xx {
        return Some(code.to_string());
    }
    if first.is_some() {
        return first;
    }
    warnings.push("no status code declared".into());
    None
}

fn is_status_class(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    let Some(class) = lower.strip_suffix("xx") else {
        return false;
    };
    matches!(class, "1" | "2" | "3" | "4" | "5")
}

fn operation_name(op: &Value, method: &str, path: &str) -> String {
    let name = op
        .get("operationId")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            op.get("summary")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .map(one_line)
        .unwrap_or_else(|| format!("{method} {path}"));
    if name.is_empty() {
        format!("{method} {path}")
    } else {
        name
    }
}

fn op_tags(op: &Value) -> Vec<String> {
    op.get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn nonempty_object(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_object)
        .is_some_and(|m| !m.is_empty())
        || value
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
}

fn collect_params(value: Option<&Value>, out: &mut Vec<Value>) {
    if let Some(list) = value.and_then(Value::as_array) {
        out.extend(list.iter().cloned());
    }
}

fn set_header(req: &mut ImportedRequest, name: &str, value: &str) {
    if req
        .curl
        .headers
        .iter()
        .any(|h| h.name.eq_ignore_ascii_case(name))
    {
        return;
    }
    req.curl.headers.push(Header {
        name: name.to_string(),
        value: value.to_string(),
    });
}

fn preview_server(server: &Value) -> String {
    let url = server.get("url").and_then(Value::as_str).unwrap_or("");
    let variables = server.get("variables").and_then(Value::as_object);
    map_template(url, variables, &mut |name, var| {
        default_str(var).unwrap_or_else(|| format!("{{{name}}}"))
    })
}

fn map_template(
    url: &str,
    variables: Option<&Map<String, Value>>,
    replace: &mut dyn FnMut(&str, Option<&Value>) -> String,
) -> String {
    let mut out = String::new();
    let mut rest = url;
    while let Some(start) = rest.find('{') {
        let Some(end) = rest[start + 1..].find('}') else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..start]);
        let name = &rest[start + 1..start + 1 + end];
        let var = variables.and_then(|map| map.get(name));
        out.push_str(&replace(name, var));
        rest = &rest[start + 1 + end + 1..];
    }
    out.push_str(rest);
    out
}

fn default_str(var: Option<&Value>) -> Option<String> {
    var?.get("default")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn enum_others(var: Option<&Value>, default: &str) -> Option<String> {
    let values: Vec<&str> = var?
        .get("enum")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| *s != default)
        .collect();
    if values.is_empty() {
        None
    } else {
        Some(values.join(", "))
    }
}

fn encode_query(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'[' | b']' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn escape_dollars(text: &str, live: &BTreeSet<String>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' {
            if let Some(name) = live_var_at(&chars, i, live) {
                out.push('$');
                out.push('{');
                out.push_str(&name);
                out.push('}');
                i += name.len() + 3;
                continue;
            }
            out.push('\\');
            out.push('$');
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn live_var_at(chars: &[char], i: usize, live: &BTreeSet<String>) -> Option<String> {
    if chars.get(i + 1) != Some(&'{') {
        return None;
    }
    let rest: String = chars[i + 2..].iter().collect();
    let name: String = rest.chars().take_while(|c| *c != '}').collect();
    if name.is_empty() || !rest[name.len()..].starts_with('}') {
        return None;
    }
    live.contains(&name).then_some(name)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Folders {
    items: Vec<(String, Vec<ImportedRequest>)>,
}

impl Folders {
    fn new(doc: &Value) -> Self {
        let mut items = Vec::new();
        if let Some(tags) = doc.get("tags").and_then(Value::as_array) {
            for tag in tags {
                if let Some(name) = tag.get("name").and_then(Value::as_str) {
                    let name = name.trim();
                    if !name.is_empty() && !items.iter().any(|(n, _)| n == name) {
                        items.push((name.to_string(), Vec::new()));
                    }
                }
            }
        }
        Self { items }
    }

    fn push(&mut self, name: &str, req: ImportedRequest) {
        if let Some((_, list)) = self.items.iter_mut().find(|(n, _)| n == name) {
            list.push(req);
            return;
        }
        self.items.push((name.to_string(), vec![req]));
    }

    fn finish(self) -> Vec<ImportedItem> {
        self.items
            .into_iter()
            .filter(|(_, reqs)| !reqs.is_empty())
            .map(|(name, reqs)| {
                ImportedItem::Folder(ImportedFolder {
                    name,
                    items: reqs
                        .into_iter()
                        .map(|r| ImportedItem::Request(Box::new(r)))
                        .collect(),
                    warnings: Vec::new(),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str) -> ImportedCollection {
        read(text).unwrap()
    }

    fn flat(c: &ImportedCollection) -> Vec<&ImportedRequest> {
        fn walk<'a>(folder: &'a ImportedFolder, out: &mut Vec<&'a ImportedRequest>) {
            for item in &folder.items {
                match item {
                    ImportedItem::Folder(sub) => walk(sub, out),
                    ImportedItem::Request(req) => out.push(req),
                }
            }
        }
        let mut out = Vec::new();
        walk(&c.root, &mut out);
        out
    }

    fn by_name<'a>(c: &'a ImportedCollection, name: &str) -> &'a ImportedRequest {
        flat(c)
            .into_iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("no request {name}"))
    }

    fn messages(c: &ImportedCollection) -> Vec<String> {
        let mut out = c.root.warnings.clone();
        fn walk(folder: &ImportedFolder, out: &mut Vec<String>) {
            out.extend(folder.warnings.clone());
            for item in &folder.items {
                match item {
                    ImportedItem::Folder(sub) => walk(sub, out),
                    ImportedItem::Request(req) => out.extend(req.warnings.clone()),
                }
            }
        }
        walk(&c.root, &mut out);
        out
    }

    #[test]
    fn petstore_yaml_becomes_runnable_requests() {
        let c = load(include_str!("../../tests/fixtures/openapi/petstore.yaml"));
        assert_eq!(c.name, "Swagger Petstore");
        assert_eq!(c.environments.len(), 2);
        assert_eq!(c.environments[0].name, "Production");
        assert!(
            c.environments[0]
                .vars
                .iter()
                .any(|(k, v)| { k == "BASE_URL" && v == "https://petstore.swagger.io/v1" })
        );
        assert!(
            c.environments[0]
                .vars
                .iter()
                .any(|(k, v)| k == "STATUS" && v == "available")
        );
        assert!(
            !c.environments
                .iter()
                .any(|e| e.vars.iter().any(|(k, _)| k == "TOKEN"))
        );
        assert!(c.placeholders.iter().any(|p| p.name == "TOKEN"));

        let list = by_name(&c, "listPets");
        assert_eq!(list.curl.method, "GET");
        assert_eq!(list.curl.url, "${BASE_URL}/pets?status=${STATUS}");
        assert!(list.comments.iter().any(|c| c == "# @safe"));
        assert_eq!(list.expects, vec!["status 200".to_string()]);
        assert!(list.warnings.iter().any(|w| w.contains("also tagged")));
        assert!(list.warnings.iter().any(|w| w.contains("optional query")));
        assert!(
            list.curl
                .headers
                .iter()
                .any(|h| h.name == "Authorization" && h.value == "Bearer ${TOKEN}")
        );

        let create = by_name(&c, "createPet");
        assert_eq!(create.curl.method, "POST");
        assert_eq!(create.curl.body.as_deref(), Some(r#"{"name":"Rex"}"#));
        assert!(
            create
                .curl
                .headers
                .iter()
                .any(|h| h.name == "Content-Type" && h.value == "application/json")
        );
        assert_eq!(create.expects, vec!["status 201".to_string()]);

        let get = by_name(&c, "getPet");
        assert_eq!(get.curl.url, "${BASE_URL}/pets/${PET_ID}");
        assert!(get.comments.iter().any(|c| c == "# @safe"));

        let rendered = super::super::render(&c);
        let bad: Vec<_> = rendered
            .report
            .warnings
            .iter()
            .filter(|w| w.message.contains("raw mode") || w.message.contains("read back"))
            .map(|w| w.message.clone())
            .collect();
        assert!(bad.is_empty(), "{bad:?}");
        assert!(rendered.report.requests >= 3);
    }

    #[test]
    fn messy_spec_reports_what_it_drops() {
        let c = load(include_str!("../../tests/fixtures/openapi/messy.json"));
        let text = messages(&c).join("\n");
        for needle in [
            "webhooks are not imported",
            "external $ref",
            "oneOf: used the first schema",
            "security alternatives were not applied",
            "no status code declared",
            "callbacks are not imported",
            "only the status code is kept",
        ] {
            assert!(text.contains(needle), "missing `{needle}` in {text}");
        }
        assert!(c.placeholders.iter().any(|p| p.name == "BASE_URL"));
        let echo = by_name(&c, "echo");
        assert!(echo.curl.flags.iter().any(|f| f == "-b"));
        assert!(echo.curl.flags.iter().any(|f| f.contains("session_key=")));
        assert_eq!(echo.curl.body.as_deref(), Some(r#"{"a":"string"}"#));
        assert_eq!(echo.expects, vec!["status 204".to_string()]);

        let rendered = super::super::render(&c);
        let bad: Vec<_> = rendered
            .report
            .warnings
            .iter()
            .filter(|w| w.message.contains("raw mode") || w.message.contains("read back"))
            .map(|w| w.message.clone())
            .collect();
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn rejects_swagger_and_unknown_versions() {
        let err = read("swagger: \"2.0\"\ninfo:\n  title: Old\n").unwrap_err();
        assert!(err.to_string().contains("Swagger 2.0"), "{err}");
        let err = read("{\"openapi\":\"2.0\",\"info\":{\"title\":\"X\"}}").unwrap_err();
        assert!(
            err.to_string().contains("unsupported OpenAPI version"),
            "{err}"
        );
        let err = read("{}").unwrap_err();
        assert!(err.to_string().contains("missing `openapi`"), "{err}");
    }

    #[test]
    fn openapi_31_siblings_override_the_ref() {
        let spec = r#"
openapi: 3.1.0
info: {title: Sib}
paths:
  /x:
    post:
      operationId: send
      requestBody:
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/A'
              example: {n: from-sibling}
      responses:
        "200": {description: ok}
components:
  schemas:
    A:
      type: object
      properties:
        n: {type: string, example: from-target}
"#;
        let c = load(spec);
        assert_eq!(
            by_name(&c, "send").curl.body.as_deref(),
            Some(r#"{"n":"from-sibling"}"#)
        );

        let spec30 = spec.replacen("3.1.0", "3.0.3", 1);
        let c = load(&spec30);
        assert_eq!(
            by_name(&c, "send").curl.body.as_deref(),
            Some(r#"{"n":"from-target"}"#)
        );
    }

    #[test]
    fn basic_auth_deep_object_and_header() {
        let c = load(
            r#"
openapi: 3.0.3
info: {title: Bits}
servers:
  - url: https://{host}/v1
    variables:
      host: {}
paths:
  /search:
    post:
      operationId: search
      parameters:
        - name: X-Request-Id
          in: header
          required: true
          schema: {type: string, format: uuid}
        - name: filter
          in: query
          required: true
          style: deepObject
          schema:
            type: object
            required: [city]
            properties:
              city: {type: string, example: Paris}
      requestBody:
        content:
          multipart/form-data:
            schema:
              type: object
              required: [note, avatar]
              properties:
                note: {type: string, example: hi}
                avatar: {type: string, format: binary}
      responses:
        "204": {description: empty}
security:
  - basic: []
components:
  securitySchemes:
    basic: {type: http, scheme: basic}
"#,
        );
        let req = by_name(&c, "search");
        assert!(req.curl.flags.iter().any(|f| f == "-u"));
        assert!(
            req.curl
                .flags
                .windows(2)
                .any(|w| w[0] == "-u" && w[1].contains("${USER}") && w[1].contains("${PASSWORD}"))
        );
        assert!(
            req.curl
                .headers
                .iter()
                .any(|h| h.name == "X-Request-Id" && h.value == "${X_REQUEST_ID}")
        );
        assert!(req.curl.url.contains("filter[city]=${FILTER_CITY}"));
        assert!(req.warnings.iter().any(|w| w.contains("deepObject")));
        assert!(
            req.warnings
                .iter()
                .any(|w| w.contains("file field `avatar`"))
        );
        assert!(c.placeholders.iter().any(|p| p.name == "HOST"));
        assert!(
            messages(&c)
                .iter()
                .any(|m| m.contains("not expanded again"))
        );
        let rendered = super::super::render(&c);
        let bad: Vec<_> = rendered
            .report
            .warnings
            .iter()
            .filter(|w| w.message.contains("raw mode") || w.message.contains("read back"))
            .map(|w| w.message.clone())
            .collect();
        assert!(
            bad.is_empty(),
            "{bad:?}\n{}",
            rendered
                .files
                .iter()
                .map(|(p, t)| format!("{p}\n{t}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}
