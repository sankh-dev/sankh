mod common;

use assert_cmd::Command;
use common::petstore;
use predicates::prelude::*;
use std::path::{Path, PathBuf};

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/petstore")
}

/// A `sankh` command isolated from the developer's settings and env.
fn sankh(config_dir: &Path) -> Command {
    let mut cmd = assert_cmd::cargo::cargo_bin_cmd!("sankh");
    cmd.env("SANKH_CONFIG_DIR", config_dir)
        .env("SANKH_DATA_DIR", config_dir.join("data"))
        .env_remove("TOKEN")
        .env("NO_COLOR", "1");
    cmd
}

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

#[test]
fn petstore_flow_passes_and_reports() {
    let base = petstore::spawn();
    let cfg = tempfile::tempdir().unwrap();
    let report = cfg.path().join("report.json");
    sankh(cfg.path())
        .args(["run", "--env", "ci", "--report", "json", "--report-file"])
        .arg(&report)
        .arg(example())
        .env("BASE_URL", &base)
        .env("PET_PASSWORD", petstore::PASSWORD)
        .assert()
        .success()
        .stdout(predicate::str::contains("6 passed"))
        .stdout(predicate::str::contains("captured TOKEN=***"))
        .stdout(predicate::str::contains(petstore::TOKEN).not());

    let text = std::fs::read_to_string(&report).unwrap();
    assert!(!text.contains(petstore::TOKEN), "token leaked into report");
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["summary"]["passed"], 6);
    assert_eq!(json["results"][2]["captures"][0]["name"], "PET_ID");
}

#[test]
fn shell_lines_are_rejected_and_nothing_runs() {
    let cfg = tempfile::tempdir().unwrap();
    let col = tempfile::tempdir().unwrap();
    let marker = col.path().join("ran");
    write(
        col.path(),
        "a.sh",
        &format!(
            "touch '{}'\ncurl -sS http://127.0.0.1:9/\n",
            marker.display().to_string().replace('\\', "/")
        ),
    );
    write(col.path(), "b.sh", "curl -sS http://127.0.0.1:9/ | sh\n");
    sankh(cfg.path())
        .arg("run")
        .arg(col.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("expected a `curl` command"))
        .stderr(predicate::str::contains("a.sh:1:1"))
        .stderr(predicate::str::contains("shell syntax is not supported"))
        .stderr(predicate::str::contains("b.sh:1:30"))
        .stderr(predicate::str::contains("nothing was sent"));
    assert!(!marker.exists());
}

#[test]
fn check_reports_every_problem_without_sending() {
    let server = httpmock::MockServer::start();
    let hit = server.mock(|when, then| {
        when.any_request();
        then.status(200);
    });
    let cfg = tempfile::tempdir().unwrap();
    let col = tempfile::tempdir().unwrap();
    write(col.path(), "environments/dev.env", "");
    write(
        col.path(),
        "01-login.sh",
        "# @capture TOKEN=.token\ncurl -sS \"$BASE_URL/login\" --tlsv1.3\n",
    );
    write(
        col.path(),
        "02-me.sh",
        "curl -sS \"$BASE_URL/me\" -H \"Authorization: Bearer $TOKEN\" -d @missing.json\n",
    );
    sankh(cfg.path())
        .args(["run", "--check"])
        .arg(col.path())
        .env("BASE_URL", server.base_url())
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "flag --tlsv1.3 is not supported yet",
        ))
        .stderr(predicate::str::contains("01-login.sh:2:28"))
        .stderr(predicate::str::contains("missing.json"))
        .stderr(predicate::str::contains("variable TOKEN").not());
    hit.assert_calls(0);

    write(
        col.path(),
        "01-login.sh",
        "# @capture TOKEN=.token\ncurl -sS \"$BASE_URL/login\"\n",
    );
    write(col.path(), "missing.json", "{}");
    sankh(cfg.path())
        .args(["run", "--check"])
        .arg(col.path())
        .env("BASE_URL", server.base_url())
        .assert()
        .success()
        .stdout(predicate::str::contains("2 requests checked, no errors"));
    sankh(cfg.path())
        .args(["run", "--check"])
        .arg(col.path().join("02-me.sh"))
        .env("BASE_URL", server.base_url())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("variable TOKEN is not defined"));
    hit.assert_calls(0);
}

