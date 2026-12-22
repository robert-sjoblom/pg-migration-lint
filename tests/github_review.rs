//! `github-review` through the binary, as the step of a pull request
//! workflow in GitHub Actions runs it, against a GitHub API on 127.0.0.1
//! that records what it is sent.
#![cfg(feature = "github-review")]

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

mod common;
use common::binary_path;

const TOKEN: &str = "test-token";
const HEAD_COMMIT: &str = "1111111111111111111111111111111111111111";
const BASE_COMMIT: &str = "2222222222222222222222222222222222222222";

const FILES: &str = "/repos/o/r/pulls/7/files";
const PULL_REQUEST: &str = "/repos/o/r/pulls/7";
const REVIEW_COMMENTS: &str = "/repos/o/r/pulls/7/comments";
const ISSUE_COMMENTS: &str = "/repos/o/r/issues/7/comments";
const REVIEWS: &str = "/repos/o/r/pulls/7/reviews";
const REVIEW_COMMENT_100: &str = "/repos/o/r/pulls/comments/100";
const ISSUE_COMMENT_200: &str = "/repos/o/r/issues/comments/200";
const ISSUE_COMMENT_201: &str = "/repos/o/r/issues/comments/201";

const CREATE_ORDERS: &str = "db/migrations/000001_create_orders.up.sql";
const INDEX_ORDERS: &str = "db/migrations/000002_index_orders.up.sql";
const INDEX_ORDERS_DOWN: &str = "db/migrations/000002_index_orders.down.sql";
const INDEX_WITHOUT_CONCURRENTLY: &str =
    "CREATE INDEX idx_orders_customer_id ON orders (customer_id);\n";
const INDEX_FINDING: &str = "CREATE INDEX on existing table 'orders' should use CONCURRENTLY to \
                             avoid holding a SHARE lock that blocks writes.";

/// A self-signed certificate whose key was thrown away, so no server can
/// present a chain to it.
const ROOT_CERTIFICATE_NO_SERVER_HAS: &str = "-----BEGIN CERTIFICATE-----
MIIBljCCATugAwIBAgIUQgQj8cHxwVIVueFDqSgOJYgKzpUwCgYIKoZIzj0EAwIw
HzEdMBsGA1UEAwwUdHJ1c3RlZCBieSBubyBzZXJ2ZXIwIBcNMjYxMjE1MDgyMDMx
WhgPMjEyNjExMjEwODIwMzFaMB8xHTAbBgNVBAMMFHRydXN0ZWQgYnkgbm8gc2Vy
dmVyMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE2AAce2ikFDuHLZIf9EYrOqY0
2Y0i81sqC9K/oYpZm9p8jqHQtdogqqtmGfFwcQboCKcIeQK5B2SrkizBoUlUX6NT
MFEwHQYDVR0OBBYEFAQg0v4pHRby88sXAkaTvM8F9b1MMB8GA1UdIwQYMBaAFAQg
0v4pHRby88sXAkaTvM8F9b1MMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwID
SQAwRgIhAKM60kBrfzAeAX7CaI0nmTPwrj17YoLwWjnfynkcgTERAiEAsVaWVd6U
/clWkf1c2VVsAVqx86SFO8T/yAIatVIWz2k=
-----END CERTIFICATE-----
";

const LONGEST_A_RUN_MAY_TAKE: Duration = Duration::from_secs(60);

const INDEX_FINDING_IN_A_COMMENT: &str = "`CREATE INDEX` on existing table 'orders' should use \
                                          `CONCURRENTLY` to avoid holding a SHARE lock that \
                                          blocks writes.";

fn inline_comment_of_the_index_finding(scope: &str) -> String {
    format!(
        "**error** {INDEX_FINDING_IN_A_COMMENT} (PGM001)\n\n\
         <!-- pg-migration-lint:inline scope={scope} key=PGM001-bf5d6e10e2eaaa53 -->"
    )
}

/// The body version 3.0.0 posted for the index finding, which showed no
/// part of a message as code.
fn inline_comment_of_the_index_finding_as_3_0_0_posted_it() -> String {
    format!(
        "**error** {INDEX_FINDING} (PGM001)\n\n\
         <!-- pg-migration-lint:inline scope=. key=PGM001-bf5d6e10e2eaaa53 -->"
    )
}

/// A checkout of a golang-migrate repository as `actions/checkout` leaves
/// it, beside the files the Actions runner keeps outside the checkout.
struct Checkout {
    directory: tempfile::TempDir,
}

impl Checkout {
    /// Its first migration creates `orders`, and the pull request's
    /// migration is `index_orders_sql`.
    fn whose_pull_request_adds(index_orders_sql: &str) -> Self {
        let checkout = Self {
            directory: tempfile::tempdir().expect("tempdir"),
        };
        std::fs::create_dir_all(checkout.repository().join(".git")).expect("create .git");
        std::fs::create_dir_all(checkout.runner_files()).expect("create runner directory");
        checkout.write(
            "pg-migration-lint.toml",
            "[migrations]\npaths = [\"db/migrations\"]\n\n[output]\ndir = \"reports\"\n",
        );
        checkout.write(
            CREATE_ORDERS,
            "CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint NOT NULL);\n",
        );
        checkout.write(
            "db/migrations/000001_create_orders.down.sql",
            "DROP TABLE orders;\n",
        );
        checkout.write(INDEX_ORDERS, index_orders_sql);
        checkout.write(INDEX_ORDERS_DOWN, "DROP INDEX idx_orders_customer_id;\n");
        std::fs::write(
            checkout.event_payload(),
            r#"{"action": "synchronize", "number": 7, "pull_request": {"number": 7}}"#,
        )
        .expect("write event payload");
        std::fs::write(checkout.trusted_roots(), ROOT_CERTIFICATE_NO_SERVER_HAS)
            .expect("write root certificate");
        checkout.runner_starts_a_step();
        checkout
    }

    fn with_an_index_created_without_concurrently() -> Self {
        Self::whose_pull_request_adds(INDEX_WITHOUT_CONCURRENTLY)
    }

    fn with_an_index_created_concurrently() -> Self {
        Self::whose_pull_request_adds(
            "CREATE INDEX CONCURRENTLY idx_orders_customer_id ON orders (customer_id);\n",
        )
    }

    fn repository(&self) -> PathBuf {
        self.directory.path().join("repository")
    }

    fn runner_files(&self) -> PathBuf {
        self.directory.path().join("runner")
    }

    fn event_payload(&self) -> PathBuf {
        self.runner_files().join("event.json")
    }

    fn github_output(&self) -> PathBuf {
        self.runner_files().join("github-output")
    }

    fn trusted_roots(&self) -> PathBuf {
        self.runner_files().join("trusted-roots.pem")
    }

    fn runner_starts_a_step(&self) {
        std::fs::write(self.github_output(), "").expect("write GITHUB_OUTPUT file");
    }

    fn write(&self, repository_path: &str, content: &str) {
        let file = self.repository().join(repository_path);
        std::fs::create_dir_all(file.parent().expect("a file has a directory"))
            .expect("create directory");
        std::fs::write(&file, content).expect("write file");
    }

    fn sarif_results(&self) -> Vec<String> {
        let report = self.repository().join("reports/findings.sarif");
        let sarif = std::fs::read_to_string(&report)
            .unwrap_or_else(|error| panic!("no SARIF report at {}: {error}", report.display()));
        let sarif: Value = serde_json::from_str(&sarif).expect("the SARIF report is JSON");
        sarif["runs"][0]["results"]
            .as_array()
            .expect("the SARIF report has results")
            .iter()
            .map(|result| {
                let location = &result["locations"][0]["physicalLocation"];
                format!(
                    "{} {} {}:{}",
                    result["ruleId"].as_str().expect("ruleId"),
                    result["level"].as_str().expect("level"),
                    location["artifactLocation"]["uri"].as_str().expect("uri"),
                    location["region"]["startLine"],
                )
            })
            .collect()
    }

    /// The `github-review` step of the workflow: every value comes from the
    /// environment the runner and the Action give it, none from a flag.
    ///
    /// The step inherits nothing else but where a coverage build writes its
    /// profile. It trusts one root certificate that no server has, so a
    /// request to any HTTPS host, the real GitHub API among them, fails
    /// before it is sent.
    fn github_review_step(&self, api: &GithubApi) -> Command {
        self.step_running(api, &["github-review"])
    }

    fn step_running(&self, api: &GithubApi, command_line: &[&str]) -> Command {
        let mut step = Command::new(binary_path());
        step.args(command_line)
            .current_dir(self.repository())
            .env_clear()
            .env("SSL_CERT_FILE", self.trusted_roots())
            .env("GITHUB_API_URL", api.server.uri())
            .env("GITHUB_REPOSITORY", "o/r")
            .env("GITHUB_EVENT_PATH", self.event_payload())
            .env("GITHUB_TOKEN", TOKEN)
            .env("GITHUB_WORKSPACE", self.repository())
            .env("GITHUB_OUTPUT", self.github_output());
        if let Some(coverage_profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            step.env("LLVM_PROFILE_FILE", coverage_profile);
        }
        step
    }
}

