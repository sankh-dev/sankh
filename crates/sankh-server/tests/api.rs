use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use sankh_server::{AppState, Registry, app};
use serde_json::{Value, json};
use std::sync::{Arc, Once};
use tower::ServiceExt;

static CONFIG: Once = Once::new();

/// All tests share one isolated workspace file and data dir.
fn isolate_config() {
    CONFIG.call_once(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        // SAFETY: set once, before any test reads them.
        unsafe {
            std::env::set_var("SANKH_CONFIG_DIR", dir.join("config"));
            std::env::set_var("SANKH_DATA_DIR", dir.join("data"));
        }
    });
}

fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
    isolate_config();
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        let p = dir.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }
    dir
}

/// A session state over `dirs` (no Scratch); returns the collection ids in order.
fn state_of(dirs: &[&tempfile::TempDir], token: Option<&str>) -> (Arc<AppState>, Vec<String>) {
    let paths: Vec<_> = dirs.iter().map(|d| d.path().to_path_buf()).collect();
    let registry = Registry::session(&paths, false).unwrap();
    let ids = registry.slots().iter().map(|s| s.id.clone()).collect();
    let state = AppState::new(registry, token.map(String::from), "127.0.0.1", vec![]);
    (Arc::new(state), ids)
}

fn state(dir: &tempfile::TempDir, token: Option<&str>) -> (Arc<AppState>, String) {
    let (s, ids) = state_of(&[dir], token);
    (s, ids[0].clone())
}

async fn call(
    state: &Arc<AppState>,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "localhost:4747");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let resp = app(state.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes)
        .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into()));
    (status, json)
}

/// Starts a run and returns its parsed events.
async fn run(s: &Arc<AppState>, cid: &str, body: Value) -> (StatusCode, Vec<Value>, Value) {
    let (status, started) = call(s, "POST", &format!("/api/c/{cid}/run"), &[], Some(body)).await;
    if status != StatusCode::OK {
        return (status, vec![], started);
    }
    let id = started["id"].as_str().unwrap();
    let (_, events) = call(s, "GET", &format!("/api/runs/{id}/events"), &[], None).await;
    let events = events
        .as_str()
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    (status, events, started)
}