#[test]
fn transport_errors_exit_3() {
    let cfg = tempfile::tempdir().unwrap();
    let col = tempfile::tempdir().unwrap();
    write(col.path(), "a.sh", "curl -sS http://127.0.0.1:9/\n");
    sankh(cfg.path())
        .arg("run")
        .arg(col.path())
        .assert()
        .code(3)
        .stdout(predicate::str::contains("could not connect to 127.0.0.1:9"));
}

#[test]
fn mcp_help_and_missing_folder() {
    let cfg = tempfile::tempdir().unwrap();
    sankh(cfg.path())
        .args(["mcp", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("MCP"));
    sankh(cfg.path())
        .args(["mcp", "/definitely/not/here"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("does not exist"));
}

#[test]
fn failing_assertion_exits_non_zero() {
    let base = petstore::spawn();
    let cfg = tempfile::tempdir().unwrap();
    let col = tempfile::tempdir().unwrap();
    write(
        col.path(),
        "01-wrong.sh",
        "# @expect status 200\n# @expect json .error == \"nope\"\ncurl -sS \"$BASE_URL/pets\"\n",
    );
    sankh(cfg.path())
        .arg("run")
        .arg(col.path())
        .env("BASE_URL", &base)
        .assert()
        .code(1)
        .stdout(predicate::str::contains("expected status 200, got 401"))
        .stdout(predicate::str::contains(
            r#"expected .error == "nope", got "unauthorized""#,
        ));
}

#[test]
fn hostile_env_values_are_neither_broken_nor_injected() {
    let base = petstore::spawn();
    let cfg = tempfile::tempdir().unwrap();
    let col = tempfile::tempdir().unwrap();
    let marker = col.path().join("pwned");
    let unicode = " ünïcødé 🐚";
    let hostile = format!(
        "a\"b 'c' $HOME `touch {m}` $(touch {m}) \\ ; | &{unicode}\nline2",
        m = marker.display()
    );
    write(
        col.path(),
        "echo.sh",
        "# @expect json .body == \"$HOSTILE\"\n# @expect json .headers[\"x-val\"] == \"$HOSTILE_HEADER\"\ncurl -sS \"$BASE_URL/echo\" -H \"X-Val: $HOSTILE_HEADER\" -d \"$HOSTILE\"\n",
    );
    sankh(cfg.path())
        .arg("run")
        .arg(col.path())
        .env("BASE_URL", &base)
        .env("HOSTILE", &hostile)
        .env("HOSTILE_HEADER", hostile.replace('\n', " "))
        .assert()
        .success();
    assert!(!marker.exists(), "command substitution was executed");
}

#[test]
fn filters_by_folder_and_tag() {
    let base = petstore::spawn();
    let cfg = tempfile::tempdir().unwrap();
    sankh(cfg.path())
        .args(["run", "--tag", "smoke"])
        .arg(example())
        .env("BASE_URL", &base)
        .env("PET_PASSWORD", petstore::PASSWORD)
        .assert()
        .success()
        .stdout(predicate::str::contains("3 passed"));
    sankh(cfg.path())
        .args(["run", "--folder", "auth"])
        .arg(example())
        .env("BASE_URL", &base)
        .env("PET_PASSWORD", petstore::PASSWORD)
        .assert()
        .success()
        .stdout(predicate::str::contains("1 passed"));
}

#[test]
fn httpmock_status_class_and_header_capture() {
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.method("GET").path("/a");
        then.status(202).header("X-Trace", "trace-123").body("ok");
    });
    server.mock(|when, then| {
        when.method("GET").path("/b").header("x-trace", "trace-123");
        then.status(200)
            .json_body(serde_json::json!({ "ok": true }));
    });
    let cfg = tempfile::tempdir().unwrap();
    let col = tempfile::tempdir().unwrap();
    write(
        col.path(),
        "01-a.sh",
        "# @expect status 2xx\n# @capture TRACE=header x-trace\ncurl -sS \"$BASE_URL/a\"\n",
    );
    write(
        col.path(),
        "02-b.sh",
        "# @expect json .ok == true\ncurl -sS \"$BASE_URL/b\" -H \"X-Trace: $TRACE\"\n",
    );
    sankh(cfg.path())
        .arg("run")
        .arg(col.path())
        .env("BASE_URL", server.base_url())
        .assert()
        .success()
        .stdout(predicate::str::contains("2 passed"));
}

