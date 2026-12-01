//! Run-level behaviour from the collection feedback: nested defaults, conditional
//! captures, skips, retries, and read-only environments.

mod common;

use common::respond;
use sankh_core::collection::Collection;
use sankh_core::diag::ErrorKind;
use sankh_core::report;
use sankh_core::runner::{self, Outcome};
use sankh_core::{Env, RunContext, RunOptions};
use std::fs;
use std::path::Path;

fn write(dir: &Path, rel: &str, body: &str) {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

fn run(dir: &Path, bail: bool) -> Vec<sankh_core::RequestResult> {
    let collection = Collection::open(dir).unwrap();
    let env = Env::load(&collection, Some("dev")).unwrap();
    let files = collection.request_files(dir).unwrap();
    let mut options = RunOptions::for_collection(&collection);
    options.read_only = collection.config.is_read_only(Some("dev"));
    options.safe_tags = collection.config.safe_tags(Some("dev"));
    options.env_name = Some("dev".into());
    let mut ctx = RunContext::new(env, options);
    runner::run_all(&collection, &files, &mut ctx, bail)
}

#[test]
fn missing_capture_skips_dependents_without_sending() {
    let dir = tempfile::tempdir().unwrap();
    let srv = common::Recorder::start(|_, _| respond(500, &[], b"nope"));
    write(dir.path(), "sankh.toml", "default_env = \"dev\"\n");
    write(dir.path(), "environments/dev.env", "\n");
    write(
        dir.path(),
        "01-make.sh",
        &format!(
            "# @name Make\n# @expect status 201\n# @capture COURSE_ID=.id\ncurl -sS {base}/make\n",
            base = srv.base
        ),
    );
    write(
        dir.path(),
        "02-use.sh",
        &format!(
            "# @name Use\ncurl -sS {base}/courses/$COURSE_ID\n",
            base = srv.base
        ),
    );
    let results = run(dir.path(), false);
    assert_eq!(results[0].outcome, Outcome::Failed);
    assert!(results[0].captures.is_empty());
    assert_eq!(results[1].outcome, Outcome::Skipped);
    assert!(results[1].request.is_none(), "a missing id is not sent");
    assert_eq!(srv.requests().len(), 1);
}

#[test]
fn a_failed_assertion_still_captures_and_always_runs_after_bail() {
    let dir = tempfile::tempdir().unwrap();
    let srv = common::Recorder::start(|req, _| {
        if req.method == "DELETE" {
            respond(204, &[], b"")
        } else {
            respond(
                201,
                &[("Content-Type", "application/json")],
                br#"{"id":"c1","title":"nope"}"#,
            )
        }
    });
    write(dir.path(), "sankh.toml", "default_env = \"dev\"\n");
    write(dir.path(), "environments/dev.env", "\n");
    write(
        dir.path(),
        "01-make.sh",
        &format!(
            "# @name Make\n# @expect json .title == \"yes\"\n# @capture COURSE_ID=.id\ncurl -sS {base}/make\n",
            base = srv.base
        ),
    );
    write(
        dir.path(),
        "02-use.sh",
        &format!(
            "# @name Use\ncurl -sS {base}/courses/$COURSE_ID/publish\n",
            base = srv.base
        ),
    );
    write(
        dir.path(),
        "03-cleanup.sh",
        &format!(
            "# @name Cleanup\n# @always\ncurl -sS -X DELETE {base}/courses/$COURSE_ID\n",
            base = srv.base
        ),
    );
    let results = run(dir.path(), true);
    assert_eq!(results.len(), 2, "bail skips the middle request");
    assert_eq!(results[0].outcome, Outcome::Failed);
    assert_eq!(results[0].captures[0].value, "c1");
    assert_eq!(results[1].outcome, Outcome::Passed);
    let seen = srv.requests();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].method, "DELETE");
    assert_eq!(seen[1].target, "/courses/c1");
}

#[test]
fn conditional_capture_keeps_a_pinned_value_and_skip_if_set_does_not_send() {
    let dir = tempfile::tempdir().unwrap();
    let srv = common::Recorder::ok();
    write(dir.path(), "sankh.toml", "default_env = \"dev\"\n");
    write(dir.path(), "environments/dev.env", "COURSE_ID=pinned\n");
    write(
        dir.path(),
        "01-discover.sh",
        &format!(
            "# @name Discover\n# @skip-if-set COURSE_ID\n# @capture COURSE_ID?=.id\ncurl -sS {base}/discover\n",
            base = srv.base
        ),
    );
    write(
        dir.path(),
        "02-get.sh",
        &format!(
            "# @name Get\ncurl -sS {base}/courses/$COURSE_ID\n",
            base = srv.base
        ),
    );
    let results = run(dir.path(), false);
    assert_eq!(results[0].outcome, Outcome::Skipped);
    assert!(results[0].captures.is_empty());
    assert_eq!(results[1].outcome, Outcome::Passed);
    assert_eq!(srv.requests().len(), 1);
    assert_eq!(srv.requests()[0].target, "/courses/pinned");
}