#[tokio::test]
async fn token_is_required_when_configured() {
    let d = folder(&[("a.sh", "curl x\n")]);
    let (s, cid) = state(&d, Some("s3cret"));
    let tree = format!("/api/c/{cid}/tree");
    assert_eq!(
        call(&s, "GET", &tree, &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let bad = [("authorization", "Bearer nope")];
    assert_eq!(
        call(&s, "GET", &tree, &bad, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let good = [("authorization", "Bearer s3cret")];
    assert_eq!(call(&s, "GET", &tree, &good, None).await.0, StatusCode::OK);
    assert_eq!(
        call(&s, "GET", "/api/info", &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );
    // Static UI does not need the token.
    assert_eq!(call(&s, "GET", "/", &[], None).await.0, StatusCode::OK);
}

#[tokio::test]
async fn reveal_is_local_only() {
    let d = folder(&[("a.sh", "curl x\n")]);
    let (s, _) = state(&d, None);
    let (_, info) = call(&s, "GET", "/api/info", &[], None).await;
    assert_eq!(info["can_reveal"], true);
    let (status, _) = call(&s, "POST", "/api/c/nope/reveal", &[], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let paths = vec![d.path().to_path_buf()];
    let registry = Registry::session(&paths, false).unwrap();
    let cid = registry.slots()[0].id.clone();
    let remote = Arc::new(AppState::new(registry, Some("t".into()), "0.0.0.0", vec![]));
    let auth = [("authorization", "Bearer t")];
    let (_, info) = call(&remote, "GET", "/api/info", &auth, None).await;
    assert_eq!(info["can_reveal"], false);
    let reveal = format!("/api/c/{cid}/reveal");
    let (status, _) = call(&remote, "POST", &reveal, &auth, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn rejects_foreign_hosts_and_origins() {
    let d = folder(&[("a.sh", "curl x\n")]);
    let (s, cid) = state(&d, None);
    let tree = format!("/api/c/{cid}/tree");
    let mut req = Request::builder()
        .uri(&tree)
        .header(header::HOST, "evil.example:4747")
        .body(Body::empty())
        .unwrap();
    let resp = app(s.clone()).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "DNS rebinding host");

    let origin = [("origin", "https://evil.example")];
    assert_eq!(
        call(&s, "GET", &tree, &origin, None).await.0,
        StatusCode::FORBIDDEN
    );
    let same = [("origin", "http://localhost:4747")];
    assert_eq!(call(&s, "GET", &tree, &same, None).await.0, StatusCode::OK);

    req = Request::builder()
        .uri(&tree)
        .header(header::HOST, "127.0.0.1:4747")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app(s).oneshot(req).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn blocks_path_traversal_in_every_collection() {
    let a = folder(&[("a.sh", "curl x\n")]);
    let b = folder(&[("b.sh", "curl x\n")]);
    let (s, ids) = state_of(&[&a, &b], None);
    for cid in &ids {
        for rel in [
            "..%2F..%2Fetc%2Fevil.sh",
            "%2Fetc%2Fevil.sh",
            "sub/..%2F..%2Fx.sh",
        ] {
            let uri = format!("/api/c/{cid}/request/{rel}");
            let (status, _) = call(&s, "PUT", &uri, &[], Some(json!({ "content": "x" }))).await;
            assert!(
                status == StatusCode::FORBIDDEN || status == StatusCode::BAD_REQUEST,
                "{uri}: {status}"
            );
        }
        let (status, _) = call(&s, "GET", &format!("/api/c/{cid}/request/a.txt"), &[], None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    // A file from one collection cannot be read through another.
    let (status, _) = call(
        &s,
        "GET",
        &format!("/api/c/{}/request/a.sh", ids[1]),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&s, "GET", "/api/c/nope/tree", &[], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

async fn upload(s: &Arc<AppState>, cid: &str, rel: &str, bytes: &[u8]) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/c/{cid}/files/{rel}"))
        .header(header::HOST, "localhost:4747")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes.to_vec()))
        .unwrap();
    let resp = app(s.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn lists_and_uploads_collection_files() {
    let dir = folder(&[
        ("a.sh", "curl x\n"),
        ("data/body.json", "{}"),
        (".hidden/x", "x"),
    ]);
    let (s, cid) = state(&dir, None);

    let (status, root) = call(&s, "GET", &format!("/api/c/{cid}/files"), &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(root["parent"], Value::Null);
    assert_eq!(root["dirs"], json!([{ "name": "data", "path": "data" }]));
    assert_eq!(root["files"][0]["path"], "a.sh");
    let (_, data) = call(
        &s,
        "GET",
        &format!("/api/c/{cid}/files?dir=data"),
        &[],
        None,
    )
    .await;
    assert_eq!(data["parent"], "");
    assert_eq!(
        data["files"],
        json!([{ "name": "body.json", "path": "data/body.json", "size": 2 }])
    );

    let png = [0x89, b'P', b'N', b'G', 0, 1, 2];
    let (status, body) = upload(&s, &cid, "files/logo.png", &png).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["path"], "files/logo.png");
    assert_eq!(
        std::fs::read(dir.path().join("files/logo.png")).unwrap(),
        png
    );

    let (status, _) = upload(&s, &cid, "files/logo.png", b"other").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        std::fs::read(dir.path().join("files/logo.png")).unwrap(),
        png
    );

    for rel in [
        "a.sh",
        "new.sh",
        "environments/dev.txt",
        "x/.env",
        ".env.local",
        "sankh.toml",
        ".hidden/y",
        "..%2Fevil.txt",
        "%2Ftmp%2Fevil.txt",
        "files/",
    ] {
        let (status, _) = upload(&s, &cid, rel, b"x").await;
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::FORBIDDEN,
            "{rel}: {status}"
        );
    }
    let (status, _) = call(
        &s,
        "GET",
        &format!("/api/c/{cid}/files?dir=..%2F.."),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn manages_environments_and_env_local() {
    let d = folder(&[
        ("sankh.toml", "name = \"E\"\ndefault_env = \"dev\"\n"),
        (
            "environments/dev.env",
            "# dev\nBASE_URL=http://x\nAPI=\"${BASE_URL}/v1\"\n",
        ),
    ]);
    let (s, cid) = state(&d, None);
    let c = |p: &str| format!("/api/c/{cid}{p}");

    let (status, file) = call(&s, "GET", &c("/envs/dev/file"), &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        file["vars"][1],
        json!({ "name": "API", "value": "${BASE_URL}/v1", "secret": false })
    );

    let vars = json!({ "vars": [
        { "name": "BASE_URL", "value": "http://y" },
        { "name": "API", "value": "${BASE_URL}/v1" },
        { "name": "API_TOKEN", "value": "t0ken" },
    ]});
    let (status, file) = call(&s, "PUT", &c("/envs/dev/file"), &[], Some(vars)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(file["vars"][2]["secret"], true);
    assert_eq!(
        std::fs::read_to_string(d.path().join("environments/dev.env")).unwrap(),
        "# dev\nBASE_URL=http://y\nAPI=\"${BASE_URL}/v1\"\nAPI_TOKEN=t0ken\n"
    );
    let bad = json!({ "vars": [{ "name": "1BAD", "value": "" }] });
    let (status, _) = call(&s, "PUT", &c("/envs/dev/file"), &[], Some(bad)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let body = json!({ "name": "staging", "copy_from": "dev" });
    let (status, _) = call(&s, "POST", &c("/envs"), &[], Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&s, "POST", &c("/envs"), &[], Some(body)).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _) = call(
        &s,
        "PATCH",
        &c("/envs/dev"),
        &[],
        Some(json!({ "name": "local" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, envs) = call(&s, "GET", &c("/envs"), &[], None).await;
    assert_eq!(
        envs,
        json!({ "envs": ["local", "staging"], "default": "local" })
    );

    let (status, _) = call(
        &s,
        "PUT",
        &c("/default-env"),
        &[],
        Some(json!({ "name": "staging" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&s, "DELETE", &c("/envs/staging"), &[], None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, envs) = call(&s, "GET", &c("/envs"), &[], None).await;
    assert_eq!(envs, json!({ "envs": ["local"], "default": null }));

    for name in ["..%2Fsankh", "..", "Bad"] {
        let (status, _) = call(&s, "DELETE", &c(&format!("/envs/{name}")), &[], None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{name}");
    }

    let (_, local) = call(&s, "GET", &c("/env-local"), &[], None).await;
    assert_eq!(local, json!({ "vars": [] }));
    let vars = json!({ "vars": [{ "name": "TOKEN", "value": "real" }] });
    let (status, _) = call(&s, "PUT", &c("/env-local"), &[], Some(vars)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(d.path().join(".env.local")).unwrap(),
        "TOKEN=real\n"
    );
}

#[tokio::test]
async fn reports_unset_and_missing_variables() {
    let d = folder(&[
        (
            "environments/dev.env",
            "BASE_URL=http://x\nAPI_KEY=changeme\nEMPTY=\n",
        ),
        (".env.local", "LOCAL_ONLY=1\n"),
        (
            "01-login.sh",
            "# @capture TOKEN=.token\ncurl \"$BASE_URL/login\" -H \"X-Key: $API_KEY\"\n",
        ),
        (
            "02-me.sh",
            "curl \"$BASE_URL/me?e=$EMPTY\" -H \"Authorization: Bearer $TOKEN\" -H \"X: ${SANKH_NOPE_VAR}\"\n",
        ),
    ]);
    let (s, cid) = state(&d, None);
    let (status, body) = call(&s, "GET", &format!("/api/c/{cid}/envs/dev"), &[], None).await;
    assert_eq!(status, StatusCode::OK);
    let unset: Vec<&str> = body["vars"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["unset"] == true)
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(unset, ["API_KEY", "EMPTY"]);
    let source = |name: &str| {
        body["vars"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == name)
            .map(|v| v["source"].clone())
    };
    assert_eq!(source("BASE_URL"), Some(json!("file")));
    assert_eq!(source("LOCAL_ONLY"), Some(json!("local")));
    assert_eq!(
        body["refs"],
        json!({
            "API_KEY": "unset",
            "BASE_URL": "ok",
            "EMPTY": "unset",
            "SANKH_NOPE_VAR": "missing",
            "TOKEN": "runtime",
        })
    );
}

#[tokio::test]
async fn reads_writes_and_renders_requests() {
    let dir = folder(&[(
        "users/01-list.sh",
        "# @name List\n# @expect status 200\ncurl -sS \"$BASE_URL/users\"\n",
    )]);
    let (s, cid) = state(&dir, None);
    let (status, body) = call(
        &s,
        "GET",
        &format!("/api/c/{cid}/request/users/01-list.sh"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["request"]["name"], "List");
    assert_eq!(body["form"]["curl"]["url"], "$BASE_URL/users");

    let mut form = body["form"].clone();
    form["name"] = json!("List users");
    let (_, rendered) = call(
        &s,
        "POST",
        "/api/render",
        &[],
        Some(json!({ "form": form })),
    )
    .await;
    let content = rendered["content"].as_str().unwrap().to_string();
    assert!(content.contains("# @name List users"));

    let (status, _) = call(
        &s,
        "PUT",
        &format!("/api/c/{cid}/request/users/02-new.sh"),
        &[],
        Some(json!({ "content": content })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(dir.path().join("users/02-new.sh").is_file());

    let (_, imported) = call(
        &s,
        "POST",
        "/api/import",
        &[],
        Some(json!({ "curl": "curl 'https://x.dev/a' -H 'Accept: */*'", "name": "A" })),
    )
    .await;
    assert!(imported["content"].as_str().unwrap().contains("# @name A"));

    let (_, tree) = call(&s, "GET", &format!("/api/c/{cid}/tree"), &[], None).await;
    assert_eq!(tree["children"][0]["children"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn runs_stream_results_and_keep_captures_per_collection() {
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.path("/login");
        then.status(200)
            .json_body(json!({ "token": "abcd-1234-token" }));
    });
    server.mock(|when, then| {
        when.path("/me")
            .header("authorization", "Bearer abcd-1234-token");
        then.status(200).json_body(json!({ "id": 1 }));
    });
    let env = format!("BASE_URL={}\n", server.base_url());
    let me =
        "# @expect json .id == 1\ncurl -sS \"$BASE_URL/me\" -H \"Authorization: Bearer $TOKEN\"\n";
    let users = folder(&[
        ("environments/dev.env", &env),
        (
            "01-login.sh",
            "# @capture TOKEN=.token\ncurl -sS \"$BASE_URL/login\"\n",
        ),
        ("02-me.sh", me),
    ]);
    let payments = folder(&[("environments/dev.env", &env), ("02-me.sh", me)]);
    let (s, ids) = state_of(&[&users, &payments], None);
    let (a, b) = (&ids[0], &ids[1]);

    let (status, events, _) = run(&s, a, json!({ "path": "", "env": "dev" })).await;
    assert_eq!(status, StatusCode::OK);
    let kinds: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        ["start", "running", "result", "running", "result", "done"]
    );
    assert_eq!(events[0]["collection"], a.as_str());
    assert_eq!(events[5]["summary"]["passed"], 2);
    // The local UI shows real values; only CLI and MCP output is masked.
    let login = &events[2]["result"];
    assert_eq!(login["captures"][0]["value"], "abcd-1234-token");
    assert!(
        login["response"]["body"]
            .as_str()
            .unwrap()
            .contains("abcd-1234-token")
    );

    // Captures persist for the session: running 02 alone still has TOKEN.
    let (_, events, _) = run(&s, a, json!({ "path": "02-me.sh", "env": "dev" })).await;
    assert_eq!(events.last().unwrap()["summary"]["passed"], 1);

    // ...but only within that collection, where it is caught before sending.
    let (_, events, _) = run(&s, b, json!({ "path": "02-me.sh", "env": "dev" })).await;
    let kinds: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["start", "result", "blocked", "done"]);
    let rejected = &events[1]["result"];
    assert_eq!(rejected["error_kind"], "config");
    assert!(
        rejected["error"]
            .as_str()
            .unwrap()
            .contains("variable TOKEN is not defined"),
        "{rejected}"
    );
    assert_eq!(rejected["diagnostics"][0]["line"], 2);
    assert_eq!(rejected["diagnostics"][0]["column"], 51);
    assert_eq!(events.last().unwrap()["summary"]["passed"], 0);
    let (_, vars) = call(&s, "GET", &format!("/api/c/{b}/envs/dev"), &[], None).await;
    assert!(!serde_json::to_string(&vars).unwrap().contains("capture"));

    // Unlinking forgets the collection's captures.
    let (status, _) = call(&s, "DELETE", &format!("/api/collections/{a}"), &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(s.captures.lock().unwrap().keys().all(|(c, _)| c != a));
    drop((users, payments));
}

#[tokio::test]
async fn runs_can_be_cancelled_and_honour_timeouts() {
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.path("/slow");
        then.status(200)
            .delay(std::time::Duration::from_secs(20))
            .body("late");
    });
    let env = format!("BASE_URL={}\n", server.base_url());
    let dir = folder(&[
        ("environments/dev.env", &env),
        ("01-slow.sh", "curl -sS \"$BASE_URL/slow\"\n"),
        ("02-next.sh", "curl -sS \"$BASE_URL/slow\"\n"),
        (
            "quick/01-limited.sh",
            "# @timeout 300ms\ncurl -sS \"$BASE_URL/slow\"\n",
        ),
    ]);
    let (s, cid) = state(&dir, None);

    let (status, started) = call(
        &s,
        "POST",
        &format!("/api/c/{cid}/run"),
        &[],
        Some(json!({ "path": "", "env": "dev" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = started["id"].as_str().unwrap().to_string();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let t = std::time::Instant::now();
    let (status, body) = call(&s, "POST", &format!("/api/runs/{id}/cancel"), &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["cancelled"], true);

    let (_, events) = call(&s, "GET", &format!("/api/runs/{id}/events"), &[], None).await;
    assert!(t.elapsed().as_secs() < 5, "cancel took {:?}", t.elapsed());
    let events: Vec<Value> = events
        .as_str()
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let kinds: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["start", "running", "result", "cancelled", "done"]);
    assert_eq!(events[2]["result"]["outcome"], "cancelled");
    assert_eq!(
        events[3]["skipped"],
        json!(["02-next.sh", "quick/01-limited.sh"])
    );
    assert_eq!(events[4]["summary"]["cancelled"], 1);

    let (status, _) = call(&s, "POST", "/api/runs/nope/cancel", &[], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let t = std::time::Instant::now();
    let (_, events, _) = run(&s, &cid, json!({ "path": "quick", "env": "dev" })).await;
    assert!(t.elapsed().as_secs() < 5, "timeout took {:?}", t.elapsed());
    let result = &events[2]["result"];
    assert_eq!(result["outcome"], "error");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("timed out after 300ms"),
        "{result}"
    );
    drop(dir);
}

#[tokio::test]
async fn adds_unlinks_and_copies_between_collections() {
    let a = folder(&[
        ("sankh.toml", "name = \"Users API\"\n"),
        ("x/a.sh", "curl a\n"),
    ]);
    let b = folder(&[("sankh.toml", "name = \"Payments\"\n")]);
    let (s, ids) = state_of(&[&a], None);
    assert_eq!(ids, ["users-api"]);

    let (status, added) = call(
        &s,
        "POST",
        "/api/collections",
        &[],
        Some(json!({ "path": b.path().display().to_string() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(added["added"][0]["id"], "payments");

    let (status, _) = call(
        &s,
        "POST",
        "/api/collections",
        &[],
        Some(json!({ "path": b.path().display().to_string() })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = call(
        &s,
        "POST",
        "/api/collections",
        &[],
        Some(json!({ "path": "/definitely/not/here" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, info) = call(&s, "GET", "/api/info", &[], None).await;
    assert_eq!(info["saved"], false);
    let listed: Vec<&str> = info["collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(listed, ["users-api", "payments"]);

    let copy = json!({ "path": "x/a.sh", "to": "payments" });
    let (status, body) = call(&s, "POST", "/api/c/users-api/copy", &[], Some(copy.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        std::fs::read_to_string(b.path().join("x/a.sh")).unwrap(),
        "curl a\n"
    );
    let (status, _) = call(&s, "POST", "/api/c/users-api/copy", &[], Some(copy)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let escape = json!({ "path": "x/a.sh", "to": "payments", "to_path": "../evil.sh" });
    let (status, _) = call(&s, "POST", "/api/c/users-api/copy", &[], Some(escape)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = call(&s, "DELETE", "/api/collections/payments", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        b.path().join("x/a.sh").is_file(),
        "unlink must not delete files"
    );
    let (status, _) = call(&s, "GET", "/api/c/payments/tree", &[], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&s, "DELETE", "/api/collections/payments", &[], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, dirs) = call(
        &s,
        "GET",
        &format!("/api/fs/dirs?path={}", a.path().display()),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dirs["collection"], true);
    assert_eq!(dirs["dirs"][0]["name"], "x");
}

#[tokio::test]
async fn scratch_is_built_in_and_cannot_be_unlinked() {
    isolate_config();
    let registry = Registry::session(&[], true).unwrap();
    let s = Arc::new(AppState::new(registry, None, "127.0.0.1", vec![]));
    let (_, info) = call(&s, "GET", "/api/info", &[], None).await;
    let scratch = &info["collections"][0];
    assert_eq!(scratch["id"], "scratch");
    assert_eq!(scratch["scratch"], true);
    assert_eq!(scratch["name"], "Scratch");
    assert_eq!(scratch["default_env"], "default");

    let (status, _) = call(&s, "DELETE", "/api/collections/scratch", &[], None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        &s,
        "POST",
        "/api/collections",
        &[],
        Some(json!({ "path": scratch["root"] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

fn openapi_fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../sankh-core/tests/fixtures/openapi")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

fn postman_fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../sankh-core/tests/fixtures/postman")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

#[tokio::test]
async fn imports_postman_with_preview_then_write() {
    let existing = folder(&[("a.sh", "curl x\n")]);
    let (s, _) = state(&existing, None);
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("petstore");
    let body = json!({
        "collection": postman_fixture("petstore.postman_collection.json"),
        "envs": [postman_fixture("petstore.postman_environment.json")],
        "dir": dir.display().to_string(),
    });

    let (status, preview) = call(&s, "POST", "/api/import/postman", &[], Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["nonempty"], false);
    assert!(preview["report"]["requests"].as_u64().unwrap() > 0);
    let files = preview["files"].as_array().unwrap();
    assert!(files.iter().any(|f| f == "sankh.toml"));
    assert!(!dir.exists(), "preview must not write");

    let mut no_dir = body.clone();
    no_dir.as_object_mut().unwrap().remove("dir");
    let (status, defaulted) = call(&s, "POST", "/api/import/postman", &[], Some(no_dir)).await;
    assert_eq!(status, StatusCode::OK, "{defaulted}");
    let default_dir = std::path::PathBuf::from(defaulted["dir"].as_str().unwrap());
    assert_eq!(
        default_dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str()),
        Some("sankh-collections"),
        "{defaulted}"
    );

    let mut write = body.clone();
    write["write"] = json!(true);
    let (status, done) = call(&s, "POST", "/api/import/postman", &[], Some(write.clone())).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert!(dir.join("sankh.toml").is_file());
    let cid = done["collection"]["id"].as_str().unwrap().to_string();
    let (_, info) = call(&s, "GET", "/api/info", &[], None).await;
    assert!(
        info["collections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == cid)
    );
    let (status, _) = call(&s, "GET", &format!("/api/c/{cid}/tree"), &[], None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, again) = call(&s, "POST", "/api/import/postman", &[], Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again["nonempty"], true);
    let (status, err) = call(&s, "POST", "/api/import/postman", &[], Some(write)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(err["error"].as_str().unwrap().contains("not empty"));
}

#[tokio::test]
async fn imports_openapi_with_preview_then_write() {
    let existing = folder(&[("a.sh", "curl x\n")]);
    let (s, _) = state(&existing, None);
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("petstore");
    let body = json!({
        "spec": openapi_fixture("petstore.yaml"),
        "dir": dir.display().to_string(),
    });

    let (status, preview) = call(&s, "POST", "/api/import/openapi", &[], Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["nonempty"], false);
    assert_eq!(preview["report"]["requests"], 3);
    assert!(
        preview["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "sankh.toml")
    );
    assert!(!dir.exists(), "preview must not write");

    let mut write = body.clone();
    write["write"] = json!(true);
    let (status, done) = call(&s, "POST", "/api/import/openapi", &[], Some(write.clone())).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert!(dir.join("sankh.toml").is_file());
    assert!(dir.join("environments/production.env").is_file());
    let cid = done["collection"]["id"].as_str().unwrap();
    let (status, _) = call(&s, "GET", &format!("/api/c/{cid}/tree"), &[], None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, err) = call(&s, "POST", "/api/import/openapi", &[], Some(write)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(err["error"].as_str().unwrap().contains("not empty"));

    let (status, err) = call(
        &s,
        "POST",
        "/api/import/openapi",
        &[],
        Some(json!({ "spec": "swagger: \"2.0\"\ninfo:\n  title: Old\n" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(err["error"].as_str().unwrap().contains("Swagger 2.0"));
}

#[tokio::test]
async fn imports_openapi_from_a_url_and_rejects_a_link_local_one() {
    let existing = folder(&[("a.sh", "curl x\n")]);
    let (s, _) = state(&existing, None);
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.method("GET").path("/openapi.yaml");
        then.status(200).body(openapi_fixture("petstore.yaml"));
    });

    let (status, preview) = call(
        &s,
        "POST",
        "/api/import/openapi",
        &[],
        Some(json!({ "url": server.url("/openapi.yaml") })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["report"]["requests"], 3);
    assert!(
        !std::path::Path::new(preview["dir"].as_str().unwrap()).exists(),
        "preview must not write"
    );

    let (status, err) = call(
        &s,
        "POST",
        "/api/import/openapi",
        &[],
        Some(json!({ "url": "http://169.254.169.254/latest" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(err["error"].as_str().unwrap().contains("link-local"));

    let (status, err) = call(
        &s,
        "POST",
        "/api/import/openapi",
        &[],
        Some(json!({ "spec": "openapi: 3.0.3", "url": server.url("/openapi.yaml") })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(err["error"].as_str().unwrap().contains("not both"));
}

#[tokio::test]
async fn imports_postman_environments_into_a_collection() {
    let d = folder(&[
        ("sankh.toml", "name = \"P\"\n"),
        (
            "environments/petstore-ci.env",
            "# mine\nPET_USER=old\nKEEP=1\n",
        ),
    ]);
    let (s, cid) = state(&d, None);
    let url = format!("/api/c/{cid}/envs/import-postman");
    let body = json!({ "envs": [postman_fixture("petstore.postman_environment.json")] });

    let (status, preview) = call(&s, "POST", &url, &[], Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["envs"][0]["env"], "petstore-ci");
    assert_eq!(preview["envs"][0]["status"], "merge");
    assert_eq!(preview["envs"][0]["updated"], json!(["PET_USER"]));
    assert_eq!(preview["secrets"], json!(["PET_PASSWORD"]));
    assert_eq!(
        std::fs::read_to_string(d.path().join("environments/petstore-ci.env")).unwrap(),
        "# mine\nPET_USER=old\nKEEP=1\n",
        "preview must not write"
    );

    let mut write = body.clone();
    write["write"] = json!(true);
    write["secrets_to_local"] = json!(true);
    let (status, done) = call(&s, "POST", &url, &[], Some(write)).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(
        std::fs::read_to_string(d.path().join("environments/petstore-ci.env")).unwrap(),
        "# mine\nPET_USER=ci\nKEEP=1\n"
    );
    assert_eq!(
        std::fs::read_to_string(d.path().join(".env.local")).unwrap(),
        "PET_PASSWORD=demo-password\n"
    );
    let (_, envs) = call(&s, "GET", &format!("/api/c/{cid}/envs"), &[], None).await;
    assert_eq!(envs["default"], "petstore-ci");

    let bad = json!({ "envs": [postman_fixture("petstore.postman_collection.json")] });
    let (status, _) = call(&s, "POST", &url, &[], Some(bad)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn postman_import_refuses_nested_targets_and_bad_input() {
    let existing = folder(&[("sankh.toml", ""), ("a.sh", "curl x\n")]);
    let (s, _) = state(&existing, None);
    let inside = existing.path().join("nested");
    let (status, err) = call(
        &s,
        "POST",
        "/api/import/postman",
        &[],
        Some(json!({
            "collection": postman_fixture("petstore.postman_collection.json"),
            "dir": inside.display().to_string(),
            "write": true,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(err["error"].as_str().unwrap().contains("nested"));
    assert!(!inside.exists(), "nothing is written for a rejected target");

    let (status, err) = call(
        &s,
        "POST",
        "/api/import/postman",
        &[],
        Some(json!({ "collection": "{\"values\": []}" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(err["error"].as_str().unwrap().contains("environment"));
}

fn write_collection(dir: &std::path::Path, name: &str) {
    std::fs::create_dir_all(dir.join("environments")).unwrap();
    std::fs::write(dir.join("sankh.toml"), format!("name = \"{name}\"\n")).unwrap();
    std::fs::write(
        dir.join("environments/dev.env"),
        "BASE_URL=http://example\n",
    )
    .unwrap();
    std::fs::write(dir.join("01.sh"), "curl x\n").unwrap();
}

#[tokio::test]
async fn adding_a_folder_of_collections_returns_each() {
    let parent = folder(&[]);
    write_collection(&parent.path().join("users"), "Users");
    write_collection(&parent.path().join("payments"), "Payments");
    let (s, _) = state_of(&[], None);
    let (status, body) = call(
        &s,
        "POST",
        "/api/collections",
        &[],
        Some(json!({ "path": parent.path().display().to_string() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let added = body["added"].as_array().unwrap();
    assert_eq!(added.len(), 2);
    for slot in added {
        let id = slot["id"].as_str().unwrap();
        let (status, envs) = call(&s, "GET", &format!("/api/c/{id}/envs"), &[], None).await;
        assert_eq!(status, StatusCode::OK, "{envs}");
        assert_eq!(envs["envs"][0], "dev");
    }
}

#[tokio::test]
async fn refresh_picks_up_collections_and_splits_a_linked_parent() {
    let home = folder(&[]);
    write_collection(&home.path().join("users"), "Users");
    let registry = Registry::session(&[], false).unwrap();
    let mut state = AppState::new(registry, None, "127.0.0.1", vec![]);
    state.import_home = Some(home.path().to_path_buf());
    let s = Arc::new(state);

    let (_, info) = call(&s, "GET", "/api/info", &[], None).await;
    assert!(info["collections"].as_array().unwrap().is_empty());

    let (status, body) = call(&s, "POST", "/api/collections/refresh", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["added"][0]["id"], "users");

    let (status, _) = call(&s, "DELETE", "/api/collections/users", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, info) = call(&s, "GET", "/api/info", &[], None).await;
    assert!(
        info["collections"].as_array().unwrap().is_empty(),
        "an unlinked folder stays unlinked until refresh"
    );

    let (status, body) = call(&s, "POST", "/api/collections/refresh", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["added"][0]["id"], "users");
}

#[tokio::test]
async fn refresh_splits_a_home_folder_that_was_one_collection() {
    let home = folder(&[]);
    let registry = Registry::session(&[home.path().to_path_buf()], false).unwrap();
    let mut state = AppState::new(registry, None, "127.0.0.1", vec![]);
    state.import_home = Some(home.path().canonicalize().unwrap());
    let s = Arc::new(state);
    write_collection(&home.path().join("users"), "Users");
    let (status, body) = call(&s, "POST", "/api/collections/refresh", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, info) = call(&s, "GET", "/api/info", &[], None).await;
    let ids: Vec<_> = info["collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["users"]);
    let (status, envs) = call(&s, "GET", "/api/c/users/envs", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{envs}");
    assert_eq!(envs["envs"][0], "dev");
}

#[tokio::test]
async fn refresh_reloads_a_tree_after_a_file_is_added() {
    let dir = folder(&[("sankh.toml", "name = \"Api\"\n"), ("01.sh", "curl a\n")]);
    let (s, cid) = state(&dir, None);
    std::fs::write(dir.path().join("02.sh"), "curl b\n").unwrap();
    let (status, body) = call(&s, "POST", "/api/collections/refresh", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["added"].as_array().unwrap().is_empty());
    let (status, tree) = call(&s, "GET", &format!("/api/c/{cid}/tree"), &[], None).await;
    assert_eq!(status, StatusCode::OK, "{tree}");
    assert!(tree.to_string().contains("02.sh"), "{tree}");
}

#[tokio::test]
async fn a_collection_dropped_into_the_home_folder_is_adopted() {
    let home = folder(&[]);
    let registry = Registry::session(&[], false).unwrap();
    let mut state = AppState::new(registry, None, "127.0.0.1", vec![]);
    state.import_home = Some(home.path().canonicalize().unwrap());
    let s = Arc::new(state);
    s.start_watching();

    let (_, info) = call(&s, "GET", "/api/info", &[], None).await;
    assert!(info["collections"].as_array().unwrap().is_empty());

    write_collection(&home.path().join("users"), "Users");
    let mut found = false;
    for _ in 0..40 {
        let (_, info) = call(&s, "GET", "/api/info", &[], None).await;
        if info["collections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "users")
        {
            found = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(found, "dropped collection was not adopted");
}

#[test]
fn remote_listen_requires_token() {
    isolate_config();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let err = rt
        .block_on(sankh_server::serve(sankh_server::ServeConfig {
            workspace: sankh_server::WorkspaceSource::Session(vec![]),
            listen: "0.0.0.0".into(),
            port: 0,
            token: None,
            allow_hosts: vec![],
            target_policy: None,
        }))
        .unwrap_err();
    assert!(err.to_string().contains("--token"));
}