#[test]
fn parse_errors_are_reported_with_line_numbers() {
    let cfg = tempfile::tempdir().unwrap();
    let col = tempfile::tempdir().unwrap();
    write(
        col.path(),
        "bad.sh",
        "# @name Bad\n# @expect json .a = 1\ncurl -sS http://127.0.0.1:9/\n",
    );
    sankh(cfg.path())
        .arg("run")
        .arg(col.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "error: unknown operator `=`, did you mean `==`?",
        ))
        .stderr(predicate::str::contains("bad.sh:2"));
}

fn postman_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../sankh-core/tests/fixtures/postman")
        .join(name)
}

fn openapi_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../sankh-core/tests/fixtures/openapi")
        .join(name)
}

#[test]
fn imported_postman_petstore_runs() {
    let base = petstore::spawn();
    let cfg = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let col = dir.path().join("petstore");
    sankh(cfg.path())
        .args(["import", "postman"])
        .arg(postman_fixture("petstore.postman_collection.json"))
        .arg("--env")
        .arg(postman_fixture("petstore.postman_environment.json"))
        .arg("-o")
        .arg(&col)
        .assert()
        .success()
        .stdout(predicate::str::contains("6 request(s) in 2 folder(s)"))
        .stdout(predicate::str::contains("PET_PASSWORD"));

    sankh(cfg.path())
        .arg("run")
        .arg(&col)
        .env("BASE_URL", &base)
        .env("PET_PASSWORD", petstore::PASSWORD)
        .assert()
        .success()
        .stdout(predicate::str::contains("6 passed"));

    sankh(cfg.path())
        .args(["import", "postman"])
        .arg(postman_fixture("petstore.postman_collection.json"))
        .arg("-o")
        .arg(&col)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--force"));
}

#[test]
fn imported_openapi_petstore_checks() {
    let cfg = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let col = dir.path().join("petstore");
    sankh(cfg.path())
        .args(["import", "openapi"])
        .arg(openapi_fixture("petstore.yaml"))
        .arg("-o")
        .arg(&col)
        .assert()
        .success()
        .stdout(predicate::str::contains("3 request(s) in 1 folder(s)"))
        .stdout(predicate::str::contains("TOKEN"));

    sankh(cfg.path())
        .args(["run", "--check", "--env", "production"])
        .arg(&col)
        .env_remove("BASE_URL")
        .env_remove("STATUS")
        .env_remove("PET_ID")
        .env_remove("TOKEN")
        .assert()
        .success()
        .stdout(predicate::str::contains("3 requests checked, no errors"));
}

#[test]
fn imports_openapi_from_a_url() {
    let server = httpmock::MockServer::start();
    let spec = std::fs::read_to_string(openapi_fixture("petstore.yaml")).unwrap();
    server.mock(|when, then| {
        when.method("GET").path("/openapi.yaml");
        then.status(200)
            .header("content-type", "application/yaml")
            .body(spec);
    });
    let cfg = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let col = dir.path().join("petstore");
    sankh(cfg.path())
        .args(["import", "openapi", "-o"])
        .arg(&col)
        .arg(server.url("/openapi.yaml"))
        .assert()
        .success()
        .stdout(predicate::str::contains("3 request(s) in 1 folder(s)"));
}

#[test]
fn imported_postman_requests_send_the_same_bytes() {
    let server = httpmock::MockServer::start();
    let token = server.mock(|when, then| {
        when.method("POST")
            .path("/oauth/token")
            .header("authorization", "Basic YWRtaW46aHVudGVyMg==")
            .body_matches(r"^grant_type=password&scope=read(\+|%20)write$");
        then.status(200).body("{}");
    });
    let echo = server.mock(|when, then| {
        when.method("POST")
            .path("/echo")
            .query_param("debug", "1")
            .header("x-price", "$5 and EUR")
            .body(
                "{\n  \"text\": \"it's $HOME `whoami` \\\\ ünïcødé 🐚\",\n  \"user\": \"u-1\"\n}",
            );
        then.status(200).body("{}");
    });
    let cfg = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let col = dir.path().join("messy");
    sankh(cfg.path())
        .args(["import", "postman", "--json"])
        .arg(postman_fixture("messy.postman_collection.json"))
        .arg("-o")
        .arg(&col)
        .assert()
        .success()
        .stdout(predicate::str::contains("\"requests\": 9"));

    sankh(cfg.path())
        .arg("run")
        .arg(col.join("01-forms-files/02-login-form.sh"))
        .env("BASE_URL", server.base_url())
        .env("BASIC_USER", "admin")
        .env("BASIC_PASSWORD", "hunter2")
        .assert()
        .success();
    token.assert();

    sankh(cfg.path())
        .arg("run")
        .arg(col.join("02-quoting-it-s-5-quoted/01-echo-tricky-body.sh"))
        .env("BASE_URL", server.base_url())
        .env("USER_ID", "u-1")
        .assert()
        .success();
    echo.assert();
}