#[test]
fn retry_waits_until_the_assertion_passes() {
    let dir = tempfile::tempdir().unwrap();
    let srv = common::Recorder::start(|_, i| {
        if i == 0 {
            respond(
                200,
                &[("Content-Type", "application/json")],
                br#"{"status":"pending"}"#,
            )
        } else {
            respond(
                200,
                &[("Content-Type", "application/json")],
                br#"{"status":"completed"}"#,
            )
        }
    });
    write(dir.path(), "sankh.toml", "default_env = \"dev\"\n");
    write(dir.path(), "environments/dev.env", "\n");
    write(
        dir.path(),
        "01-poll.sh",
        &format!(
            "# @name Poll\n# @retry 3 every 1ms\n# @expect json .status == \"completed\"\ncurl -sS {base}/job\n",
            base = srv.base
        ),
    );
    let results = run(dir.path(), false);
    assert_eq!(results[0].outcome, Outcome::Passed);
    assert_eq!(results[0].attempt, Some(2));
    assert_eq!(srv.requests().len(), 2);
}

#[test]
fn read_only_refuses_a_post_until_writes_are_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let srv = common::Recorder::ok();
    write(
        dir.path(),
        "sankh.toml",
        "default_env = \"dev\"\n\n[env.dev]\nread_only = true\n",
    );
    write(dir.path(), "environments/dev.env", "\n");
    write(
        dir.path(),
        "01-get.sh",
        &format!("# @name Get\ncurl -sS {base}/x\n", base = srv.base),
    );
    write(
        dir.path(),
        "02-post.sh",
        &format!("# @name Post\ncurl -sS -X POST {base}/x\n", base = srv.base),
    );
    let results = run(dir.path(), false);
    assert_eq!(results[0].outcome, Outcome::Passed);
    assert_eq!(results[1].outcome, Outcome::Skipped);
    assert!(
        results[1].error.as_deref().unwrap().contains("read-only"),
        "{:?}",
        results[1].error
    );
    assert_eq!(srv.requests().len(), 1);

    let collection = Collection::open(dir.path()).unwrap();
    let env = Env::load(&collection, Some("dev")).unwrap();
    let files = collection.request_files(dir.path()).unwrap();
    let mut options = RunOptions::for_collection(&collection);
    options.read_only = true;
    options.allow_writes = true;
    options.env_name = Some("dev".into());
    let mut ctx = RunContext::new(env, options);
    let again = runner::run_all(&collection, &files, &mut ctx, false);
    assert_eq!(again[1].outcome, Outcome::Passed);
}

#[test]
fn safe_posts_run_and_other_writes_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let srv = common::Recorder::ok();
    write(
        dir.path(),
        "sankh.toml",
        "default_env = \"dev\"\n\n[env.dev]\nread_only = true\nsafe_tags = [\"read\"]\n",
    );
    write(dir.path(), "environments/dev.env", "\n");
    write(
        dir.path(),
        "01-search.sh",
        &format!(
            "# @name Search\n# @tags read\ncurl -sS -X POST {base}/search\n",
            base = srv.base
        ),
    );
    write(
        dir.path(),
        "02-check.sh",
        &format!(
            "# @name Check\n# @safe\ncurl -sS -X POST {base}/check\n",
            base = srv.base
        ),
    );
    write(
        dir.path(),
        "03-create.sh",
        &format!(
            "# @name Create\n# @tags write\ncurl -sS -X POST {base}/create\n",
            base = srv.base
        ),
    );
    let results = run(dir.path(), false);
    assert_eq!(results[0].outcome, Outcome::Passed);
    assert_eq!(results[1].outcome, Outcome::Passed);
    assert_eq!(results[2].outcome, Outcome::Skipped);
    assert_eq!(srv.requests().len(), 2);
}

#[test]
fn check_accepts_a_fallback_variable_only_when_it_can_run() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "sankh.toml", "default_env = \"dev\"\n");
    write(dir.path(), "environments/dev.env", "COURSE_ID=pinned\n");
    write(
        dir.path(),
        "01.sh",
        "curl -sS \"http://example.test/${COURSE_ID:-$DISCOVERED_COURSE_ID}\"\n",
    );
    let collection = Collection::open(dir.path()).unwrap();
    let env = Env::load(&collection, Some("dev")).unwrap();
    let files = collection.request_files(dir.path()).unwrap();
    let checks = runner::check(&collection, &files, &env);
    assert!(!checks[0].has_errors(), "{:?}", checks[0].diagnostics);

    write(dir.path(), "environments/dev.env", "\n");
    let collection = Collection::open(dir.path()).unwrap();
    let env = Env::load(&collection, Some("dev")).unwrap();
    let checks = runner::check(&collection, &files, &env);
    assert!(checks[0].has_errors(), "both names are undefined");
}