fn file_entry(filename: &str, status: &str) -> Value {
    json!({
        "filename": filename,
        "status": status,
        "additions": 1,
        "deletions": 0,
        "changes": 1,
        "contents_url": format!("https://api.github.invalid/repos/o/r/contents/{filename}"),
    })
}

fn file_changed_at(filename: &str, status: &str, patch: &str) -> Value {
    let mut entry = file_entry(filename, status);
    entry["patch"] = patch.into();
    entry
}

fn added_file(filename: &str, content: &str) -> Value {
    let added_lines: String = content.lines().map(|line| format!("\n+{line}")).collect();
    file_changed_at(
        filename,
        "added",
        &format!("@@ -0,0 +1,{} @@{added_lines}", content.lines().count()),
    )
}

fn files_of_a_pull_request_that_adds_the_index_migration() -> Vec<Value> {
    vec![
        file_changed_at("README.md", "modified", "@@ -1 +1 @@\n-old\n+new"),
        added_file(INDEX_ORDERS_DOWN, "DROP INDEX idx_orders_customer_id;\n"),
        added_file(INDEX_ORDERS, INDEX_WITHOUT_CONCURRENTLY),
    ]
}

fn findings_listed_in(summary_comment: &str) -> Vec<&str> {
    summary_comment
        .lines()
        .filter(|line| line.starts_with("- **"))
        .collect()
}

fn review_comment(id: u64, path: &str, line: u64, body: &str) -> Value {
    json!({
        "url": "https://api.github.invalid/c",
        "pull_request_review_id": null,
        "id": id,
        "node_id": "n",
        "diff_hunk": "",
        "path": path,
        "position": null,
        "original_position": null,
        "commit_id": HEAD_COMMIT,
        "original_commit_id": HEAD_COMMIT,
        "user": null,
        "body": body,
        "created_at": "2024-01-01T00:00:00Z",
        "updated_at": "2024-01-01T00:00:00Z",
        "html_url": "https://github.invalid/c",
        "pull_request_url": "https://api.github.invalid/pr",
        "_links": {},
        "line": line,
        "original_line": line,
    })
}

fn issue_comment(id: u64, body: &str) -> Value {
    json!({
        "id": id,
        "node_id": "n",
        "url": "https://api.github.invalid/c",
        "html_url": "https://github.invalid/c",
        "body": body,
        "user": {
            "login": "github-actions[bot]",
            "id": 1,
            "node_id": "n",
            "avatar_url": "https://github.invalid/a",
            "gravatar_id": "",
            "url": "https://api.github.invalid/u",
            "html_url": "https://github.invalid/u",
            "followers_url": "https://api.github.invalid/u/followers",
            "following_url": "https://api.github.invalid/u/following",
            "gists_url": "https://api.github.invalid/u/gists",
            "starred_url": "https://api.github.invalid/u/starred",
            "subscriptions_url": "https://api.github.invalid/u/subscriptions",
            "organizations_url": "https://api.github.invalid/u/orgs",
            "repos_url": "https://api.github.invalid/u/repos",
            "events_url": "https://api.github.invalid/u/events",
            "received_events_url": "https://api.github.invalid/u/received_events",
            "type": "Bot",
            "site_admin": false,
            "name": null,
            "patch_url": null,
        },
        "created_at": "2024-01-01T00:00:00Z",
    })
}

/// The GitHub API of repository `o/r` with pull request 7, on 127.0.0.1.
/// A request it has no answer for gets HTTP 404.
struct GithubApi {
    server: MockServer,
}

impl GithubApi {
    /// Lists `files` for the pull request, has no comment on it and accepts
    /// every review and comment.
    async fn of_a_pull_request_with_files(files: Vec<Value>) -> Self {
        let api = Self {
            server: MockServer::start().await,
        };
        let pull_request = json!({
            "id": 1,
            "number": 7,
            "url": "https://api.github.invalid/repos/o/r/pulls/7",
            "locked": false,
            "head": { "ref": "index-orders", "sha": HEAD_COMMIT },
            "base": { "ref": "main", "sha": BASE_COMMIT },
        });
        for (listing, body) in [
            (FILES, json!(files)),
            (PULL_REQUEST, pull_request),
            (REVIEW_COMMENTS, json!([])),
            (ISSUE_COMMENTS, json!([])),
        ] {
            api.answers_unless_told_otherwise("GET", listing, 200, body)
                .await;
        }
        api.answers_unless_told_otherwise("POST", REVIEWS, 200, json!({}))
            .await;
        api.answers_unless_told_otherwise("POST", ISSUE_COMMENTS, 201, issue_comment(42, ""))
            .await;
        api
    }

    async fn of_a_pull_request_that_adds_the_index_migration() -> Self {
        Self::of_a_pull_request_with_files(files_of_a_pull_request_that_adds_the_index_migration())
            .await
    }

    async fn answers_unless_told_otherwise(
        &self,
        http_method: &str,
        route: &str,
        status: u16,
        body: Value,
    ) {
        const AFTER_EVERY_OTHER_ANSWER: u8 = 10;
        Mock::given(method(http_method))
            .and(path(route))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .with_priority(AFTER_EVERY_OTHER_ANSWER)
            .mount(&self.server)
            .await;
    }

    async fn answers(&self, http_method: &str, route: &str, status: u16, body: Value) {
        Mock::given(method(http_method))
            .and(path(route))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&self.server)
            .await;
    }

    async fn refuses(&self, http_method: &str, route: &str, status: u16, message: &str) {
        let error = json!({
            "message": message,
            "documentation_url": "https://docs.github.invalid/rest",
        });
        self.answers(http_method, route, status, error).await;
    }

    async fn refuses_once(&self, http_method: &str, route: &str, status: u16, message: &str) {
        let error = json!({
            "message": message,
            "documentation_url": "https://docs.github.invalid/rest",
        });
        Mock::given(method(http_method))
            .and(path(route))
            .respond_with(ResponseTemplate::new(status).set_body_json(error))
            .up_to_n_times(1)
            .mount(&self.server)
            .await;
    }

    async fn lists_files_in_pages(&self, pages: Vec<Vec<Value>>) {
        const BEFORE_THE_UNPAGED_LISTING: u8 = 1;
        let last_page = pages.len();
        for (page, files) in (1..).zip(pages) {
            let mut listing = ResponseTemplate::new(200).set_body_json(files);
            if page < last_page {
                let next_page = format!("{}{FILES}?page={}", self.server.uri(), page + 1);
                listing = listing.insert_header("link", format!("<{next_page}>; rel=\"next\""));
            }
            let request = Mock::given(method("GET")).and(path(FILES));
            let request = if page == 1 {
                request.and(query_param_is_missing("page"))
            } else {
                request.and(query_param("page", page.to_string()))
            };
            request
                .respond_with(listing)
                .with_priority(BEFORE_THE_UNPAGED_LISTING)
                .mount(&self.server)
                .await;
        }
    }

    /// Runs `step` and returns what it printed, wrote and sent here.
    ///
    /// # Panics
    ///
    /// When the step's `GITHUB_API_URL` is an HTTP URL of anything but this
    /// API, and when the step is still running after
    /// [`LONGEST_A_RUN_MAY_TAKE`].
    async fn run(&self, checkout: &Checkout, mut step: Command) -> ReviewRun {
        let api_url = step
            .get_envs()
            .find(|(name, _)| *name == "GITHUB_API_URL")
            .and_then(|(_, value)| value)
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        assert!(
            api_url == self.server.uri() || !api_url.contains("://"),
            "a step may only be given the API of the test, not '{api_url}'"
        );
        let (exit_code, stdout, stderr) =
            tokio::task::spawn_blocking(move || output_within(&mut step, LONGEST_A_RUN_MAY_TAKE))
                .await
                .expect("the thread that waits for the binary");
        let requests = self
            .server
            .received_requests()
            .await
            .expect("the API records its requests");
        ReviewRun {
            exit_code,
            stdout,
            stderr,
            github_output: std::fs::read_to_string(checkout.github_output())
                .expect("read GITHUB_OUTPUT file"),
            requests,
        }
    }

    async fn run_the_workflow_step(&self, checkout: &Checkout) -> ReviewRun {
        self.run(checkout, checkout.github_review_step(self)).await
    }
}