#[test]
fn init_creates_a_runnable_collection() {
    let cfg = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let col = dir.path().join("api");
    sankh(cfg.path()).arg("init").arg(&col).assert().success();
    assert!(col.join("sankh.toml").is_file());
    assert!(col.join("health/01-ping.sh").is_file());
    sankh(cfg.path())
        .arg("list")
        .arg(&col)
        .assert()
        .success()
        .stdout(predicate::str::contains("Ping"));
}

#[test]
fn workspace_add_list_and_unlink() {
    let cfg = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let users = dir.path().join("users");
    let payments = dir.path().join("payments");
    write(&users, "sankh.toml", "name = \"Users API\"\n");
    write(&payments, "environments/dev.env", "BASE_URL=x\n");

    sankh(cfg.path())
        .args(["workspace", "add"])
        .arg(&users)
        .arg(&payments)
        .assert()
        .success()
        .stdout(predicate::str::contains("added users-api"))
        .stdout(predicate::str::contains("added payments"));
    sankh(cfg.path())
        .args(["workspace", "add"])
        .arg(&users)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("already in the workspace"));
    assert!(cfg.path().join("workspace.toml").is_file());

    let out = sankh(cfg.path())
        .args(["workspace", "list", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let rows: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let ids: Vec<&str> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["scratch", "users-api", "payments"]);
    assert_eq!(rows[1]["missing"], false);

    sankh(cfg.path())
        .args(["workspace", "remove", "scratch"])
        .assert()
        .code(2);
    sankh(cfg.path())
        .args(["workspace", "remove", "users-api"])
        .assert()
        .success()
        .stdout(predicate::str::contains("unlinked users-api"));
    assert!(users.join("sankh.toml").is_file());
    sankh(cfg.path())
        .args(["workspace", "unlink"])
        .arg(&payments)
        .assert()
        .success();
    sankh(cfg.path())
        .args(["workspace", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("scratch"))
        .stdout(predicate::str::contains("users-api").not());
}

#[test]
fn run_refuses_a_folder_of_collections() {
    let cfg = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("users"),
        "sankh.toml",
        "name = \"Users\"\n",
    );
    write(
        &dir.path().join("users"),
        "environments/dev.env",
        "BASE_URL=http://users\n",
    );
    write(&dir.path().join("users"), "a.sh", "curl x\n");
    write(&dir.path().join("pay"), "sankh.toml", "name = \"Pay\"\n");
    write(
        &dir.path().join("pay"),
        "environments/dev.env",
        "BASE_URL=http://pay\n",
    );
    sankh(cfg.path())
        .arg("run")
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("Users"))
        .stderr(predicate::str::contains("Pay"))
        .stderr(predicate::str::contains("Run each path"));
}

#[test]
fn run_takes_several_paths_in_one_collection() {
    let cfg = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "sankh.toml",
        "name = \"One\"\ndefault_env = \"dev\"\n",
    );
    write(dir.path(), "environments/dev.env", "\n");
    write(dir.path(), "a.sh", "curl http://example.test/a\n");
    write(
        &dir.path().join("pets"),
        "b.sh",
        "curl http://example.test/b\n",
    );
    write(dir.path(), "c.sh", "curl http://example.test/c\n");

    sankh(cfg.path())
        .args(["run", "--check"])
        .arg(dir.path().join("pets/b.sh"))
        .arg(dir.path().join("a.sh"))
        .arg(dir.path().join("a.sh"))
        .assert()
        .success()
        .stdout(predicate::str::contains("2 requests checked"));

    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "other.sh", "curl http://example.test/z\n");
    sankh(cfg.path())
        .args(["run", "--check"])
        .arg(dir.path().join("a.sh"))
        .arg(outside.path().join("other.sh"))
        .assert()
        .code(2)
        .stderr(predicate::str::contains("not in the collection"));
}