#[test]
fn an_expect_variable_must_be_defined_and_a_missed_capture_skips() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "sankh.toml", "default_env = \"dev\"\n");
    write(dir.path(), "environments/dev.env", "\n");
    write(
        dir.path(),
        "01-check.sh",
        "# @expect json .id == \"$COURSE_ID\"\ncurl -sS http://example.test/x\n",
    );
    let collection = Collection::open(dir.path()).unwrap();
    let env = Env::load(&collection, Some("dev")).unwrap();
    let files = collection.request_files(dir.path()).unwrap();
    let checks = runner::check(&collection, &files, &env);
    assert!(checks[0].has_errors(), "{:?}", checks[0].diagnostics);

    let srv = common::Recorder::start(|_, _| respond(500, &[], b"nope"));
    write(
        dir.path(),
        "01-make.sh",
        &format!(
            "# @name Make\n# @expect status 201\n# @capture COURSE_ID=.id\ncurl -sS {base}/make\n",
            base = srv.base
        ),
    );
    write(
        dir.path(),
        "02-use.sh",
        &format!(
            "# @name Use\n# @expect json .id == \"$COURSE_ID\"\ncurl -sS {base}/use\n",
            base = srv.base
        ),
    );
    let results = run(dir.path(), false);
    assert_eq!(results[1].outcome, Outcome::Failed);
    assert_eq!(results[2].outcome, Outcome::Skipped);
    assert!(results[2].request.is_none());
    assert_eq!(srv.requests().len(), 1);
}

#[test]
fn retry_until_keeps_going_past_twenty_and_stops_at_the_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let srv = common::Recorder::start(|_, n| {
        if n < 21 {
            respond(
                200,
                &[("Content-Type", "application/json")],
                br#"{"status":"pending"}"#,
            )
        } else {
            respond(
                200,
                &[("Content-Type", "application/json")],
                br#"{"status":"completed"}"#,
            )
        }
    });
    write(dir.path(), "sankh.toml", "default_env = \"dev\"\n");
    write(dir.path(), "environments/dev.env", "\n");
    write(
        dir.path(),
        "01-poll.sh",
        &format!(
            "# @name Poll\n# @retry until 5s every 1ms\n# @expect json .status == \"completed\"\ncurl -sS {base}/job\n",
            base = srv.base
        ),
    );
    let results = run(dir.path(), false);
    assert_eq!(results[0].outcome, Outcome::Passed);
    assert!(srv.requests().len() > 20);

    let srv = common::Recorder::start(|_, _| {
        respond(
            200,
            &[("Content-Type", "application/json")],
            br#"{"status":"pending"}"#,
        )
    });
    write(
        dir.path(),
        "01-poll.sh",
        &format!(
            "# @name Poll\n# @retry until 1ms every 1s\n# @expect json .status == \"completed\"\ncurl -sS {base}/job\n",
            base = srv.base
        ),
    );
    let results = run(dir.path(), false);
    assert_eq!(results[0].outcome, Outcome::Failed);
    assert_eq!(srv.requests().len(), 1);
}

#[test]
fn a_timeout_can_fail_one_request_and_leave_the_run_going() {
    use std::io::Read;
    use std::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0; 64];
                let _ = sock.read(&mut buf);
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        }
    });
    let srv = common::Recorder::ok();
    write(dir.path(), "sankh.toml", "default_env = \"dev\"\n");
    write(dir.path(), "environments/dev.env", "\n");
    write(
        dir.path(),
        "01-hang.sh",
        &format!("# @name Hang\n# @timeout 50ms\ncurl -sS http://127.0.0.1:{port}/\n"),
    );
    write(
        dir.path(),
        "02-ok.sh",
        &format!("# @name Ok\ncurl -sS {base}/ok\n", base = srv.base),
    );

    let collection = Collection::open(dir.path()).unwrap();
    let env = Env::load(&collection, Some("dev")).unwrap();
    let files = collection.request_files(dir.path()).unwrap();
    let mut options = runner::RunOptions::for_collection(&collection);
    options.env_name = Some("dev".into());
    options.timeout_as_failure = true;
    let mut ctx = RunContext::new(env, options);
    let results = runner::run_all(&collection, &files, &mut ctx, false);
    assert_eq!(results[0].outcome, Outcome::Failed);
    assert_eq!(results[0].error_kind, Some(ErrorKind::Assertion));
    assert_eq!(results[1].outcome, Outcome::Passed);
    assert_eq!(report::exit_code(&results), 1);

    ctx.options.timeout_as_failure = false;
    let results = runner::run_all(&collection, &files, &mut ctx, false);
    assert_eq!(results[0].outcome, Outcome::Error);
    assert_eq!(results[0].error_kind, Some(ErrorKind::Transport));
    assert_eq!(report::exit_code(&results), 3);
}