fn output_within(command: &mut Command, limit: Duration) -> (Option<i32>, String, String) {
    fn read_in_the_background(
        mut stream: impl Read + Send + 'static,
    ) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stream.read_to_string(&mut text);
            text
        })
    }

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to execute pg-migration-lint binary");
    let stdout = read_in_the_background(child.stdout.take().expect("piped stdout"));
    let stderr = read_in_the_background(child.stderr.take().expect("piped stderr"));

    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait().expect("wait for the binary") {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => break None,
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    if status.is_none() {
        child.kill().expect("stop the binary");
        child.wait().expect("wait for the stopped binary");
    }
    let stdout = stdout.join().expect("stdout reader");
    let stderr = stderr.join().expect("stderr reader");
    match status {
        Some(status) => (status.code(), stdout, stderr),
        None => panic!(
            "the binary was still running after {limit:?} and was stopped.\n\
             stdout: {stdout}\nstderr: {stderr}"
        ),
    }
}

struct ReviewRun {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    github_output: String,
    requests: Vec<wiremock::Request>,
}

impl ReviewRun {
    fn routes_of(&self, is_wanted: impl Fn(&wiremock::Request) -> bool) -> Vec<String> {
        self.requests
            .iter()
            .filter(|request| is_wanted(request))
            .map(|request| format!("{} {}", request.method, request.url.path()))
            .collect()
    }

    fn requests_sent(&self) -> Vec<String> {
        self.routes_of(|_| true)
    }

    fn writes(&self) -> Vec<String> {
        self.routes_of(|request| request.method.as_str() != "GET")
    }

    fn times_sent(&self, http_method: &str, route: &str) -> usize {
        self.routes_of(|request| {
            request.method.as_str() == http_method && request.url.path() == route
        })
        .len()
    }

    fn bodies_posted_to(&self, route: &str) -> Vec<Value> {
        self.requests
            .iter()
            .filter(|request| request.method.as_str() == "POST" && request.url.path() == route)
            .map(|request| request.body_json().expect("a posted body is JSON"))
            .collect()
    }

    /// # Panics
    ///
    /// When the run did not post exactly one body to `route`, with what it
    /// sent instead.
    fn the_one_body_posted_to(&self, route: &str) -> Value {
        match <[Value; 1]>::try_from(self.bodies_posted_to(route)) {
            Ok([body]) => body,
            Err(bodies) => panic!(
                "expected one POST to {route}, got {}. The binary sent {:?} and exited with \
                 {:?}.\nstderr: {}",
                bodies.len(),
                self.requests_sent(),
                self.exit_code,
                self.stderr,
            ),
        }
    }

    fn the_review(&self) -> Value {
        self.the_one_body_posted_to(REVIEWS)
    }

    fn the_summary_comment(&self) -> String {
        self.the_one_body_posted_to(ISSUE_COMMENTS)["body"]
            .as_str()
            .expect("a comment has a body")
            .to_string()
    }

    fn bodies_patched_at(&self, route: &str) -> Vec<Value> {
        self.requests
            .iter()
            .filter(|request| request.method.as_str() == "PATCH" && request.url.path() == route)
            .map(|request| request.body_json().expect("a patched body is JSON"))
            .collect()
    }

    fn finding_lines_of_the_log(&self) -> Vec<&str> {
        self.stderr
            .lines()
            .filter(|line| line.starts_with("  ["))
            .collect()
    }

    fn last_stderr_line(&self) -> &str {
        self.stderr.lines().last().unwrap_or_default()
    }

    fn assert_exit_code(&self, expected: i32) {
        assert_eq!(
            self.exit_code,
            Some(expected),
            "requests: {:?}\nstderr: {}",
            self.requests_sent(),
            self.stderr
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finding_on_an_added_line_is_posted_as_one_review_comment_on_the_head_commit() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.the_review(),
        json!({
            "commit_id": HEAD_COMMIT,
            "event": "COMMENT",
            "comments": [{
                "path": INDEX_ORDERS,
                "line": 1,
                "side": "RIGHT",
                "body": inline_comment_of_the_index_finding("."),
            }],
        })
    );
    assert_eq!(
        run.writes(),
        [format!("POST {REVIEWS}"), format!("POST {ISSUE_COMMENTS}")]
    );
    assert_eq!(
        run.last_stderr_line(),
        "github-review: PR #7 comments are up to date -- inline comments: 0 unchanged, 1 new, \
         0 updated, 0 removed; summary comment created"
    );
    assert_eq!(run.stdout, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_comment_counts_the_finding_and_does_not_repeat_the_one_shown_inline() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;

    let summary = api
        .run_the_workflow_step(&checkout)
        .await
        .the_summary_comment();

    assert!(
        summary.starts_with("## pg-migration-lint\n"),
        "summary: {summary}"
    );
    assert!(
        summary.contains("| Error | 1 |\n| Warning | 0 |\n| Note | 0 |\n"),
        "summary: {summary}"
    );
    assert!(
        summary.contains("Every finding landed inline on a line this pull request's diff touches."),
        "summary: {summary}"
    );
    assert!(!summary.contains(INDEX_ORDERS), "summary: {summary}");
    assert!(
        summary.ends_with("<!-- pg-migration-lint:summary scope=. -->\n"),
        "summary: {summary}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_with_a_critical_finding_exits_1_and_writes_both_outputs_and_the_sarif_report() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;

    let run = api.run_the_workflow_step(&checkout).await;

    run.assert_exit_code(1);
    assert_eq!(run.github_output, "exit-code=1\nfindings-count=1\n");
    assert_eq!(
        checkout.sarif_results(),
        [format!("PGM001 error {INDEX_ORDERS}:1")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_request_without_findings_gets_no_comment_and_exits_0_with_an_empty_sarif_report() {
    let checkout = Checkout::with_an_index_created_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;

    let run = api.run_the_workflow_step(&checkout).await;

    run.assert_exit_code(0);
    assert_eq!(run.writes(), Vec::<String>::new());
    assert_eq!(run.github_output, "exit-code=0\nfindings-count=0\n");
    assert_eq!(checkout.sarif_results(), Vec::<String>::new());
    assert_eq!(
        run.last_stderr_line(),
        "github-review: PR #7 is clean -- no comments posted"
    );
    assert_eq!(run.stdout, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finding_on_a_line_outside_the_diff_is_listed_in_the_summary_comment_and_not_posted_inline()
 {
    let checkout = Checkout::whose_pull_request_adds(&format!(
        "{INDEX_WITHOUT_CONCURRENTLY}\n\nCOMMENT ON TABLE orders IS 'orders of customers';\n"
    ));
    let api = GithubApi::of_a_pull_request_with_files(vec![file_changed_at(
        INDEX_ORDERS,
        "modified",
        "@@ -3,0 +4 @@\n+COMMENT ON TABLE orders IS 'orders of customers';",
    )])
    .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(run.writes(), [format!("POST {ISSUE_COMMENTS}")]);
    assert_eq!(
        findings_listed_in(&run.the_summary_comment()),
        [format!(
            "- **error** `PGM001` {INDEX_ORDERS}:1-1 -- {INDEX_FINDING_IN_A_COMMENT} (outside this pull \
             request's diff)"
        )]
    );
    assert_eq!(
        checkout.sarif_results(),
        [format!("PGM001 error {INDEX_ORDERS}:1")]
    );
    assert_eq!(
        run.finding_lines_of_the_log(),
        [format!(
            "  [summary:OutsideDiff] CRITICAL PGM001 {INDEX_ORDERS}:1-1 -- {INDEX_FINDING}"
        )]
    );
    run.assert_exit_code(1);
    assert_eq!(run.github_output, "exit-code=1\nfindings-count=1\n");
}

const SECOND_INDEX_WITHOUT_CONCURRENTLY: &str =
    "CREATE INDEX idx_orders_id_customer_id ON orders (id, customer_id);";

impl Checkout {
    fn whose_pull_request_adds_a_second_index_below_the_one_already_in_the_index_migration() -> Self
    {
        Self::whose_pull_request_adds(&format!(
            "{INDEX_WITHOUT_CONCURRENTLY}\n{SECOND_INDEX_WITHOUT_CONCURRENTLY}\n"
        ))
    }
}

impl GithubApi {
    async fn of_a_pull_request_that_adds_a_second_index_below_the_one_already_in_the_index_migration()
    -> Self {
        Self::of_a_pull_request_with_files(vec![file_changed_at(
            INDEX_ORDERS,
            "modified",
            &format!("@@ -2,0 +3 @@\n+{SECOND_INDEX_WITHOUT_CONCURRENTLY}"),
        )])
        .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_comment_the_inline_comment_the_log_and_the_sarif_report_name_a_file_by_one_path()
 {
    let checkout = Checkout::whose_pull_request_adds_a_second_index_below_the_one_already_in_the_index_migration();
    let api = GithubApi::of_a_pull_request_that_adds_a_second_index_below_the_one_already_in_the_index_migration().await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(run.the_review()["comments"][0]["path"], INDEX_ORDERS);
    assert_eq!(
        findings_listed_in(&run.the_summary_comment()),
        [format!(
            "- **error** `PGM001` {INDEX_ORDERS}:1-1 -- {INDEX_FINDING_IN_A_COMMENT} (outside this pull \
             request's diff)"
        )]
    );
    assert_eq!(
        run.finding_lines_of_the_log(),
        [
            format!("  [inline] CRITICAL PGM001 {INDEX_ORDERS}:3-3 -- {INDEX_FINDING}"),
            format!(
                "  [summary:OutsideDiff] CRITICAL PGM001 {INDEX_ORDERS}:1-1 -- {INDEX_FINDING}"
            ),
        ]
    );
    assert_eq!(
        checkout.sarif_results(),
        [
            format!("PGM001 error {INDEX_ORDERS}:1"),
            format!("PGM001 error {INDEX_ORDERS}:3"),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_comment_that_names_its_file_with_a_leading_dot_slash_is_edited_in_place_and_its_inline_comment_is_kept()
 {
    let checkout = Checkout::whose_pull_request_adds_a_second_index_below_the_one_already_in_the_index_migration();
    let summary_of_this_version =
        GithubApi::of_a_pull_request_that_adds_a_second_index_below_the_one_already_in_the_index_migration()
            .await
            .run_the_workflow_step(&checkout)
            .await
            .the_summary_comment();
    let summary_of_an_earlier_version = summary_of_this_version.replace(
        &format!("`PGM001` {INDEX_ORDERS}:1-1"),
        &format!("`PGM001` ./{INDEX_ORDERS}:1-1"),
    );
    assert_ne!(summary_of_an_earlier_version, summary_of_this_version);
    assert!(
        summary_of_an_earlier_version.ends_with("<!-- pg-migration-lint:summary scope=. -->\n"),
        "summary: {summary_of_an_earlier_version}"
    );
    checkout.runner_starts_a_step();
    let api = GithubApi::of_a_pull_request_that_adds_a_second_index_below_the_one_already_in_the_index_migration().await;
    let inline_comment_of_an_earlier_version = review_comment(
        100,
        INDEX_ORDERS,
        3,
        &inline_comment_of_the_index_finding("."),
    );
    api.answers(
        "GET",
        REVIEW_COMMENTS,
        200,
        json!([inline_comment_of_an_earlier_version]),
    )
    .await;
    api.answers(
        "GET",
        ISSUE_COMMENTS,
        200,
        json!([issue_comment(200, &summary_of_an_earlier_version)]),
    )
    .await;
    api.answers("PATCH", ISSUE_COMMENT_200, 200, issue_comment(200, ""))
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(run.writes(), [format!("PATCH {ISSUE_COMMENT_200}")]);
    assert_eq!(
        run.bodies_patched_at(ISSUE_COMMENT_200),
        [json!({ "body": summary_of_this_version })]
    );
    assert_eq!(
        run.last_stderr_line(),
        "github-review: PR #7 comments are up to date -- inline comments: 1 unchanged, 0 new, \
         0 updated, 0 removed; summary comment updated"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_run_on_the_comments_of_the_first_writes_nothing_to_the_pull_request() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let first_api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let first_run = first_api.run_the_workflow_step(&checkout).await;
    let posted_inline = &first_run.the_review()["comments"][0];

    checkout.runner_starts_a_step();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let inline_comment = review_comment(
        100,
        posted_inline["path"].as_str().expect("path"),
        posted_inline["line"].as_u64().expect("line"),
        posted_inline["body"].as_str().expect("body"),
    );
    api.answers("GET", REVIEW_COMMENTS, 200, json!([inline_comment]))
        .await;
    let summary_comment = issue_comment(200, &first_run.the_summary_comment());
    api.answers("GET", ISSUE_COMMENTS, 200, json!([summary_comment]))
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(run.writes(), Vec::<String>::new());
    assert_eq!(
        run.last_stderr_line(),
        "github-review: PR #7 comments are up to date -- inline comments: 1 unchanged, 0 new, \
         0 updated, 0 removed; summary comment unchanged"
    );
    run.assert_exit_code(1);
    assert_eq!(run.github_output, "exit-code=1\nfindings-count=1\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_inline_comment_3_0_0_posted_is_edited_once_to_show_code_and_the_next_run_writes_nothing()
 {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let summary_comment = GithubApi::of_a_pull_request_that_adds_the_index_migration()
        .await
        .run_the_workflow_step(&checkout)
        .await
        .the_summary_comment();
    checkout.runner_starts_a_step();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let posted_by_3_0_0 = review_comment(
        100,
        INDEX_ORDERS,
        1,
        &inline_comment_of_the_index_finding_as_3_0_0_posted_it(),
    );
    api.answers("GET", REVIEW_COMMENTS, 200, json!([posted_by_3_0_0]))
        .await;
    api.answers(
        "GET",
        ISSUE_COMMENTS,
        200,
        json!([issue_comment(200, &summary_comment)]),
    )
    .await;
    api.answers("PATCH", REVIEW_COMMENT_100, 200, json!({}))
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(run.writes(), [format!("PATCH {REVIEW_COMMENT_100}")]);
    assert_eq!(
        run.bodies_patched_at(REVIEW_COMMENT_100),
        [json!({ "body": inline_comment_of_the_index_finding(".") })]
    );
    assert_eq!(
        run.last_stderr_line(),
        "github-review: PR #7 comments are up to date -- inline comments: 0 unchanged, 0 new, \
         1 updated, 0 removed; summary comment unchanged"
    );

    checkout.runner_starts_a_step();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let edited = review_comment(
        100,
        INDEX_ORDERS,
        1,
        &inline_comment_of_the_index_finding("."),
    );
    api.answers("GET", REVIEW_COMMENTS, 200, json!([edited]))
        .await;
    api.answers(
        "GET",
        ISSUE_COMMENTS,
        200,
        json!([issue_comment(200, &summary_comment)]),
    )
    .await;

    let next_run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(next_run.writes(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_comment_3_0_0_posted_is_edited_once_to_show_code_and_the_next_run_writes_nothing()
 {
    let checkout = Checkout::whose_pull_request_adds(&format!(
        "{INDEX_WITHOUT_CONCURRENTLY}\n\nCOMMENT ON TABLE orders IS 'orders of customers';\n"
    ));
    let files = || {
        vec![file_changed_at(
            INDEX_ORDERS,
            "modified",
            "@@ -3,0 +4 @@\n+COMMENT ON TABLE orders IS 'orders of customers';",
        )]
    };
    let summary_of_this_version = GithubApi::of_a_pull_request_with_files(files())
        .await
        .run_the_workflow_step(&checkout)
        .await
        .the_summary_comment();
    let summary_3_0_0_posted =
        summary_of_this_version.replace(INDEX_FINDING_IN_A_COMMENT, INDEX_FINDING);
    assert_ne!(summary_3_0_0_posted, summary_of_this_version);
    checkout.runner_starts_a_step();
    let api = GithubApi::of_a_pull_request_with_files(files()).await;
    api.answers(
        "GET",
        ISSUE_COMMENTS,
        200,
        json!([issue_comment(200, &summary_3_0_0_posted)]),
    )
    .await;
    api.answers("PATCH", ISSUE_COMMENT_200, 200, issue_comment(200, ""))
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(run.writes(), [format!("PATCH {ISSUE_COMMENT_200}")]);
    assert_eq!(
        run.bodies_patched_at(ISSUE_COMMENT_200),
        [json!({ "body": summary_of_this_version })]
    );

    checkout.runner_starts_a_step();
    let api = GithubApi::of_a_pull_request_with_files(files()).await;
    api.answers(
        "GET",
        ISSUE_COMMENTS,
        200,
        json!([issue_comment(200, &summary_of_this_version)]),
    )
    .await;

    let next_run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(next_run.writes(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_table_name_written_as_markdown_is_text_beside_the_code_of_the_inline_comment() {
    let checkout = Checkout::whose_pull_request_adds(
        "CREATE INDEX idx_named_as_markdown ON \"o` *b* `x [a](http://e.example) @octocat\" (id);\n",
    );
    checkout.write(
        CREATE_ORDERS,
        "CREATE TABLE \"o` *b* `x [a](http://e.example) @octocat\" (id bigint PRIMARY KEY);\n",
    );
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.the_review()["comments"][0]["body"],
        json!(
            "**error** `CREATE INDEX` on existing table 'o\\` \\*b\\* \\`x \
             [a\\](http:&#8203;//e.example) @&#8203;octocat' should use `CONCURRENTLY` to avoid \
             holding a SHARE lock that blocks writes. (PGM001)\n\n\
             <!-- pg-migration-lint:inline scope=. key=PGM001-8b4be11ae0077ff9 -->"
        )
    );
}

impl Checkout {
    /// The migrations of the `all-rules` fixture, linted with every rule.
    fn of_the_all_rules_fixture() -> Self {
        let checkout = Self::whose_pull_request_adds("");
        let migrations = checkout.repository().join("db/migrations");
        std::fs::remove_dir_all(&migrations).expect("empty the migrations directory");
        common::copy_directory(
            &common::fixture_repos().join("all-rules/migrations"),
            &migrations,
        );
        let every_rule: Vec<String> = pg_migration_lint::RuleId::lint_rules()
            .map(|rule| format!("\"{rule}\""))
            .collect();
        checkout.write(
            "pg-migration-lint.toml",
            &format!(
                "[migrations]\npaths = [\"db/migrations\"]\n\n[output]\ndir = \"reports\"\n\n\
                 [rules]\nenabled = [{}]\n",
                every_rule.join(", ")
            ),
        );
        checkout
    }

    fn files_the_all_rules_fixture_adds_to_its_baseline(&self) -> Vec<Value> {
        common::changed_files_for("all-rules")
            .iter()
            .map(|name| {
                let file = format!("db/migrations/{name}");
                let content = std::fs::read_to_string(self.repository().join(&file))
                    .expect("read a migration of the fixture");
                added_file(&file, &content)
            })
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_inline_comments_of_the_all_rules_fixture_show_what_the_linter_wrote_as_code() {
    let checkout = Checkout::of_the_all_rules_fixture();
    let api = GithubApi::of_a_pull_request_with_files(
        checkout.files_the_all_rules_fixture_adds_to_its_baseline(),
    )
    .await;

    let run = api.run_the_workflow_step(&checkout).await;

    let review = run.the_review();
    let comments: Vec<String> = review["comments"]
        .as_array()
        .expect("a review has comments")
        .iter()
        .map(|comment| {
            format!(
                "{}:{}\n{}\n",
                comment["path"].as_str().expect("path"),
                comment["line"],
                comment["body"].as_str().expect("body"),
            )
        })
        .collect();
    insta::assert_snapshot!(comments.join("\n"));
    assert_eq!(findings_listed_in(&run.the_summary_comment()), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_outputs_are_appended_to_what_the_github_output_file_already_holds() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    std::fs::write(checkout.github_output(), "earlier-output=kept\n")
        .expect("write GITHUB_OUTPUT file");
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.github_output,
        "earlier-output=kept\nexit-code=1\nfindings-count=1\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_migration_listed_on_the_third_page_of_the_pull_requests_files_is_linted() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_with_files(vec![]).await;
    api.lists_files_in_pages(vec![
        vec![file_changed_at(
            "README.md",
            "modified",
            "@@ -1 +1 @@\n-old\n+new",
        )],
        vec![added_file(
            INDEX_ORDERS_DOWN,
            "DROP INDEX idx_orders_customer_id;\n",
        )],
        vec![added_file(INDEX_ORDERS, INDEX_WITHOUT_CONCURRENTLY)],
    ])
    .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(run.the_review()["comments"][0]["path"], INDEX_ORDERS);
    assert_eq!(
        run.requests
            .iter()
            .filter(|request| request.url.path() == FILES)
            .map(|request| request.url.query().unwrap_or_default().to_string())
            .collect::<Vec<_>>(),
        ["", "page=2", "page=3"]
    );
}

#[rstest::rstest]
#[case::github_token(Some("test-token"), None)]
#[case::gh_token(None, Some("test-token"))]
#[case::github_token_before_gh_token(Some("test-token"), Some("other-test-token"))]
#[tokio::test(flavor = "multi_thread")]
async fn every_request_is_authorized_with_the_token_of_the_environment(
    #[case] github_token: Option<&str>,
    #[case] gh_token: Option<&str>,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let mut step = checkout.github_review_step(&api);
    step.env_remove("GITHUB_TOKEN");
    for (variable, token) in [("GITHUB_TOKEN", github_token), ("GH_TOKEN", gh_token)] {
        if let Some(token) = token {
            step.env(variable, token);
        }
    }

    let run = api.run(&checkout, step).await;

    let mut authorizations: Vec<&str> = run
        .requests
        .iter()
        .map(|request| {
            request
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("none")
        })
        .collect();
    authorizations.dedup();
    assert_eq!(authorizations, ["Bearer test-token"], "{}", run.stderr);
    assert_eq!(run.bodies_posted_to(REVIEWS).len(), 1, "{}", run.stderr);
}

#[rstest::rstest]
#[case::flag_none_with_a_critical_finding(None, Some("none"), 0)]
#[case::flag_critical_over_none_in_the_config_file(Some("none"), Some("critical"), 1)]
#[case::none_in_the_config_file(Some("none"), None, 0)]
#[case::the_default_threshold(None, None, 1)]
#[tokio::test(flavor = "multi_thread")]
async fn the_exit_code_follows_the_fail_on_flag_and_then_the_config_file(
    #[case] fail_on_in_the_config_file: Option<&str>,
    #[case] fail_on_flag: Option<&str>,
    #[case] exit_code: i32,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    if let Some(fail_on) = fail_on_in_the_config_file {
        checkout.write(
            "pg-migration-lint.toml",
            &format!(
                "[migrations]\npaths = [\"db/migrations\"]\n\n[output]\ndir = \"reports\"\n\n\
                 [cli]\nfail_on = \"{fail_on}\"\n"
            ),
        );
    }
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let mut step = checkout.github_review_step(&api);
    if let Some(fail_on) = fail_on_flag {
        step.args(["--fail-on", fail_on]);
    }

    let run = api.run(&checkout, step).await;

    run.assert_exit_code(exit_code);
    assert_eq!(
        run.github_output,
        format!("exit-code={exit_code}\nfindings-count=1\n")
    );
    assert_eq!(run.bodies_posted_to(REVIEWS).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_output_formats_list_exits_2_naming_the_formats_and_writes_nothing_to_the_pull_request()
 {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    checkout.write(
        "pg-migration-lint.toml",
        "[migrations]\npaths = [\"db/migrations\"]\n\n[output]\nformats = []\ndir = \"reports\"\n",
    );
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;

    let run = api.run_the_workflow_step(&checkout).await;

    run.assert_exit_code(2);
    assert_eq!(
        run.stderr,
        "Error: Failed to load configuration from pg-migration-lint.toml: Invalid configuration: \
         output.formats is empty. List at least one format. Valid values: sarif, text\n"
    );
    assert_eq!(run.writes(), Vec::<String>::new());
    assert_eq!(run.github_output, "");
    assert_eq!(run.stdout, "");
    assert!(!checkout.repository().join("reports").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_config_flag_names_the_config_file_the_run_lints_with() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    checkout.write(
        "lint-ci.toml",
        "[migrations]\npaths = [\"db/migrations\"]\n\n[output]\ndir = \"ci-reports\"\n\n\
         [rules]\ndisabled = [\"PGM001\"]\n",
    );
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let mut step = checkout.github_review_step(&api);
    step.args(["--config", "lint-ci.toml"]);

    let run = api.run(&checkout, step).await;

    run.assert_exit_code(0);
    assert_eq!(run.writes(), Vec::<String>::new());
    assert_eq!(run.github_output, "exit-code=0\nfindings-count=0\n");
    assert!(
        checkout
            .repository()
            .join("ci-reports/findings.sarif")
            .is_file(),
        "stderr: {}",
        run.stderr
    );
}

const WRITE_IT_AFTER: &str = "is written before 'github-review', which reads only the flags \
                              written after it. Write it after 'github-review'.";
const NOT_A_FLAG_OF_GITHUB_REVIEW: &str =
    "cannot be used with 'github-review'. Remove it, or run without 'github-review'.";

#[rstest::rstest]
#[case::config(&["--config", "lint-ci.toml"], "--config", WRITE_IT_AFTER)]
#[case::config_with_an_equals_sign(&["--config=lint-ci.toml"], "--config", WRITE_IT_AFTER)]
#[case::config_in_its_short_form(&["-c", "lint-ci.toml"], "-c", WRITE_IT_AFTER)]
#[case::fail_on(&["--fail-on", "none"], "--fail-on", WRITE_IT_AFTER)]
#[case::changed_files(&["--changed-files", INDEX_ORDERS], "--changed-files", NOT_A_FLAG_OF_GITHUB_REVIEW)]
#[case::changed_files_from(&["--changed-files-from", "changed.txt"], "--changed-files-from", NOT_A_FLAG_OF_GITHUB_REVIEW)]
#[case::format(&["--format", "text"], "--format", NOT_A_FLAG_OF_GITHUB_REVIEW)]
#[case::explain(&["--explain", "PGM001"], "--explain", NOT_A_FLAG_OF_GITHUB_REVIEW)]
#[case::explain_config(&["--explain-config=output"], "--explain-config", NOT_A_FLAG_OF_GITHUB_REVIEW)]
#[case::list_rules(&["--list-rules=enabled"], "--list-rules", NOT_A_FLAG_OF_GITHUB_REVIEW)]
#[case::validate_config(&["--validate-config"], "--validate-config", NOT_A_FLAG_OF_GITHUB_REVIEW)]
#[tokio::test(flavor = "multi_thread")]
async fn a_flag_of_the_plain_lint_run_before_github_review_exits_2_naming_the_flag_before_any_request(
    #[case] flag: &[&str],
    #[case] flag_as_written: &str,
    #[case] what_to_do: &str,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    checkout.write(
        "lint-ci.toml",
        "[migrations]\npaths = [\"db/migrations\"]\n\n[output]\ndir = \"ci-reports\"\n",
    );
    checkout.write("changed.txt", &format!("{INDEX_ORDERS}\n"));
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let step = checkout.step_running(&api, &[flag, &["github-review"]].concat());

    let run = api.run(&checkout, step).await;

    run.assert_exit_code(2);
    assert_eq!(
        run.stderr,
        format!(
            "error: '{flag_as_written}' {what_to_do}\n\n\
             Usage: pg-migration-lint [OPTIONS] [COMMAND]\n\n\
             For more information, try '--help'.\n"
        )
    );
    assert_eq!(run.requests_sent(), Vec::<String>::new());
    assert_eq!(run.github_output, "");
    assert_eq!(run.stdout, "");
    assert!(!checkout.repository().join("reports").exists());
    assert!(!checkout.repository().join("ci-reports").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn every_flag_written_before_github_review_gets_a_line_in_the_order_written_and_a_flag_after_it_none()
 {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let step = checkout.step_running(
        &api,
        &[
            "--format",
            "text",
            "-c",
            "lint-ci.toml",
            "github-review",
            "--fail-on",
            "none",
        ],
    );

    let run = api.run(&checkout, step).await;

    run.assert_exit_code(2);
    assert_eq!(
        run.stderr,
        format!(
            "error: '--format' {NOT_A_FLAG_OF_GITHUB_REVIEW}\n\
             error: '-c' {WRITE_IT_AFTER}\n\n\
             Usage: pg-migration-lint [OPTIONS] [COMMAND]\n\n\
             For more information, try '--help'.\n"
        )
    );
    assert_eq!(run.requests_sent(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_statement_that_fails_to_parse_with_pgm902_disabled_is_warned_about_on_stderr_and_gets_no_comment()
 {
    const INDEX_WITH_A_TYPO: &str =
        "CREATE INDEKS idx_orders_customer_id ON orders (customer_id);\n";
    let checkout = Checkout::whose_pull_request_adds(INDEX_WITH_A_TYPO);
    checkout.write(
        "pg-migration-lint.toml",
        "[migrations]\npaths = [\"db/migrations\"]\n\n[output]\ndir = \"reports\"\n\n\
         [rules]\ndisabled = [\"PGM902\"]\n",
    );
    let api =
        GithubApi::of_a_pull_request_with_files(vec![added_file(INDEX_ORDERS, INDEX_WITH_A_TYPO)])
            .await;

    let run = api.run_the_workflow_step(&checkout).await;

    run.assert_exit_code(0);
    assert_eq!(run.writes(), Vec::<String>::new());
    assert_eq!(run.github_output, "exit-code=0\nfindings-count=0\n");
    assert_eq!(checkout.sarif_results(), Vec::<String>::new());
    let warnings: Vec<&str> = run
        .stderr
        .lines()
        .filter(|line| line.contains("fails to parse"))
        .collect();
    assert_eq!(
        warnings,
        [format!(
            "Warning: '{INDEX_ORDERS}' line 1: statement fails to parse (syntax error at or \
             near \"INDEKS\"). It is not linted and not replayed, so the statements and \
             migrations after it are linted as if it changed nothing. PGM902 is disabled, so \
             this is not a finding."
        )]
    );
    assert_eq!(run.stdout, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_comment_scope_flag_names_the_scope_in_the_marker_of_each_comment_and_the_summary_title()
 {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let mut step = checkout.github_review_step(&api);
    step.args(["--comment-scope", "billing"]);

    let run = api.run(&checkout, step).await;

    assert_eq!(
        run.the_review()["comments"][0]["body"],
        inline_comment_of_the_index_finding("billing")
    );
    let summary = run.the_summary_comment();
    assert!(
        summary.starts_with("## pg-migration-lint (`billing`)\n"),
        "summary: {summary}"
    );
    assert!(
        summary.ends_with("<!-- pg-migration-lint:summary scope=billing -->\n"),
        "summary: {summary}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_leaves_the_comments_of_another_comment_scope_and_posts_its_own() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let comment_of_the_default_scope = review_comment(
        100,
        INDEX_ORDERS,
        1,
        &inline_comment_of_the_index_finding("."),
    );
    api.answers(
        "GET",
        REVIEW_COMMENTS,
        200,
        json!([comment_of_the_default_scope]),
    )
    .await;
    let mut step = checkout.github_review_step(&api);
    step.args(["--comment-scope", "billing"]);

    let run = api.run(&checkout, step).await;

    assert_eq!(
        run.writes(),
        [format!("POST {REVIEWS}"), format!("POST {ISSUE_COMMENTS}")]
    );
}

#[rstest::rstest]
#[case::bad_credentials_listing_files("GET", FILES, 401, "Failed to fetch changed files for o/r#7")]
#[case::forbidden_listing_files("GET", FILES, 403, "Failed to fetch changed files for o/r#7")]
#[case::no_such_pull_request_listing_files(
    "GET",
    FILES,
    404,
    "Failed to fetch changed files for o/r#7"
)]
#[case::server_error_listing_files("GET", FILES, 500, "Failed to fetch changed files for o/r#7")]
#[case::server_error_fetching_the_pull_request(
    "GET",
    PULL_REQUEST,
    500,
    "Failed to fetch PR #7 for o/r"
)]
#[case::server_error_listing_review_comments(
    "GET",
    REVIEW_COMMENTS,
    500,
    "Failed to post PR comments: Failed to list review comments on o/r#7"
)]
#[case::server_error_listing_issue_comments(
    "GET",
    ISSUE_COMMENTS,
    500,
    "Failed to post PR comments: Failed to list issue comments on o/r#7"
)]
#[case::summary_comment_not_accepted(
    "POST",
    ISSUE_COMMENTS,
    422,
    "Failed to post PR comments: Failed to create the summary comment on o/r#7"
)]
#[case::server_error_posting_the_summary_comment(
    "POST",
    ISSUE_COMMENTS,
    500,
    "Failed to post PR comments: Failed to create the summary comment on o/r#7"
)]
#[tokio::test(flavor = "multi_thread")]
async fn an_api_error_exits_2_names_the_failed_step_and_githubs_message_and_writes_no_output(
    #[case] http_method: &str,
    #[case] route: &str,
    #[case] status: u16,
    #[case] failed_step: &str,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    api.refuses(http_method, route, status, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    run.assert_exit_code(2);
    assert!(
        run.stderr.ends_with(&format!(
            "Error: {failed_step}: GitHub: the message of the API\n\
             Documentation URL: https://docs.github.invalid/rest\n"
        )),
        "stderr: {}",
        run.stderr
    );
    assert_eq!(run.github_output, "");
    assert_eq!(run.stdout, "");
}

#[rstest::rstest]
#[case::not_found(404, 0)]
#[case::unprocessable(422, 1)]
#[case::server_error(500, 0)]
#[tokio::test(flavor = "multi_thread")]
async fn a_review_github_does_not_accept_puts_the_finding_in_the_summary_comment_and_the_run_ends_as_usual(
    #[case] status: u16,
    #[case] times_the_review_is_sent_again_with_a_body: usize,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    api.refuses("POST", REVIEWS, status, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    let reviews_with_a_body = run
        .bodies_posted_to(REVIEWS)
        .iter()
        .filter(|review| !review["body"].is_null())
        .count();
    assert_eq!(
        reviews_with_a_body,
        times_the_review_is_sent_again_with_a_body,
        "requests: {:?}",
        run.requests_sent()
    );
    let summary = run.the_summary_comment();
    assert_eq!(
        findings_listed_in(&summary),
        [format!(
            "- **error** `PGM001` {INDEX_ORDERS}:1-1 -- {INDEX_FINDING_IN_A_COMMENT} (inline comment could \
             not be posted)"
        )]
    );
    assert!(
        summary.contains("the message of the API"),
        "summary: {summary}"
    );
    assert!(
        run.stderr.contains(
            "Warning: failed to post inline review comments on o/r#7: Failed to create the \
             batched inline review on o/r#7: "
        ),
        "stderr: {}",
        run.stderr
    );
    assert_eq!(
        run.last_stderr_line(),
        "github-review: PR #7 comments are incomplete, see the warnings above -- inline \
         comments: 0 unchanged, 0 new, 0 updated, 0 removed, 1 not posted (listed in the summary \
         comment); summary comment created"
    );
    run.assert_exit_code(1);
    assert_eq!(run.github_output, "exit-code=1\nfindings-count=1\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_refused_for_having_no_body_is_posted_again_with_one_and_then_counts_as_posted() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    api.refuses_once("POST", REVIEWS, 422, "Unprocessable Entity")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    let reviews = run.bodies_posted_to(REVIEWS);
    let bodies: Vec<&Value> = reviews.iter().map(|review| &review["body"]).collect();
    assert_eq!(bodies, [&Value::Null, &json!("pg-migration-lint findings")]);
    assert_eq!(reviews[1]["comments"], reviews[0]["comments"]);
    assert_eq!(reviews[1]["commit_id"], HEAD_COMMIT);
    assert!(
        run.the_summary_comment()
            .contains("Every finding landed inline on a line this pull request's diff touches."),
        "summary: {}",
        run.the_summary_comment()
    );
    assert_eq!(
        run.last_stderr_line(),
        "github-review: PR #7 comments are up to date -- inline comments: 0 unchanged, 1 new, \
         0 updated, 0 removed; summary comment created"
    );
}

#[rstest::rstest]
#[case::the_review(REVIEWS)]
#[case::the_summary_comment(ISSUE_COMMENTS)]
#[tokio::test(flavor = "multi_thread")]
async fn a_post_github_answers_with_a_server_error_or_429_is_sent_once(
    #[case] route: &str,
    #[values(500, 503, 429)] status: u16,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    api.refuses("POST", route, status, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.times_sent("POST", route),
        1,
        "requests: {:?}",
        run.requests_sent()
    );
}

#[rstest::rstest]
#[case::the_files(FILES, 500)]
#[case::the_files(FILES, 503)]
#[case::the_files(FILES, 429)]
#[case::the_pull_request(PULL_REQUEST, 500)]
#[case::the_pull_request(PULL_REQUEST, 503)]
#[case::the_pull_request(PULL_REQUEST, 429)]
#[case::the_review_comments(REVIEW_COMMENTS, 500)]
#[case::the_review_comments(REVIEW_COMMENTS, 503)]
#[case::the_issue_comments(ISSUE_COMMENTS, 500)]
#[case::the_issue_comments(ISSUE_COMMENTS, 503)]
#[tokio::test(flavor = "multi_thread")]
async fn a_get_github_keeps_answering_with_a_server_error_or_429_is_sent_four_times_and_ends_the_run_with_exit_code_2(
    #[case] route: &str,
    #[case] status: u16,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    api.refuses("GET", route, status, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.times_sent("GET", route),
        4,
        "requests: {:?}",
        run.requests_sent()
    );
    run.assert_exit_code(2);
}

#[rstest::rstest]
#[case::the_review_comments(REVIEW_COMMENTS, "no comments were posted on PR #7")]
#[case::the_issue_comments(
    ISSUE_COMMENTS,
    "posting comments on PR #7 stopped part-way: 1 inline comment(s) were posted, 0 updated \
     and 0 removed before it"
)]
#[tokio::test(flavor = "multi_thread")]
async fn a_listing_of_comments_github_keeps_answering_with_429_is_sent_four_times_and_ends_the_run_as_a_rate_limit_403_does(
    #[case] route: &str,
    #[case] what_was_posted: &str,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    api.refuses("GET", route, 429, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.times_sent("GET", route),
        4,
        "requests: {:?}",
        run.requests_sent()
    );
    assert!(
        run.stderr.contains(&format!(
            "{RATE_LIMIT_WARNING}Warning: {what_was_posted}. Its 1 finding(s) are"
        )),
        "stderr: {}",
        run.stderr
    );
    run.assert_exit_code(1);
    assert_eq!(run.github_output, "exit-code=1\nfindings-count=1\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_of_the_summary_comment_github_keeps_answering_with_429_ends_the_run_with_the_rate_limit_warning_and_the_exit_code_of_the_findings()
 {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let summary = issue_comment(200, &summary_comment_of_an_earlier_run());
    api.answers("GET", ISSUE_COMMENTS, 200, json!([summary]))
        .await;
    api.refuses("PATCH", ISSUE_COMMENT_200, 429, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.times_sent("PATCH", ISSUE_COMMENT_200),
        4,
        "requests: {:?}",
        run.requests_sent()
    );
    assert!(
        run.stderr.contains(&format!(
            "{RATE_LIMIT_WARNING}Warning: posting comments on PR #7 stopped part-way: \
             1 inline comment(s) were posted, 0 updated and 0 removed before it. \
             Its 1 finding(s) are"
        )),
        "stderr: {}",
        run.stderr
    );
    assert!(
        run.stderr.contains(EARLIER_COMMENTS_MAY_REMAIN),
        "stderr: {}",
        run.stderr
    );
    run.assert_exit_code(1);
    assert_eq!(run.github_output, "exit-code=1\nfindings-count=1\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_of_the_summary_comment_of_a_clean_pull_request_github_keeps_answering_with_429_exits_0_and_warns_that_earlier_comments_may_remain()
 {
    let checkout = Checkout::with_an_index_created_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let summary = issue_comment(200, &summary_comment_of_an_earlier_run());
    api.answers("GET", ISSUE_COMMENTS, 200, json!([summary]))
        .await;
    api.refuses("DELETE", ISSUE_COMMENT_200, 429, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert!(
        run.stderr.contains(&format!(
            "{RATE_LIMIT_WARNING}Warning: no comments were posted on PR #7. Its 0 finding(s) are \
             the [inline] and [summary] lines above and annotations on this workflow run; the \
             exit code follows --fail-on as usual. {EARLIER_COMMENTS_MAY_REMAIN} Cause: "
        )),
        "stderr: {}",
        run.stderr
    );
    run.assert_exit_code(0);
    assert_eq!(run.github_output, "exit-code=0\nfindings-count=0\n");
    assert_eq!(run.stdout, "");
}

#[rstest::rstest]
#[case::the_files(FILES)]
#[case::the_pull_request(PULL_REQUEST)]
#[case::the_review_comments(REVIEW_COMMENTS)]
#[case::the_issue_comments(ISSUE_COMMENTS)]
#[tokio::test(flavor = "multi_thread")]
async fn a_get_github_answers_with_a_server_error_once_is_sent_again_and_the_run_ends_as_usual(
    #[case] route: &str,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    api.refuses_once("GET", route, 500, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.times_sent("GET", route),
        2,
        "requests: {:?}",
        run.requests_sent()
    );
    assert_eq!(
        run.writes(),
        [format!("POST {REVIEWS}"), format!("POST {ISSUE_COMMENTS}")]
    );
    assert_eq!(
        run.last_stderr_line(),
        "github-review: PR #7 comments are up to date -- inline comments: 0 unchanged, 1 new, \
         0 updated, 0 removed; summary comment created"
    );
    run.assert_exit_code(1);
    assert_eq!(run.github_output, "exit-code=1\nfindings-count=1\n");
}

#[rstest::rstest]
#[tokio::test(flavor = "multi_thread")]
async fn a_review_sent_again_with_a_body_that_github_answers_with_a_server_error_or_429_is_not_sent_a_third_time(
    #[values(500, 503, 429)] status: u16,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    api.refuses_once("POST", REVIEWS, 422, "Unprocessable Entity")
        .await;
    api.refuses("POST", REVIEWS, status, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.times_sent("POST", REVIEWS),
        2,
        "requests: {:?}",
        run.requests_sent()
    );
}

fn inline_comment_of_the_index_finding_as_a_warning() -> String {
    inline_comment_of_the_index_finding(".").replace("**error**", "**warning**")
}

fn summary_comment_of_an_earlier_run() -> String {
    "## pg-migration-lint\n\nfindings of an earlier run\n\n\
     <!-- pg-migration-lint:summary scope=. -->"
        .to_string()
}

#[rstest::rstest]
#[case::editing_a_review_comment(
    Checkout::with_an_index_created_without_concurrently(),
    Some(inline_comment_of_the_index_finding_as_a_warning()),
    0,
    "PATCH",
    REVIEW_COMMENT_100
)]
#[case::deleting_a_review_comment(
    Checkout::with_an_index_created_concurrently(),
    Some(inline_comment_of_the_index_finding(".")),
    0,
    "DELETE",
    REVIEW_COMMENT_100
)]
#[case::editing_the_summary_comment(
    Checkout::with_an_index_created_without_concurrently(),
    None,
    1,
    "PATCH",
    ISSUE_COMMENT_200
)]
#[case::deleting_the_summary_comment(
    Checkout::with_an_index_created_concurrently(),
    None,
    1,
    "DELETE",
    ISSUE_COMMENT_200
)]
#[case::deleting_a_second_summary_comment(
    Checkout::with_an_index_created_without_concurrently(),
    None,
    2,
    "DELETE",
    ISSUE_COMMENT_201
)]
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_or_deletion_github_keeps_answering_with_a_server_error_or_429_is_sent_four_times(
    #[case] checkout: Checkout,
    #[case] review_comment_of_an_earlier_run: Option<String>,
    #[case] summary_comments_of_earlier_runs: u64,
    #[case] http_method: &str,
    #[case] route: &str,
    #[values(500, 503, 429)] status: u16,
) {
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    if let Some(body) = review_comment_of_an_earlier_run {
        let comment = review_comment(100, INDEX_ORDERS, 1, &body);
        api.answers("GET", REVIEW_COMMENTS, 200, json!([comment]))
            .await;
    }
    let summary_comments: Vec<Value> = (200..200 + summary_comments_of_earlier_runs)
        .map(|id| issue_comment(id, &summary_comment_of_an_earlier_run()))
        .collect();
    api.answers("GET", ISSUE_COMMENTS, 200, json!(summary_comments))
        .await;
    api.refuses(http_method, route, status, "the message of the API")
        .await;

    let run = api.run_the_workflow_step(&checkout).await;

    assert_eq!(
        run.times_sent(http_method, route),
        4,
        "requests: {:?}\nstderr: {}",
        run.requests_sent(),
        run.stderr
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_that_trusts_no_root_certificate_cannot_build_its_client_and_sends_nothing() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    std::fs::write(checkout.trusted_roots(), "").expect("empty the root certificates");
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;

    let run = api.run_the_workflow_step(&checkout).await;

    run.assert_exit_code(2);
    assert!(
        run.stderr.contains("no native root CA certificates found"),
        "stderr: {}",
        run.stderr
    );
    assert_eq!(run.requests_sent(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_that_may_not_comment_gets_annotations_the_outputs_and_the_exit_code_of_the_findings()
 {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    for posting in [REVIEWS, ISSUE_COMMENTS] {
        api.refuses(
            "POST",
            posting,
            403,
            "Resource not accessible by integration",
        )
        .await;
    }

    let run = api.run_the_workflow_step(&checkout).await;

    run.assert_exit_code(1);
    assert_eq!(run.github_output, "exit-code=1\nfindings-count=1\n");
    assert_eq!(
        run.stdout,
        format!(
            "::error file={INDEX_ORDERS},line=1,endLine=1,title=pg-migration-lint PGM001::\
             {INDEX_FINDING}\n"
        )
    );
}

const RATE_LIMIT_WARNING: &str = "Warning: Posting PR comments was refused by a GitHub rate limit (HTTP 403 or 429). \
     Run the job again later; if this keeps happening, fewer runs should post to GitHub at the \
     same time.\n";

const EARLIER_COMMENTS_MAY_REMAIN: &str =
    "Comments of an earlier run may still be on the pull request.";

const NOTHING_POSTED_WARNING: &str = "Warning: no comments were posted on PR #7. Its 1 finding(s) are the [inline] and [summary] \
     lines above and annotations on this workflow run; the exit code follows --fail-on as usual. \
     Comments of an earlier run may still be on the pull request. Cause: ";

#[rstest::rstest]
#[case::a_403_that_names_a_rate_limit(403, "You have exceeded a secondary rate limit.")]
#[case::a_429_that_names_a_rate_limit(429, "You have exceeded a secondary rate limit.")]
#[case::a_429_that_names_none(429, "Too Many Requests")]
#[tokio::test(flavor = "multi_thread")]
async fn a_rate_limit_on_posting_gets_the_rate_limit_warning_annotations_the_outputs_and_the_exit_code_of_the_findings(
    #[case] status: u16,
    #[case] message: &str,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    for posting in [REVIEWS, ISSUE_COMMENTS] {
        api.refuses("POST", posting, status, message).await;
    }

    let run = api.run_the_workflow_step(&checkout).await;

    assert!(
        run.stderr
            .contains(&format!("{RATE_LIMIT_WARNING}{NOTHING_POSTED_WARNING}")),
        "stderr: {}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("permission error"),
        "stderr: {}",
        run.stderr
    );
    run.assert_exit_code(1);
    assert_eq!(run.github_output, "exit-code=1\nfindings-count=1\n");
    assert_eq!(
        run.stdout,
        format!(
            "::error file={INDEX_ORDERS},line=1,endLine=1,title=pg-migration-lint PGM001::\
             {INDEX_FINDING}\n"
        )
    );
}

#[rstest::rstest]
#[case::comments_posted(None)]
#[case::bad_credentials(Some(("GET", FILES, 401)))]
#[case::read_only_token(Some(("POST", ISSUE_COMMENTS, 403)))]
#[case::review_not_accepted(Some(("POST", REVIEWS, 422)))]
#[case::server_error(Some(("GET", PULL_REQUEST, 500)))]
#[tokio::test(flavor = "multi_thread")]
async fn the_token_is_in_no_output_of_the_run(#[case] refusal: Option<(&str, &str, u16)>) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    if let Some((http_method, route, status)) = refusal {
        api.refuses(http_method, route, status, "the message of the API")
            .await;
    }

    let run = api.run_the_workflow_step(&checkout).await;

    assert!(!run.requests.is_empty(), "stderr: {}", run.stderr);
    assert!(!run.stdout.contains(TOKEN), "stdout: {}", run.stdout);
    assert!(!run.stderr.contains(TOKEN), "stderr: {}", run.stderr);
    assert!(
        !run.github_output.contains(TOKEN),
        "GITHUB_OUTPUT: {}",
        run.github_output
    );
    let sarif = std::fs::read_to_string(checkout.repository().join("reports/findings.sarif"))
        .unwrap_or_default();
    assert!(!sarif.contains(TOKEN), "SARIF report: {sarif}");
}

#[rstest::rstest]
#[case::no_repository(
    "GITHUB_REPOSITORY",
    None,
    "Error: --repo not given and $GITHUB_REPOSITORY is not set\n"
)]
#[case::repository_without_an_owner(
    "GITHUB_REPOSITORY",
    Some("r"),
    "Error: Expected repo in 'owner/repo' form, got 'r'\n"
)]
#[case::no_token(
    "GITHUB_TOKEN",
    None,
    "Error: --github-token not given and neither $GITHUB_TOKEN nor $GH_TOKEN is set\n"
)]
#[case::no_event_payload(
    "GITHUB_EVENT_PATH",
    None,
    "Error: --pr not given and $GITHUB_EVENT_PATH is not set; cannot determine the PR number\n"
)]
#[case::api_url_without_a_scheme(
    "GITHUB_API_URL",
    Some("127.0.0.1"),
    "Error: GITHUB_API_URL '127.0.0.1' is not a valid GitHub API base URL: it must start with \
     http:// or https:// and name a host\n"
)]
#[tokio::test(flavor = "multi_thread")]
async fn a_step_with_a_missing_or_malformed_environment_value_exits_2_naming_it_before_any_request(
    #[case] variable: &str,
    #[case] value: Option<&str>,
    #[case] stderr: &str,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let mut step = checkout.github_review_step(&api);
    match value {
        Some(value) => step.env(variable, value),
        None => step.env_remove(variable),
    };

    let run = api.run(&checkout, step).await;

    run.assert_exit_code(2);
    assert_eq!(run.stderr, stderr);
    assert_eq!(run.requests_sent(), Vec::<String>::new());
    assert_eq!(run.github_output, "");
    assert_eq!(run.stdout, "");
}

#[rstest::rstest]
#[case::of_a_push(
    r#"{"ref": "refs/heads/main", "after": "1111111"}"#,
    "Error: No .pull_request.number in GITHUB_EVENT_PATH file; github-review only supports \
     pull_request-triggered events\n"
)]
#[case::that_is_not_json(
    "pull_request: 7",
    "Error: Failed to parse GITHUB_EVENT_PATH file as JSON: expected value at line 1 column 1\n"
)]
#[tokio::test(flavor = "multi_thread")]
async fn an_event_payload_without_a_pull_request_number_exits_2_before_any_request(
    #[case] event_payload: &str,
    #[case] stderr: &str,
) {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    std::fs::write(checkout.event_payload(), event_payload).expect("write event payload");
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;

    let run = api.run_the_workflow_step(&checkout).await;

    run.assert_exit_code(2);
    assert_eq!(run.stderr, stderr);
    assert_eq!(run.requests_sent(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_event_payload_file_that_does_not_exist_exits_2_naming_the_file_before_any_request() {
    let checkout = Checkout::with_an_index_created_without_concurrently();
    let api = GithubApi::of_a_pull_request_that_adds_the_index_migration().await;
    let missing = checkout.runner_files().join("no-event.json");
    let mut step = checkout.github_review_step(&api);
    step.env("GITHUB_EVENT_PATH", &missing);

    let run = api.run(&checkout, step).await;

    run.assert_exit_code(2);
    assert!(
        run.stderr.starts_with(&format!(
            "Error: Failed to read GITHUB_EVENT_PATH file '{}': ",
            missing.display()
        )),
        "stderr: {}",
        run.stderr
    );
    assert_eq!(run.requests_sent(), Vec::<String>::new());
}
