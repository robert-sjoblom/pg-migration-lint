//! Orchestration for the `pg-migration-lint github-review` subcommand.
//!
//! This is the async entry point invoked from `main.rs` inside a dedicated
//! `tokio` runtime; the rest of the binary stays synchronous.
//! - [`files`](crate::github::files): changed-files + diff-hunk computation
//!   via octocrab's Pull Requests API.
//! - [`filter`](crate::github::filter): filtering findings into
//!   inline-eligible vs. summary-only, based on
//!   [`files`](crate::github::files)'s diff hunks.
//! - [`comments`](crate::github::comments): posting/updating PR review
//!   comments and the summary comment via octocrab.
//!
//! [`run`](crate::github::run) resolves [`crate::GithubReviewArgs`]
//! (applying environment-variable fallbacks), builds the
//! [`ApiClients`](crate::github::ApiClients), fetches the PR's changed files +
//! diff hunks, lints those files in-process via the same
//! [`crate::lint_history`] pipeline the flat CLI mode uses, splits the
//! resulting findings into inline-eligible vs. summary-only via
//! [`filter::split_findings`](crate::github::filter::split_findings), and
//! reconciles the PR's comments with them via
//! [`comments::post_comments`](crate::github::comments::post_comments).

pub mod comments;
pub mod files;
pub mod filter;

use anyhow::Context;
use pg_migration_lint::config::FailOn;
use pg_migration_lint::neutralise::{on_one_line, terminal, workflow_command};
use pg_migration_lint::output::{ReportDirectory, Reporter, SarifReporter, report_written_notice};
use pg_migration_lint::{Finding, stderr_line};

use crate::GithubReviewArgs;
use pg_migration_lint::paths::RunDirectories;

/// [`GithubReviewArgs`] after applying every environment-variable fallback.
///
/// Unlike [`GithubReviewArgs`] (whose fields are `Option` because clap
/// can't apply GitHub Actions' env-var conventions on its own), every
/// field here is required: [`ResolvedGithubReviewArgs::resolve`] fails
/// with a descriptive error if a value is missing from both the CLI and
/// its fallback source.
#[derive(Clone)]
pub struct ResolvedGithubReviewArgs {
    /// Pull request number to review.
    pub pr: u64,
    /// Repository in `owner/repo` form.
    pub repo: String,
    /// GitHub token used to call the REST API, via
    /// `Octocrab::builder().personal_token(...)` in [`run`].
    pub github_token: String,
    /// Base URL of the GitHub REST API when it is not github.com's:
    /// `https://<host>/api/v3` on GitHub Enterprise Server. `None` means
    /// `https://api.github.com`.
    pub api_base_url: Option<String>,
    /// Path to configuration file, passed through unchanged (see
    /// `main.rs`'s `load_config` for resolution semantics).
    pub config: Option<std::path::PathBuf>,
    /// The exit code threshold `--fail-on` names, when it is given.
    pub fail_on: Option<FailOn>,
    /// `--comment-scope` as given; [`comments::CommentScope::of_run`]
    /// derives the scope when it is absent or blank.
    pub comment_scope: Option<String>,
}

impl std::fmt::Debug for ResolvedGithubReviewArgs {
    /// Redacts `github_token` -- this struct gets printed as a debug
    /// summary (stderr, and eventually Action logs), and a GitHub token is
    /// a secret that must never land in a log line.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedGithubReviewArgs")
            .field("pr", &self.pr)
            .field("repo", &self.repo)
            .field("github_token", &"<redacted>")
            .field("api_base_url", &self.api_base_url)
            .field("config", &self.config)
            .field("fail_on", &self.fail_on)
            .field("comment_scope", &self.comment_scope)
            .finish()
    }
}

impl ResolvedGithubReviewArgs {
    /// Resolves `args` against the process environment, applying GitHub
    /// Actions' own conventions for each value:
    /// - `--pr` falls back to `.pull_request.number` read from the JSON
    ///   file at `$GITHUB_EVENT_PATH`.
    /// - `--repo` falls back to `$GITHUB_REPOSITORY`.
    /// - `--github-token` falls back to `$GITHUB_TOKEN`, then `$GH_TOKEN`.
    /// - The API base URL is `$GITHUB_API_URL`, which the Actions runner
    ///   sets, also on GitHub Enterprise Server.
    ///
    /// # Errors
    ///
    /// Returns an error if any of the above has neither an explicit CLI
    /// value nor a usable fallback (including: `$GITHUB_EVENT_PATH` set
    /// but unreadable or not valid JSON, or lacking
    /// `.pull_request.number`), or if `--fail-on` names no threshold.
    pub fn resolve(args: &GithubReviewArgs) -> anyhow::Result<Self> {
        let fail_on = args
            .fail_on
            .as_deref()
            .map(|value| {
                FailOn::parse(value).map_err(|unknown| {
                    anyhow::anyhow!(unknown.message(crate::FOR_THE_FAIL_ON_FLAG))
                })
            })
            .transpose()?;
        let pr = resolve_pr(args.pr, std::env::var("GITHUB_EVENT_PATH").ok())?;
        let repo = resolve_repo(args.repo.clone(), std::env::var("GITHUB_REPOSITORY").ok())?;
        let github_token = resolve_token(
            args.github_token.clone(),
            std::env::var("GITHUB_TOKEN").ok(),
            std::env::var("GH_TOKEN").ok(),
        )?;

        Ok(Self {
            pr,
            repo,
            github_token,
            api_base_url: resolve_api_base_url(std::env::var("GITHUB_API_URL").ok()),
            config: args.config.clone(),
            fail_on,
            comment_scope: args.comment_scope.clone(),
        })
    }
}

/// Resolves the PR number: `explicit` if given, else reads
/// `.pull_request.number` from the JSON file at `event_path`.
fn resolve_pr(explicit: Option<u64>, event_path: Option<String>) -> anyhow::Result<u64> {
    if let Some(pr) = explicit {
        return Ok(pr);
    }

    let event_path = event_path.context(
        "--pr not given and $GITHUB_EVENT_PATH is not set; cannot determine the PR number",
    )?;
    let contents = std::fs::read_to_string(&event_path)
        .with_context(|| format!("Failed to read GITHUB_EVENT_PATH file '{event_path}'"))?;
    pr_number_from_event_json(&contents)
}

/// Parses `.pull_request.number` out of a GitHub Actions event payload.
fn pr_number_from_event_json(contents: &str) -> anyhow::Result<u64> {
    let value: serde_json::Value =
        serde_json::from_str(contents).context("Failed to parse GITHUB_EVENT_PATH file as JSON")?;

    value
        .get("pull_request")
        .and_then(|pull_request| pull_request.get("number"))
        .and_then(serde_json::Value::as_u64)
        .context(
            "No .pull_request.number in GITHUB_EVENT_PATH file; \
              github-review only supports pull_request-triggered events",
        )
}

/// Resolves the `owner/repo` string: `explicit` if given, else `env_repo`.
fn resolve_repo(explicit: Option<String>, env_repo: Option<String>) -> anyhow::Result<String> {
    explicit
        .or(env_repo)
        .context("--repo not given and $GITHUB_REPOSITORY is not set")
}

/// Resolves the GitHub token: `explicit` if given, else `github_token_env`,
/// else `gh_token_env`.
fn resolve_token(
    explicit: Option<String>,
    github_token_env: Option<String>,
    gh_token_env: Option<String>,
) -> anyhow::Result<String> {
    explicit
        .or(github_token_env)
        .or(gh_token_env)
        .context("--github-token not given and neither $GITHUB_TOKEN nor $GH_TOKEN is set")
}

/// The API base URL to give the client: `github_api_url_env`
/// (`$GITHUB_API_URL`) without surrounding whitespace or trailing slashes,
/// or `None`, meaning the client's default `https://api.github.com`, when
/// the variable is absent or empty.
fn resolve_api_base_url(github_api_url_env: Option<String>) -> Option<String> {
    github_api_url_env
        .map(|url| url.trim().trim_end_matches('/').to_string())
        .filter(|url| !url.is_empty())
}

/// Whether `url` is `http://` or `https://` followed by a host. The client
/// accepts a base URL without them and then fails on the first request, with
/// a message that does not name `GITHUB_API_URL`.
fn has_http_scheme_and_host(url: &str) -> bool {
    ["http://", "https://"].iter().any(|scheme| {
        url.strip_prefix(scheme)
            .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
    })
}

/// How often a request that is safe to repeat is sent again when GitHub
/// answers it with a server error or HTTP 429, or the connection fails. The
/// resends follow at once, without a pause.
const RESENDS_OF_A_REPEATABLE_REQUEST: usize = 3;

/// The GitHub API clients of one run. Both authenticate with the same token
/// against the same base URL and differ only in what they do with a request
/// GitHub answers with a server error.
///
/// `octocrab` fixes the retry policy when a client is built and applies it
/// to every request whatever its method, so a run that resends some requests
/// and not others needs one client for each.
#[derive(Debug)]
pub struct ApiClients {
    resending: octocrab::Octocrab,
    sending_once: octocrab::Octocrab,
}

impl ApiClients {
    /// The client for a request that leaves the pull request the same
    /// however often GitHub carries it out: a `GET`, a `PATCH` that sets a
    /// comment's body, a `DELETE`. It sends such a request up to
    /// [`RESENDS_OF_A_REPEATABLE_REQUEST`] more times.
    pub fn resending(&self) -> &octocrab::Octocrab {
        &self.resending
    }

    /// The client for a `POST` that creates a review or a comment. It sends
    /// the request once: GitHub may have created the review or comment
    /// before it answered with an error, and a resend would create it again.
    pub fn sending_once(&self) -> &octocrab::Octocrab {
        &self.sending_once
    }
}

/// Builds the GitHub API clients that authenticate with `github_token`
/// against `api_base_url`, or against github.com when it is `None`.
///
/// # Errors
///
/// Returns an error that names `GITHUB_API_URL` when `api_base_url` is not
/// an `http://` or `https://` URL with a host, and an error when a client
/// cannot be built.
fn build_api_clients(github_token: &str, api_base_url: Option<&str>) -> anyhow::Result<ApiClients> {
    use octocrab::service::middleware::retry::RetryConfig;

    let build = |retry: RetryConfig| {
        let builder = octocrab::Octocrab::builder()
            .personal_token(github_token.to_string())
            .add_retry_config(retry);
        let builder = match api_base_url {
            Some(url) => {
                let invalid =
                    || format!("GITHUB_API_URL '{url}' is not a valid GitHub API base URL");
                if !has_http_scheme_and_host(url) {
                    anyhow::bail!(
                        "{}: it must start with http:// or https:// and name a host",
                        invalid()
                    );
                }
                builder.base_uri(url).with_context(invalid)?
            }
            None => builder,
        };
        builder
            .build()
            .context("Failed to build the GitHub API client")
    };
    Ok(ApiClients {
        resending: build(RetryConfig::Simple(RESENDS_OF_A_REPEATABLE_REQUEST))?,
        sending_once: build(RetryConfig::None)?,
    })
}

/// Runs the `github-review` workflow for a single pull request: fetches
/// its changed files, lints them, and posts findings back as PR comments.
///
/// Returns the process exit code the caller should use (0 = no findings at
/// or above threshold, 1 = findings at or above threshold, 2 = tool error),
/// mirroring the flat CLI mode's exit code contract.
///
/// # Errors
///
/// Returns an error if any step fails: argument resolution, the GitHub
/// API calls, config/migration loading, or posting PR comments. A
/// permission error or a rate limit from posting is not one of them; see
/// [`post_review_and_conclude`].
pub async fn run(args: &GithubReviewArgs) -> anyhow::Result<i32> {
    let resolved = ResolvedGithubReviewArgs::resolve(args)?;
    let (owner, repo) = split_owner_repo(&resolved.repo)?;
    // A `--comment-scope` that is too long ends the run before any request.
    // The scope the run uses is worked out below, once the pull request's
    // files have shown where the repository root is.
    let directories_before_any_request = RunDirectories::from_env();
    comments::CommentScope::of_run(
        resolved.comment_scope.as_deref(),
        resolved.config.as_deref(),
        &filter::PathNormalizer::of(&directories_before_any_request),
    )?;

    let api = build_api_clients(&resolved.github_token, resolved.api_base_url.as_deref())?;

    let (changed_files, hunks) =
        files::fetch_changed_files_and_hunks(api.resending(), owner, repo, resolved.pr).await?;

    let by_files = RunDirectories::from_env_for_pull_request(&changed_files);
    if let Some(warning) = files_under_no_one_directory_warning(&by_files) {
        stderr_line!("{warning}");
    }
    let directories = by_files.directories;
    if let Some(notice) = repository_root_notice(&directories_before_any_request, &directories) {
        stderr_line!("{notice}");
    }
    let paths = filter::PathNormalizer::of(&directories);
    let run_scope = comments::CommentScope::of_run(
        resolved.comment_scope.as_deref(),
        resolved.config.as_deref(),
        &paths,
    )?;
    if let Some(warning) = &run_scope.warning {
        stderr_line!("{warning}");
    }
    let comment_scope = run_scope.scope;

    // Needed as `create_review`'s `commit_id` when posting inline comments.
    let pull_request = api
        .resending()
        .pulls(owner, repo)
        .get(resolved.pr)
        .await
        .with_context(|| format!("Failed to fetch PR #{} for {owner}/{repo}", resolved.pr))?;
    let commit_sha = pull_request.head.sha.clone();

    // Same lint pipeline the flat CLI mode uses, restricted to the PR's
    // changed files instead of a `--changed-files` CLI value.
    let config = crate::load_config(&resolved.config)?;
    let report_directory = config.report_directory();
    report_directory
        .check(&[SarifReporter::new().filename()])
        .map_err(|error| crate::report_failure(error, "Failed to check the report directory"))?;
    let history = crate::load_migrations(&config)?;
    let changed = pg_migration_lint::changed_files::ChangedFiles::of_pull_request(
        &changed_files,
        &directories,
    );
    let run =
        crate::lint_history_reporting_on_stderr(history, &config, &directories, Some(&changed));
    let (mut all_findings, unmatched_files) = (run.findings, run.unmatched_changed_files);
    #[allow(
        clippy::disallowed_methods,
        reason = "only workflow commands are written here: their path, title and message go through neutralise::workflow_command, and the rest is fixed text and line numbers"
    )]
    let mut annotations = std::io::stdout();
    #[allow(
        clippy::disallowed_methods,
        reason = "post_review_and_conclude writes the finding lines and the cannot-post warning through neutralise::terminal; its four status lines hold fixed text, the pull request number and counts only"
    )]
    let mut log = std::io::stderr();
    write_unmatched_file_annotations(&unmatched_files, &mut annotations);

    // Must route findings against `hunks` before `crate::normalize_report_paths`
    // runs below -- `hunks`' keys are never stripped.
    let (inline, summary) = filter::split_findings(&all_findings, &hunks, &paths);
    let severity_counts = filter::count_by_severity(&all_findings);
    let rule_ids = filter::unique_rule_ids(&all_findings);

    // `strip_prefix` is applied now, for report display, since routing is
    // already decided.
    crate::normalize_report_paths(&mut all_findings, &config, &directories);
    write_sarif_report(&all_findings, &report_directory)?;

    stderr_line!(
        "github-review: PR #{} ({owner}/{repo}), comment scope '{}' -- {} changed file(s), \
          {} finding(s) ({} inline-eligible, {} summary-only); severities: {} error, \
          {} warning, {} note; rules: [{}]",
        resolved.pr,
        comment_scope.name(),
        changed_files.len(),
        all_findings.len(),
        inline.len(),
        summary.len(),
        severity_counts.error,
        severity_counts.warning,
        severity_counts.note,
        rule_ids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
    );

    let fail_on = match resolved.fail_on {
        Some(fail_on) => fail_on,
        None => config.cli.fail_on_threshold()?,
    };
    post_review_and_conclude(
        &api,
        comments::PullRequestRef {
            owner,
            repo,
            number: resolved.pr,
            scope: &comment_scope,
        },
        &commit_sha,
        &RoutedFindings {
            all: &all_findings,
            inline: &inline,
            summary: &summary,
            severity_counts,
            rule_ids: &rule_ids,
        },
        fail_on,
        &mut ReviewStreams {
            log: &mut log,
            annotations: &mut annotations,
        },
        write_outputs,
    )
    .await
}

/// A pull request's findings as [`run`] routed them, for
/// [`post_review_and_conclude`].
struct RoutedFindings<'a> {
    /// Every finding: what the exit code and `findings-count` are computed
    /// from.
    all: &'a [pg_migration_lint::Finding],
    /// The findings to post as inline review comments.
    inline: &'a [filter::InlineEntry],
    /// The findings to list in the summary comment.
    summary: &'a [filter::SummaryEntry],
    /// The summary comment's severity table.
    severity_counts: filter::SeverityCounts,
    /// The rules the summary comment explains.
    rule_ids: &'a [pg_migration_lint::RuleId],
}

/// Where [`post_review_and_conclude`] writes: [`run`] passes the process's
/// own streams, tests pass buffers.
struct ReviewStreams<'a> {
    /// The Action log (stderr).
    log: &'a mut dyn std::io::Write,
    /// Workflow commands, which the Actions runner reads from stdout.
    annotations: &'a mut dyn std::io::Write,
}

/// The last part of [`run`]: logs every finding, posts the pull request's
/// comments, then writes the outputs through `write_outputs` and returns
/// the exit code `fail_on` gives the findings.
///
/// A permission error (HTTP 403) from posting does not end the run, since
/// the read-only token of a fork's pull request causes one, and neither
/// does a rate limit (HTTP 429, or a 403 that names one). The log
/// then gets a warning, which says that comments of an earlier run may
/// still be on the pull request, each finding becomes a workflow annotation, which
/// needs no write access, and the outputs and exit code are the ones a
/// successful post gives.
///
/// # Errors
///
/// Returns an error if posting fails for any other reason, or if
/// `write_outputs` fails.
async fn post_review_and_conclude(
    api: &ApiClients,
    pr: comments::PullRequestRef<'_>,
    commit_sha: &str,
    findings: &RoutedFindings<'_>,
    fail_on: FailOn,
    streams: &mut ReviewStreams<'_>,
    write_outputs: impl FnOnce(i32, usize) -> anyhow::Result<()>,
) -> anyhow::Result<i32> {
    for line in routing_log_lines(findings.inline, findings.summary) {
        let _ = writeln!(streams.log, "{}", terminal::line(&line));
    }

    let posted = comments::post_comments(
        api,
        pr,
        commit_sha,
        findings.inline,
        findings.summary,
        findings.severity_counts,
        findings.rule_ids,
    )
    .await;
    match posted {
        Ok(posted) if findings.all.is_empty() && posted.is_unchanged() => {
            let _ = writeln!(
                streams.log,
                "github-review: PR #{} is clean -- no comments posted",
                pr.number
            );
        }
        Ok(posted) if findings.all.is_empty() => {
            let _ = writeln!(
                streams.log,
                "github-review: PR #{} is clean -- {posted}",
                pr.number
            );
        }
        Ok(posted) if !posted.is_complete() => {
            let _ = writeln!(
                streams.log,
                "github-review: PR #{} comments are incomplete, see the warnings above -- {posted}",
                pr.number
            );
        }
        Ok(posted) => {
            let _ = writeln!(
                streams.log,
                "github-review: PR #{} comments are up to date -- {posted}",
                pr.number
            );
        }
        Err(failure)
            if is_permission_error(&failure.error) || is_rate_limit_error(&failure.error) =>
        {
            let written = failure.written_before;
            let what_was_posted = if failure.wrote_nothing() {
                format!("no comments were posted on PR #{}", pr.number)
            } else {
                format!(
                    "posting comments on PR #{} stopped part-way: {} inline comment(s) were \
                     posted, {} updated and {} removed before it",
                    pr.number,
                    written.inline_posted,
                    written.inline_updated,
                    written.inline_removed,
                )
            };
            let warning = format!(
                "Warning: {}.\n\
                 Warning: {what_was_posted}. Its {} finding(s) are the \
                 [inline] and [summary] lines above and annotations on this workflow run; \
                 the exit code follows --fail-on as usual. Comments of an earlier run may \
                 still be on the pull request. Cause: {}",
                if is_rate_limit_error(&failure.error) {
                    RATE_LIMIT_ERROR_HINT
                } else {
                    PERMISSION_ERROR_HINT
                },
                findings.all.len(),
                single_line(&format!("{:#}", failure.error)),
            );
            let _ = writeln!(streams.log, "{}", terminal::lines(&warning));
            for annotation in workflow_annotations(findings.inline, findings.summary) {
                let _ = writeln!(streams.annotations, "{annotation}");
            }
        }
        Err(failure) => return Err(failure.error.context("Failed to post PR comments")),
    }

    let exit_code = i32::from(fail_on.is_reached_by(findings.all));

    write_outputs(exit_code, findings.all.len())?;

    Ok(exit_code)
}

/// The stderr line for a run whose repository root is where the pull
/// request's files are and not where `.git` or `$GITHUB_WORKSPACE` put it,
/// since the default comment scope and the paths of the comments follow the
/// root.
fn repository_root_notice(marked: &RunDirectories, by_files: &RunDirectories) -> Option<String> {
    let root = by_files.repository_root()?;
    let marked_root = marked.repository_root()?;
    (root != marked_root).then(|| {
        format!(
            "pg-migration-lint: the repository root is '{}', which holds every file of the \
             pull request; '{}', which .git or GITHUB_WORKSPACE names, does not",
            on_one_line(&root.display().to_string()),
            on_one_line(&marked_root.display().to_string()),
        )
    })
}

/// The warning for a pull request whose files say nothing certain about the
/// repository root, where no `.git` does either
/// ([`RunDirectories::from_env_for_pull_request`]).
fn files_under_no_one_directory_warning(
    by_files: &pg_migration_lint::paths::PullRequestDirectories,
) -> Option<String> {
    let highest = by_files
        .highest_directory_with_some_of_the_files
        .as_deref()?;
    let root = match by_files.directories.repository_root() {
        Some(root) => format!(
            "It is taken to be '{}'.",
            on_one_line(&root.display().to_string())
        ),
        None => "No repository root is known.".to_string(),
    };
    Some(format!(
        "Warning: the files of the pull request do not show where the repository root is. \
         '{}' is the highest directory that holds one of them and it does not hold them all. \
         {root} A file of the pull request that is not at its path from the repository root is \
         not linted.",
        on_one_line(&highest.display().to_string()),
    ))
}

/// One GitHub workflow command per finding that annotates its lines on the
/// workflow run, at the level its SARIF level maps to.
///
/// `file` is the entry's own `path`, the one its comment names the file by.
fn workflow_annotations(
    inline: &[filter::InlineEntry],
    summary: &[filter::SummaryEntry],
) -> Vec<String> {
    let inline_annotations = inline
        .iter()
        .map(|entry| workflow_annotation(&entry.path, &entry.finding));
    let summary_annotations = summary
        .iter()
        .map(|entry| workflow_annotation(&entry.path, &entry.finding));
    inline_annotations.chain(summary_annotations).collect()
}

/// The annotation of one finding. Its message is one line, as everywhere
/// else: a line break in it, which only a name from a migration can bring,
/// is written `\n`. Encoded as `%0A` the runner would show it as a line
/// break, and the next line of the annotation would start with text of the
/// migration.
fn workflow_annotation(path: &str, finding: &pg_migration_lint::Finding) -> String {
    let command = match pg_migration_lint::output::sarif_level(&finding.severity) {
        "note" => "notice",
        level => level,
    };
    let other_lines =
        pg_migration_lint::output::also_at_lines(finding.start_line, &finding.additional_locations)
            .map(|also_at| format!(" {also_at}"))
            .unwrap_or_default();
    format!(
        "::{command} file={},line={},endLine={},title={}::{}",
        workflow_command::property(path),
        finding.start_line,
        finding.end_line,
        workflow_command::property(&format!("pg-migration-lint {}", finding.rule_id)),
        workflow_command::message(&on_one_line(&format!(
            "{}{other_lines}",
            finding.message.as_str()
        ))),
    )
}

/// The most annotations one run makes of changed files that were not linted.
///
/// The Actions runner keeps the first 10 annotations of each level that a
/// step prints and drops the rest. These are printed first, at the level
/// `warning`, so at least 10 - 4 = 6 remain for the findings a run annotates
/// when it cannot post comments, also if the 10 were counted over all levels.
const MAX_UNMATCHED_FILE_ANNOTATIONS: usize = 4;

/// Writes [`unmatched_file_annotations`] to `annotations`, one per line.
fn write_unmatched_file_annotations(
    unmatched_files: &[pg_migration_lint::changed_files::UnmatchedChangedFile],
    annotations: &mut dyn std::io::Write,
) {
    for annotation in unmatched_file_annotations(unmatched_files) {
        let _ = writeln!(annotations, "{annotation}");
    }
}

/// One `warning` workflow command per changed file that looks like a
/// migration and was not linted, so that the pull request shows what
/// otherwise is only a line of the job log. There are never more than
/// [`MAX_UNMATCHED_FILE_ANNOTATIONS`]: with more files than that, the last
/// one counts the files that got none and points to the log, which has the
/// warning of every file.
///
/// A control character in the file's path is written as in the message
/// (`\u{1b}`), but for the carriage return and line feed, which
/// [`workflow_command`] percent-encodes.
fn unmatched_file_annotations(
    unmatched_files: &[pg_migration_lint::changed_files::UnmatchedChangedFile],
) -> Vec<String> {
    const TITLE: &str = "pg-migration-lint: file not linted";
    let title = workflow_command::property(TITLE);
    let annotated = if unmatched_files.len() > MAX_UNMATCHED_FILE_ANNOTATIONS {
        MAX_UNMATCHED_FILE_ANNOTATIONS - 1
    } else {
        unmatched_files.len()
    };
    let (annotated, others) = unmatched_files.split_at(annotated);

    let of_each_file = annotated.iter().map(|unmatched| {
        format!(
            "::warning file={},title={title}::{}",
            workflow_command::property(&github_path(unmatched.file())),
            workflow_command::message(unmatched.message()),
        )
    });
    let of_the_others = (!others.is_empty()).then(|| {
        format!(
            "::warning title={title}::{} more changed files look like migrations and were \
             not linted. The job log names them, or the first 5 of those that are at no path \
             the linter looked at",
            others.len()
        )
    });
    of_each_file.chain(of_the_others).collect()
}

/// Writes the SARIF report to `[output] dir`, the `report_directory`, for consumers that upload it
/// to GitHub Code Scanning, and names the file on stderr. It is written on
/// every run: `[output] formats` applies to the plain lint run only, and the
/// findings of this one go to the pull request, not to stdout.
fn write_sarif_report(
    findings: &[Finding],
    report_directory: &ReportDirectory,
) -> anyhow::Result<()> {
    let written = SarifReporter::new()
        .emit(findings, report_directory)
        .map_err(|error| crate::report_failure(error, "Failed to write SARIF report"))?;
    if let Some(path) = written {
        stderr_line!("{}", report_written_notice(&path));
    }
    Ok(())
}

/// Writes this action's public `exit-code` and `findings-count` outputs to
/// the file at `$GITHUB_OUTPUT`, in the `key=value` line format the GitHub
/// Actions runner expects.
///
/// Resolves the path from the process environment and delegates to
/// [`write_outputs_to`], which takes the path as a plain parameter so tests
/// can point it at a tempfile instead of mutating `$GITHUB_OUTPUT` itself
/// (the same explicit-parameter-over-env-read split [`resolve_pr`],
/// [`resolve_repo`], and [`resolve_token`] already use).
///
/// # Errors
///
/// Returns an error if `$GITHUB_OUTPUT` is not set. A real Actions run
/// always sets it; this is a hard error rather than a silent no-op, since
/// silently dropping the action's declared outputs would be a confusing
/// footgun.
fn write_outputs(exit_code: i32, findings_count: usize) -> anyhow::Result<()> {
    let path = std::env::var("GITHUB_OUTPUT")
        .context("GITHUB_OUTPUT is required (normally set by the GitHub Actions runner)")?;
    write_outputs_to(std::path::Path::new(&path), exit_code, findings_count)
}

/// Appends `exit-code` and `findings-count` lines to the `$GITHUB_OUTPUT`
/// file at `path`, in the `key=value` format documented at
/// <https://docs.github.com/en/actions/using-workflows/workflow-commands-for-github-actions#setting-an-output-parameter>.
///
/// Opens `path` in append mode (creating it if missing) rather than
/// truncating, matching GitHub's own documented convention
/// (`echo "name=value" >> "$GITHUB_OUTPUT"`) -- this never destroys
/// anything this step may already have written to its own output file
/// before this call.
///
/// # Errors
///
/// Returns an error if `path` can't be opened for appending or written to.
fn write_outputs_to(
    path: &std::path::Path,
    exit_code: i32,
    findings_count: usize,
) -> anyhow::Result<()> {
    use std::io::Write as _;

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("Failed to open GITHUB_OUTPUT file '{}'", path.display()))?;

    write!(
        file,
        "exit-code={exit_code}\nfindings-count={findings_count}\n"
    )
    .with_context(|| format!("Failed to write to GITHUB_OUTPUT file '{}'", path.display()))?;

    Ok(())
}

/// Each finding's routing decision for the Action log: one line per
/// finding, inline findings first, tagged `inline` or `summary:<reason>`,
/// with the finding's severity and message, so the log alone says what to
/// fix when a comment could not be posted.
///
/// These are diagnostic lines, independent of [`comments::post_comments`]
/// turning the same `inline`/`summary` slices into review and summary
/// comments.
fn routing_log_lines(
    inline: &[filter::InlineEntry],
    summary: &[filter::SummaryEntry],
) -> Vec<String> {
    let inline_lines = inline
        .iter()
        .map(|entry| routing_log_line("inline", &entry.path, &entry.finding));
    let summary_lines = summary.iter().map(|entry| {
        routing_log_line(
            &format!("summary:{:?}", entry.reason),
            &entry.path,
            &entry.finding,
        )
    });
    inline_lines.chain(summary_lines).collect()
}

fn routing_log_line(route: &str, path: &str, finding: &pg_migration_lint::Finding) -> String {
    let other_lines =
        pg_migration_lint::output::also_at_lines(finding.start_line, &finding.additional_locations)
            .map(|also_at| format!(" {also_at}"))
            .unwrap_or_default();
    format!(
        "  [{route}] {} {} {path}:{}-{} -- {}{other_lines}",
        finding.severity,
        finding.rule_id,
        finding.start_line,
        finding.end_line,
        single_line(finding.message.as_str()),
    )
}

/// Collapses every run of whitespace in `text`, line breaks included, into
/// one space, for text that has to stay on one line of a log or of markdown.
pub fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Renders `path` the way GitHub's own API always does: forward slashes,
/// never backslashes. Shared by [`filter`] and [`comments`] so the two
/// can't disagree about how a path is spelled.
pub fn github_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Reports whether `error`'s cause chain contains a GitHub API error with
/// HTTP status 403 -- the shape a comment-posting call takes when the
/// token it was given lacks write access to the pull request.
///
/// The most common cause is a fork pull request: under the `pull_request`
/// trigger GitHub gives a run from a fork a read-only `GITHUB_TOKEN`,
/// whatever the workflow's `permissions:` block asks for, unless a private
/// repository is set to send write tokens to such runs. A pull request of
/// the same repository whose workflow does not grant `pull-requests: write`
/// and a token with too narrow a scope are answered the same way. [`post_review_and_conclude`] uses this to carry on without
/// comments instead of failing the run.
fn is_permission_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<octocrab::Error>(),
            Some(octocrab::Error::GitHub { source, .. }) if source.status_code.as_u16() == 403
        )
    })
}

/// Reports whether `error`'s cause chain contains a GitHub API error that a
/// rate limit caused: one with HTTP status 429, whatever its message, or one
/// with status 403 whose message names a rate limit. GitHub answers a
/// primary or secondary rate limit with either status, and such a 403 has
/// nothing to do with the token's permissions.
fn is_rate_limit_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<octocrab::Error>(),
            Some(octocrab::Error::GitHub { source, .. })
                if source.status_code.as_u16() == 429
                    || (source.status_code.as_u16() == 403
                        && source.message.to_lowercase().contains("rate limit"))
        )
    })
}

/// The message [`post_review_and_conclude`] logs for a failure of comment
/// posting that [`is_rate_limit_error`] recognises.
const RATE_LIMIT_ERROR_HINT: &str = "Posting PR comments was refused by a GitHub rate limit (HTTP 403 or 429). \
      Run the job again later; if this keeps happening, fewer runs should post to GitHub \
      at the same time";

/// The actionable message [`post_review_and_conclude`] logs for any other
/// 403 from comment posting.
///
/// It names `pull_request_target` only to say not to use it: linting a
/// pull request's checkout under that trigger gives a process steered by
/// the pull request's files the base repository's token and secrets.
const PERMISSION_ERROR_HINT: &str = "Posting PR comments failed with a permission error (HTTP 403). \
      For a pull request from a fork this is expected: under the pull_request \
      trigger GitHub gives such a run a read-only GITHUB_TOKEN, whatever the workflow's \
      'permissions:' block asks for, and the findings are still reported in the \
      job log and, up to GitHub's limit, as annotations. \
      Do not switch the workflow to pull_request_target to get comments: that hands \
      a run steered by the pull request's files the base repository's token and secrets. \
      See https://robert-sjoblom.github.io/pg-migration-lint/github-actions#pull-requests-from-forks \
      for what to do instead. \
      For any other pull request, check that the workflow grants \
      'permissions: pull-requests: write'";

/// Splits an `owner/repo` string (as used by [`ResolvedGithubReviewArgs::repo`])
/// into its two halves.
///
/// # Errors
///
/// Returns an error if `repo` doesn't contain exactly one `/`, or either
/// half would be empty.
fn split_owner_repo(repo: &str) -> anyhow::Result<(&str, &str)> {
    match repo.split_once('/') {
        Some((owner, name)) if !owner.is_empty() && !name.is_empty() && !name.contains('/') => {
            Ok((owner, name))
        }
        _ => anyhow::bail!("Expected repo in 'owner/repo' form, got '{repo}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_pr_prefers_explicit_value_over_event_path() {
        let result = resolve_pr(Some(42), None);
        assert_eq!(result.unwrap(), 42);
    }

    #[test]
    fn resolve_pr_falls_back_to_event_path_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), r#"{"pull_request": {"number": 7}}"#).unwrap();

        let result = resolve_pr(None, Some(file.path().to_string_lossy().into_owned()));

        assert_eq!(result.unwrap(), 7);
    }

    #[test]
    fn resolve_pr_errors_when_event_path_env_is_unset() {
        let result = resolve_pr(None, None);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("GITHUB_EVENT_PATH")
        );
    }

    #[test]
    fn resolve_pr_errors_when_event_path_file_is_missing() {
        let result = resolve_pr(None, Some("/nonexistent/event.json".to_string()));
        assert!(result.is_err());
    }

    #[test]
    fn pr_number_from_event_json_extracts_nested_number() {
        let result = pr_number_from_event_json(r#"{"pull_request": {"number": 123}}"#);
        assert_eq!(result.unwrap(), 123);
    }

    #[test]
    fn pr_number_from_event_json_errors_when_field_missing() {
        let result = pr_number_from_event_json(r#"{"action": "opened"}"#);
        assert!(result.is_err());
    }

    #[test]
    fn pr_number_from_event_json_errors_on_invalid_json() {
        let result = pr_number_from_event_json("not json");
        assert!(result.is_err());
    }

    #[test]
    fn resolve_repo_prefers_explicit_value_over_env() {
        let result = resolve_repo(
            Some("explicit/repo".to_string()),
            Some("env/repo".to_string()),
        );
        assert_eq!(result.unwrap(), "explicit/repo");
    }

    #[test]
    fn resolve_repo_falls_back_to_env() {
        let result = resolve_repo(None, Some("env/repo".to_string()));
        assert_eq!(result.unwrap(), "env/repo");
    }

    #[test]
    fn resolve_repo_errors_when_neither_source_is_set() {
        let result = resolve_repo(None, None);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("GITHUB_REPOSITORY")
        );
    }

    #[test]
    fn api_base_url_is_github_api_url() {
        assert_eq!(
            resolve_api_base_url(Some("https://ghes.example.com/api/v3".to_string())),
            Some("https://ghes.example.com/api/v3".to_string())
        );
    }

    #[test]
    fn api_base_url_drops_trailing_slashes_and_whitespace() {
        assert_eq!(
            resolve_api_base_url(Some(" https://ghes.example.com/api/v3/ \n".to_string())),
            Some("https://ghes.example.com/api/v3".to_string())
        );
    }

    #[test]
    fn api_base_url_is_the_client_default_when_the_variable_is_absent_or_empty() {
        assert_eq!(resolve_api_base_url(None), None);
        assert_eq!(resolve_api_base_url(Some(String::new())), None);
        assert_eq!(resolve_api_base_url(Some("  ".to_string())), None);
    }

    #[test]
    fn an_invalid_api_base_url_is_an_error_that_names_the_variable() {
        let error = build_api_clients("token", Some("https://bad host/api"))
            .expect_err("a URL with a space is invalid");

        assert!(
            format!("{error:#}").contains("GITHUB_API_URL 'https://bad host/api'"),
            "{error:#}"
        );
    }

    #[test]
    fn an_api_base_url_without_a_scheme_or_host_is_an_error_that_names_the_variable() {
        for url in ["ghes.example.com", "127.0.0.1:8080", "/api/v3", "https://"] {
            let error = build_api_clients("token", Some(url))
                .expect_err("a URL without a scheme or a host is invalid");

            assert!(
                format!("{error:#}").contains(&format!("GITHUB_API_URL '{url}'")),
                "{url}: {error:#}"
            );
        }
    }

    #[test]
    fn resolve_token_prefers_explicit_value() {
        let result = resolve_token(
            Some("explicit-token".to_string()),
            Some("github-token".to_string()),
            Some("gh-token".to_string()),
        );
        assert_eq!(result.unwrap(), "explicit-token");
    }

    #[test]
    fn resolve_token_falls_back_to_github_token_env_before_gh_token() {
        let result = resolve_token(
            None,
            Some("github-token".to_string()),
            Some("gh-token".to_string()),
        );
        assert_eq!(result.unwrap(), "github-token");
    }

    #[test]
    fn resolve_token_falls_back_to_gh_token_when_github_token_unset() {
        let result = resolve_token(None, None, Some("gh-token".to_string()));
        assert_eq!(result.unwrap(), "gh-token");
    }

    #[test]
    fn resolve_token_errors_when_no_source_is_set() {
        let result = resolve_token(None, None, None);
        assert!(result.is_err());
    }

    #[test]
    fn resolved_debug_output_redacts_github_token() {
        let resolved = ResolvedGithubReviewArgs {
            pr: 1,
            repo: "owner/repo".to_string(),
            github_token: "super-secret-token".to_string(),
            api_base_url: None,
            config: None,
            fail_on: None,
            comment_scope: None,
        };

        let debug_output = format!("{resolved:?}");

        assert!(!debug_output.contains("super-secret-token"));
        assert!(debug_output.contains("<redacted>"));
    }

    #[test]
    fn split_owner_repo_splits_on_the_slash() {
        let result = split_owner_repo("octocat/hello-world");
        assert_eq!(result.unwrap(), ("octocat", "hello-world"));
    }

    #[test]
    fn split_owner_repo_errors_when_there_is_no_slash() {
        let result = split_owner_repo("no-slash-here");
        assert!(result.is_err());
    }

    #[test]
    fn split_owner_repo_errors_on_empty_owner() {
        let result = split_owner_repo("/repo");
        assert!(result.is_err());
    }

    #[test]
    fn split_owner_repo_errors_on_empty_repo_name() {
        let result = split_owner_repo("owner/");
        assert!(result.is_err());
    }

    #[test]
    fn split_owner_repo_errors_when_there_is_more_than_one_slash() {
        let result = split_owner_repo("owner/repo/extra");
        assert!(result.is_err());
    }

    #[test]
    fn write_outputs_to_appends_exit_code_and_findings_count_lines() {
        let file = tempfile::NamedTempFile::new().unwrap();

        write_outputs_to(file.path(), 1, 42).unwrap();

        let contents = std::fs::read_to_string(file.path()).unwrap();
        assert_eq!(contents, "exit-code=1\nfindings-count=42\n");
    }

    #[test]
    fn write_outputs_to_appends_rather_than_truncates_existing_content() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "some-other-output=already-here\n").unwrap();

        write_outputs_to(file.path(), 0, 0).unwrap();

        let contents = std::fs::read_to_string(file.path()).unwrap();
        assert_eq!(
            contents,
            "some-other-output=already-here\nexit-code=0\nfindings-count=0\n"
        );
    }

    fn routed_finding(message: &str) -> pg_migration_lint::Finding {
        pg_migration_lint::Finding::new(
            pg_migration_lint::RuleId::Pgm001,
            pg_migration_lint::Severity::Critical,
            pg_migration_lint::message::finding_message!("{message}", message),
            std::path::Path::new("db/a.sql"),
            &pg_migration_lint::parser::SourceSpan::at(3, 4),
        )
    }

    #[test]
    fn routing_log_lines_carry_each_finding_message() {
        let inline = [filter::InlineEntry {
            finding: routed_finding("CREATE INDEX on existing table 'orders'"),
            path: "db/a.sql".to_string(),
            anchor_line: 3,
        }];
        let summary = [summary_entry_for(
            routed_finding("DROP TABLE 'orders'"),
            filter::SummaryReason::OutsideDiff,
        )];

        assert_eq!(
            routing_log_lines(&inline, &summary),
            [
                "  [inline] CRITICAL PGM001 db/a.sql:3-4 -- CREATE INDEX on existing table 'orders'",
                "  [summary:OutsideDiff] CRITICAL PGM001 db/a.sql:3-4 -- DROP TABLE 'orders'",
            ]
        );
    }

    #[test]
    fn routing_log_line_of_a_multi_line_message_stays_on_one_line() {
        let summary = [summary_entry_for(
            routed_finding("first line\r\n  second line\nthird"),
            filter::SummaryReason::PatchTooLarge,
        )];

        assert_eq!(
            routing_log_lines(&[], &summary),
            [
                "  [summary:PatchTooLarge] CRITICAL PGM001 db/a.sql:3-4 -- first line second line third"
            ]
        );
    }

    #[test]
    fn routing_log_line_of_a_grouped_finding_names_its_other_lines() {
        let findings = [3, 8, 13]
            .into_iter()
            .map(|line| {
                pg_migration_lint::Finding::new(
                    pg_migration_lint::RuleId::Pgm401,
                    pg_migration_lint::Severity::Minor,
                    pg_migration_lint::message::finding_message!("DROP TABLE without IF EXISTS"),
                    std::path::Path::new("a.sql"),
                    &pg_migration_lint::parser::SourceSpan::at(line, line),
                )
            })
            .collect();
        let grouped = pg_migration_lint::rules::group_repeated_findings(findings, 3).remove(0);
        let summary = [summary_entry_for(
            grouped,
            filter::SummaryReason::OutsideDiff,
        )];

        assert_eq!(
            routing_log_lines(&[], &summary),
            [
                "  [summary:OutsideDiff] MINOR PGM401 a.sql:3-3 -- DROP TABLE without IF EXISTS \
              Also at lines 8, 13."
            ]
        );
    }

    #[test]
    fn workflow_command_message_escapes_percent_and_line_breaks_only() {
        assert_eq!(
            workflow_command::message("50% of rows: a, b\r\nnext"),
            "50%25 of rows: a, b%0D%0Anext"
        );
    }

    #[test]
    fn workflow_command_property_also_escapes_colons_and_commas() {
        assert_eq!(
            workflow_command::property("db/a,b:c%.sql\n"),
            "db/a%2Cb%3Ac%25.sql%0A"
        );
    }

    fn unmatched_sql_files(
        names: &[&str],
    ) -> Vec<pg_migration_lint::changed_files::UnmatchedChangedFile> {
        let repo = tempfile::tempdir().expect("tempdir");
        let migrations_dir = repo.path().join("db/migrations");
        std::fs::create_dir_all(&migrations_dir).expect("mkdir");
        let mut config = pg_migration_lint::Config::default();
        config.migrations.paths = vec![migrations_dir];
        let directories = RunDirectories::new(repo.path(), Some(repo.path()));
        let entries: Vec<std::path::PathBuf> = names
            .iter()
            .map(|name| std::path::Path::new("db/migrations").join(name))
            .collect();
        let changed_files =
            pg_migration_lint::changed_files::ChangedFiles::of_pull_request(&entries, &directories);

        let unmatched = pg_migration_lint::pipeline::lint_history(
            pg_migration_lint::input::MigrationHistory { units: Vec::new() },
            &config,
            &directories,
            Some(&changed_files),
            &mut |_| {},
        )
        .unmatched_changed_files;

        assert_eq!(
            unmatched.len(),
            names.len(),
            "each is an .sql file under the migrations path: {unmatched:?}"
        );
        unmatched
    }

    fn written_unmatched_file_annotations(names: &[&str]) -> Vec<String> {
        let mut annotations = Vec::new();
        write_unmatched_file_annotations(&unmatched_sql_files(names), &mut annotations);
        String::from_utf8(annotations)
            .expect("annotations are UTF-8")
            .lines()
            .map(|line| {
                line.rsplit("db/migrations/")
                    .next()
                    .unwrap_or(line)
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn an_unmatched_file_annotation_names_the_file_and_carries_the_warning() {
        let unmatched = unmatched_sql_files(&["V2__typo.sql"]);

        assert_eq!(
            unmatched_file_annotations(&unmatched),
            [
                "::warning file=db/migrations/V2__typo.sql,title=pg-migration-lint%3A file not \
                 linted::changed file 'db/migrations/V2__typo.sql' is under migrations.paths but is not a loaded migration, so it was \
                 not linted. Check the spelling and letter case of its path; only .sql files \
                 directly in a migrations.paths directory are loaded. A deleted file needs no \
                 linting."
            ]
        );
    }

    #[rstest::rstest]
    #[case::line_break_then_a_command(
        "V2\n::error::made up.sql",
        "/V2%0A%3A%3Aerror%3A%3Amade up.sql,title=",
        "/V2\\n::error::made up.sql' is"
    )]
    #[case::carriage_return(
        "V2\r::stop-commands::x.sql",
        "/V2%0D%3A%3Astop-commands%3A%3Ax.sql,title=",
        "/V2\\r::stop-commands::x.sql' is"
    )]
    #[case::property_separators(
        "V2,line=1,title=x::y.sql",
        "/V2%2Cline=1%2Ctitle=x%3A%3Ay.sql,title=pg-migration-lint%3A file not linted::",
        "/V2,line=1,title=x::y.sql' is"
    )]
    #[case::already_percent_encoded_line_break(
        "V2%0A::error::made up.sql",
        "/V2%250A%3A%3Aerror%3A%3Amade up.sql,title=",
        "/V2%250A::error::made up.sql' is"
    )]
    fn an_unmatched_file_annotation_of_a_hostile_file_name_is_one_escaped_command(
        #[case] name: &str,
        #[case] escaped_property: &str,
        #[case] escaped_in_message: &str,
    ) {
        let unmatched = unmatched_sql_files(&[name]);
        let mut written = Vec::new();

        write_unmatched_file_annotations(&unmatched, &mut written);

        let written = String::from_utf8(written).expect("annotations are UTF-8");
        assert_eq!(written.lines().count(), 1, "{written}");
        assert!(written.starts_with("::warning file="), "{written}");
        assert!(written.contains(escaped_property), "{written}");
        assert!(written.contains(escaped_in_message), "{written}");
        let properties = written
            .trim_start_matches("::warning ")
            .split("::")
            .next()
            .expect("properties");
        assert_eq!(
            properties
                .split(',')
                .map(|property| property.split('=').next())
                .collect::<Vec<_>>(),
            [Some("file"), Some("title")],
            "{written}"
        );
    }

    #[rstest::rstest]
    #[case::escape("V2\u{1b}[2K.sql", "db/migrations/V2\\u{1b}[2K.sql")]
    #[case::nul("V2\0.sql", "db/migrations/V2\\u{0}.sql")]
    #[case::delete("V2\u{7f}.sql", "db/migrations/V2\\u{7f}.sql")]
    #[case::next_line("V2\u{85}.sql", "db/migrations/V2\\u{85}.sql")]
    #[case::line_separator("V2\u{2028}.sql", "db/migrations/V2\\u{2028}.sql")]
    #[case::paragraph_separator("V2\u{2029}.sql", "db/migrations/V2\\u{2029}.sql")]
    fn an_unmatched_file_annotation_escapes_control_characters_in_its_path_as_in_its_message(
        #[case] name: &str,
        #[case] escaped_path: &str,
    ) {
        let annotations = unmatched_file_annotations(&unmatched_sql_files(&[name]));

        assert_eq!(annotations.len(), 1);
        assert!(
            annotations[0].starts_with(&format!(
                "::warning file={escaped_path},title=pg-migration-lint%3A file not \
                 linted::changed file '{escaped_path}' is under migrations.paths"
            )),
            "{:?}",
            annotations[0]
        );
    }

    #[test]
    fn as_many_unmatched_files_as_the_cap_each_get_an_annotation() {
        let annotations = written_unmatched_file_annotations(&["a.sql", "b.sql", "c.sql", "d.sql"]);

        assert_eq!(annotations.len(), MAX_UNMATCHED_FILE_ANNOTATIONS);
        assert!(
            annotations
                .iter()
                .all(|line| !line.contains("more changed files"))
        );
    }

    #[test]
    fn unmatched_files_beyond_the_cap_are_counted_in_one_last_annotation() {
        let annotations = written_unmatched_file_annotations(&[
            "a.sql", "b.sql", "c.sql", "d.sql", "e.sql", "f.sql", "g.sql",
        ]);

        assert_eq!(annotations.len(), MAX_UNMATCHED_FILE_ANNOTATIONS);
        assert!(annotations[2].starts_with("c.sql' is under migrations.paths"));
        assert_eq!(
            annotations[3],
            "::warning title=pg-migration-lint%3A file not linted::4 more changed files look \
             like migrations and were not linted. The job log names them, or the first 5 of \
             those that are at no path the linter looked at"
        );
    }

    #[test]
    fn no_unmatched_file_writes_no_annotation() {
        assert_eq!(
            written_unmatched_file_annotations(&[]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn workflow_command_escaping_leaves_plain_text_alone() {
        for encoded in [workflow_command::message, workflow_command::property] {
            assert_eq!(
                encoded("db/migrations/V1__init.sql"),
                "db/migrations/V1__init.sql"
            );
        }
    }

    fn finding_of(
        rule_id: pg_migration_lint::RuleId,
        severity: pg_migration_lint::Severity,
        file: &str,
        message: &str,
    ) -> pg_migration_lint::Finding {
        pg_migration_lint::Finding::new(
            rule_id,
            severity,
            pg_migration_lint::message::finding_message!("{message}", message),
            std::path::Path::new(file),
            &pg_migration_lint::parser::SourceSpan::at(3, 4),
        )
    }

    fn summary_entry_for(
        finding: pg_migration_lint::Finding,
        reason: filter::SummaryReason,
    ) -> filter::SummaryEntry {
        filter::SummaryEntry {
            path: github_path(&finding.file),
            finding,
            reason,
        }
    }

    fn summary_entry(finding: pg_migration_lint::Finding) -> filter::SummaryEntry {
        summary_entry_for(finding, filter::SummaryReason::OutsideDiff)
    }

    #[test]
    fn workflow_annotations_use_the_command_of_each_sarif_level() {
        use pg_migration_lint::{RuleId, Severity};
        let summary = [
            summary_entry(finding_of(RuleId::Pgm001, Severity::Critical, "a.sql", "m")),
            summary_entry(finding_of(RuleId::Pgm501, Severity::Major, "a.sql", "m")),
            summary_entry(finding_of(RuleId::Pgm101, Severity::Minor, "a.sql", "m")),
            summary_entry(finding_of(RuleId::Pgm101, Severity::Info, "a.sql", "m")),
        ];

        assert_eq!(
            workflow_annotations(&[], &summary),
            [
                "::error file=a.sql,line=3,endLine=4,title=pg-migration-lint PGM001::m",
                "::warning file=a.sql,line=3,endLine=4,title=pg-migration-lint PGM501::m",
                "::notice file=a.sql,line=3,endLine=4,title=pg-migration-lint PGM101::m",
                "::notice file=a.sql,line=3,endLine=4,title=pg-migration-lint PGM101::m",
            ]
        );
    }

    #[test]
    fn workflow_annotation_of_an_inline_finding_uses_the_path_github_gave() {
        use pg_migration_lint::{RuleId, Severity};
        let inline = [filter::InlineEntry {
            finding: finding_of(RuleId::Pgm001, Severity::Critical, "./db/a.sql", "m"),
            path: "backend/db/a.sql".to_string(),
            anchor_line: 3,
        }];

        assert_eq!(
            workflow_annotations(&inline, &[]),
            ["::error file=backend/db/a.sql,line=3,endLine=4,title=pg-migration-lint PGM001::m"]
        );
    }

    #[test]
    fn workflow_annotation_of_a_summary_finding_uses_the_path_of_its_entry() {
        use pg_migration_lint::{RuleId, Severity};
        let summary = [filter::SummaryEntry {
            finding: finding_of(RuleId::Pgm001, Severity::Critical, "./db/a.sql", "m"),
            path: "backend/db/a.sql".to_string(),
            reason: filter::SummaryReason::OutsideDiff,
        }];

        assert_eq!(
            workflow_annotations(&[], &summary),
            ["::error file=backend/db/a.sql,line=3,endLine=4,title=pg-migration-lint PGM001::m"]
        );
    }

    #[test]
    fn routing_log_lines_name_a_file_by_the_path_of_its_entry() {
        use pg_migration_lint::{RuleId, Severity};
        let finding = finding_of(RuleId::Pgm001, Severity::Critical, "./db/a.sql", "m");
        let inline = [filter::InlineEntry {
            finding: finding.clone(),
            path: "backend/db/a.sql".to_string(),
            anchor_line: 3,
        }];
        let summary = [filter::SummaryEntry {
            finding,
            path: "backend/db/a.sql".to_string(),
            reason: filter::SummaryReason::PatchTooLarge,
        }];

        assert_eq!(
            routing_log_lines(&inline, &summary),
            [
                "  [inline] CRITICAL PGM001 backend/db/a.sql:3-4 -- m",
                "  [summary:PatchTooLarge] CRITICAL PGM001 backend/db/a.sql:3-4 -- m",
            ]
        );
    }

    #[test]
    fn workflow_annotation_escapes_its_path_and_message() {
        use pg_migration_lint::{RuleId, Severity};
        let summary = [summary_entry(finding_of(
            RuleId::Pgm001,
            Severity::Critical,
            "db/a,b.sql",
            "100% of 'orders': locked\n::warning::second line",
        ))];

        assert_eq!(
            workflow_annotations(&[], &summary),
            [
                "::error file=db/a%2Cb.sql,line=3,endLine=4,title=pg-migration-lint PGM001::\
                 100%25 of 'orders': locked\\n::warning::second line"
            ]
        );
    }

    #[test]
    fn workflow_annotation_of_a_grouped_finding_names_its_other_lines() {
        let findings = [3, 8, 13]
            .into_iter()
            .map(|line| {
                pg_migration_lint::Finding::new(
                    pg_migration_lint::RuleId::Pgm401,
                    pg_migration_lint::Severity::Minor,
                    pg_migration_lint::message::finding_message!("DROP TABLE without IF EXISTS"),
                    std::path::Path::new("a.sql"),
                    &pg_migration_lint::parser::SourceSpan::at(line, line),
                )
            })
            .collect();
        let grouped = pg_migration_lint::rules::group_repeated_findings(findings, 3).remove(0);

        assert_eq!(
            workflow_annotations(&[], &[summary_entry(grouped)]),
            [
                "::notice file=a.sql,line=3,endLine=3,title=pg-migration-lint PGM401::\
                 DROP TABLE without IF EXISTS Also at lines 8, 13."
            ]
        );
    }

    mod posting {
        use super::*;
        use pg_migration_lint::{Finding, RuleId, Severity};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        fn test_clients(base_uri: &str) -> ApiClients {
            build_api_clients("test-token", Some(base_uri)).expect("clients of the mock server")
        }

        #[tokio::test]
        async fn requests_keep_the_path_of_an_enterprise_server_api_base_url() {
            let mock_server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/api/v3/repos/o/r/pulls/1"))
                .and(wiremock::matchers::header(
                    "authorization",
                    "Bearer enterprise-token",
                ))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({"number": 1})),
                )
                .expect(1)
                .mount(&mock_server)
                .await;
            let api_base_url = resolve_api_base_url(Some(format!("{}/api/v3/", mock_server.uri())));

            let clients =
                build_api_clients("enterprise-token", api_base_url.as_deref()).expect("clients");
            let pull_request: serde_json::Value = clients
                .resending()
                .get("/repos/o/r/pulls/1", None::<&()>)
                .await
                .expect("request against the enterprise base URL");

            assert_eq!(pull_request["number"], 1);
        }

        #[tokio::test]
        async fn next_pages_keep_the_path_of_an_enterprise_server_api_base_url_once() {
            let mock_server = MockServer::start().await;
            let changed_file = |filename: &str| {
                serde_json::json!([{
                    "filename": filename,
                    "status": "added",
                    "additions": 0,
                    "deletions": 0,
                    "changes": 0,
                    "contents_url": "https://example.com/contents"
                }])
            };
            let next_page = format!(
                "<{}/api/v3/repositories/7/pulls/1/files?page=2>; rel=\"next\"",
                mock_server.uri()
            );
            Mock::given(method("GET"))
                .and(path("/api/v3/repos/o/r/pulls/1/files"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(changed_file("a.sql"))
                        .append_header("Link", next_page.as_str()),
                )
                .expect(1)
                .mount(&mock_server)
                .await;
            Mock::given(method("GET"))
                .and(path("/api/v3/repositories/7/pulls/1/files"))
                .and(wiremock::matchers::query_param("page", "2"))
                .and(wiremock::matchers::header(
                    "authorization",
                    "Bearer enterprise-token",
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(changed_file("b.sql")))
                .expect(1)
                .mount(&mock_server)
                .await;
            let api_base_url = format!("{}/api/v3", mock_server.uri());

            let clients =
                build_api_clients("enterprise-token", Some(&api_base_url)).expect("clients");
            let (changed_files, _) =
                files::fetch_changed_files_and_hunks(clients.resending(), "o", "r", 1)
                    .await
                    .expect("both pages under the enterprise base URL");

            assert_eq!(
                changed_files,
                [
                    std::path::PathBuf::from("a.sql"),
                    std::path::PathBuf::from("b.sql")
                ]
            );
        }

        #[tokio::test]
        async fn a_post_keeps_the_path_of_an_enterprise_server_api_base_url() {
            let mock_server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/api/v3/repos/o/r/issues/1/comments"))
                .and(wiremock::matchers::header(
                    "authorization",
                    "Bearer enterprise-token",
                ))
                .respond_with(
                    ResponseTemplate::new(201).set_body_json(serde_json::json!({"id": 5})),
                )
                .expect(1)
                .mount(&mock_server)
                .await;
            let api_base_url = format!("{}/api/v3", mock_server.uri());

            let clients =
                build_api_clients("enterprise-token", Some(&api_base_url)).expect("clients");
            let comment: serde_json::Value = clients
                .sending_once()
                .post(
                    "/repos/o/r/issues/1/comments",
                    Some(&serde_json::json!({"body": "b"})),
                )
                .await
                .expect("request against the enterprise base URL");

            assert_eq!(comment["id"], 5);
        }

        /// An API on 127.0.0.1 that reads the head of each request and then
        /// closes the connection without an answer.
        struct ApiThatHangsUp {
            base_url: String,
            stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
            requests_read: std::thread::JoinHandle<usize>,
        }

        impl ApiThatHangsUp {
            const MOST_REQUESTS_IT_READS: usize = 8;
            const LONGEST_IT_LISTENS: std::time::Duration = std::time::Duration::from_secs(30);
            const LONGEST_IT_WAITS_FOR_A_REQUEST: std::time::Duration =
                std::time::Duration::from_secs(5);

            fn start() -> Self {
                use std::sync::atomic::Ordering;

                let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
                listener.set_nonblocking(true).expect("nonblocking");
                let base_url = format!("http://{}", listener.local_addr().expect("address"));
                let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let stopped = std::sync::Arc::clone(&stop);
                let requests_read = std::thread::spawn(move || {
                    let deadline = std::time::Instant::now() + Self::LONGEST_IT_LISTENS;
                    let mut requests_read = 0;
                    while requests_read < Self::MOST_REQUESTS_IT_READS
                        && !stopped.load(Ordering::SeqCst)
                        && std::time::Instant::now() < deadline
                    {
                        match listener.accept() {
                            Ok((connection, _)) => {
                                Self::read_request_head(connection);
                                requests_read += 1;
                            }
                            Err(_) => std::thread::yield_now(),
                        }
                    }
                    requests_read
                });
                Self {
                    base_url,
                    stop,
                    requests_read,
                }
            }

            fn read_request_head(mut connection: std::net::TcpStream) {
                use std::io::Read;

                connection.set_nonblocking(false).expect("blocking");
                connection
                    .set_read_timeout(Some(Self::LONGEST_IT_WAITS_FOR_A_REQUEST))
                    .expect("read timeout");
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && matches!(connection.read(&mut byte), Ok(1)) {
                    head.push(byte[0]);
                }
            }

            fn requests_read(self) -> usize {
                self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
                self.requests_read.join().expect("the listening thread")
            }
        }

        #[tokio::test]
        async fn a_get_whose_connection_fails_is_sent_four_times() {
            let api = ApiThatHangsUp::start();
            let clients = build_api_clients("test-token", Some(&api.base_url)).expect("clients");

            let answer: Result<serde_json::Value, _> = clients
                .resending()
                .get("/repos/o/r/pulls/1", None::<&()>)
                .await;

            assert!(answer.is_err(), "{answer:?}");
            assert_eq!(api.requests_read(), 4);
        }

        #[tokio::test]
        async fn a_post_whose_connection_fails_is_sent_once() {
            let api = ApiThatHangsUp::start();
            let clients = build_api_clients("test-token", Some(&api.base_url)).expect("clients");

            let answer: Result<serde_json::Value, _> = clients
                .sending_once()
                .post(
                    "/repos/o/r/pulls/1/reviews",
                    Some(&serde_json::json!({"event": "COMMENT"})),
                )
                .await;

            assert!(answer.is_err(), "{answer:?}");
            assert_eq!(api.requests_read(), 1);
        }

        async fn mount_empty_comment_listings(mock_server: &MockServer) {
            for listing in [
                "/repos/o/r/pulls/1/comments",
                "/repos/o/r/issues/1/comments",
            ] {
                Mock::given(method("GET"))
                    .and(path(listing))
                    .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
                    .mount(mock_server)
                    .await;
            }
        }

        async fn mount_comment_posting_failure(mock_server: &MockServer, status: u16) {
            for posting in ["/repos/o/r/pulls/1/reviews", "/repos/o/r/issues/1/comments"] {
                Mock::given(method("POST"))
                    .and(path(posting))
                    .respond_with(
                        ResponseTemplate::new(status).set_body_json(serde_json::json!({
                            "message": "Resource not accessible by integration",
                            "documentation_url": "https://docs.github.com/rest",
                        })),
                    )
                    .mount(mock_server)
                    .await;
            }
        }

        async fn mount_comment_posting_success(mock_server: &MockServer) {
            Mock::given(method("POST"))
                .and(path("/repos/o/r/pulls/1/reviews"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
                .mount(mock_server)
                .await;
            Mock::given(method("POST"))
                .and(path("/repos/o/r/issues/1/comments"))
                .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                    "id": 99,
                    "node_id": "n",
                    "url": "https://example.com/c",
                    "html_url": "https://example.com/c",
                    "body": "summary",
                    "user": {
                        "login": "someone",
                        "id": 1,
                        "node_id": "n",
                        "avatar_url": "https://example.com/a",
                        "gravatar_id": "",
                        "url": "https://example.com/u",
                        "html_url": "https://example.com/u",
                        "followers_url": "https://example.com/u/followers",
                        "following_url": "https://example.com/u/following",
                        "gists_url": "https://example.com/u/gists",
                        "starred_url": "https://example.com/u/starred",
                        "subscriptions_url": "https://example.com/u/subscriptions",
                        "organizations_url": "https://example.com/u/orgs",
                        "repos_url": "https://example.com/u/repos",
                        "events_url": "https://example.com/u/events",
                        "received_events_url": "https://example.com/u/received_events",
                        "type": "User",
                        "site_admin": false,
                        "name": null,
                        "patch_url": null,
                    },
                    "created_at": "2024-01-01T00:00:00Z",
                })))
                .mount(mock_server)
                .await;
        }

        /// What one [`post_review_and_conclude`] call returned and wrote.
        struct Conclusion {
            result: anyhow::Result<i32>,
            log: String,
            annotations: String,
            outputs: String,
        }

        const FAIL_ON_CRITICAL: FailOn = FailOn::AtOrAbove(Severity::Critical);

        /// Runs [`post_review_and_conclude`] against `mock_server` with
        /// `inline_finding` routed inline and `summary_finding` to the
        /// summary.
        async fn conclude(
            mock_server: &MockServer,
            inline_finding: Finding,
            summary_finding: Finding,
            fail_on: FailOn,
        ) -> Conclusion {
            let all = [inline_finding.clone(), summary_finding.clone()];
            let inline = [filter::InlineEntry {
                finding: inline_finding,
                path: "db/a.sql".to_string(),
                anchor_line: 3,
            }];
            let summary = [summary_entry(summary_finding)];
            let outputs_file = tempfile::NamedTempFile::new().expect("tempfile");
            let mut log = Vec::new();
            let mut annotations = Vec::new();

            let result = post_review_and_conclude(
                &test_clients(&mock_server.uri()),
                comments::PullRequestRef {
                    owner: "o",
                    repo: "r",
                    number: 1,
                    scope: &comments::CommentScope::root(),
                },
                "deadbeef",
                &RoutedFindings {
                    all: &all,
                    inline: &inline,
                    summary: &summary,
                    severity_counts: filter::count_by_severity(&all),
                    rule_ids: &filter::unique_rule_ids(&all),
                },
                fail_on,
                &mut ReviewStreams {
                    log: &mut log,
                    annotations: &mut annotations,
                },
                |exit_code, findings_count| {
                    write_outputs_to(outputs_file.path(), exit_code, findings_count)
                },
            )
            .await;

            Conclusion {
                result,
                log: String::from_utf8(log).expect("log is UTF-8"),
                annotations: String::from_utf8(annotations).expect("annotations are UTF-8"),
                outputs: std::fs::read_to_string(outputs_file.path()).expect("outputs file"),
            }
        }

        fn sentences_naming_pull_request_target(log: &str) -> Vec<&str> {
            log.split(". ")
                .filter(|sentence| sentence.contains("pull_request_target"))
                .collect()
        }

        #[test]
        fn the_permission_hint_links_to_the_fork_section_of_the_published_docs() {
            assert!(PERMISSION_ERROR_HINT.contains(
                "https://robert-sjoblom.github.io/pg-migration-lint/github-actions#pull-requests-from-forks"
            ));
            assert!(!PERMISSION_ERROR_HINT.contains("docs.github.com"));
            assert!(
                PERMISSION_ERROR_HINT
                    .contains("#pull-requests-from-forks for what to do instead. ")
            );
        }

        fn info_finding() -> Finding {
            finding_of(
                RuleId::Pgm101,
                Severity::Info,
                "db/a.sql",
                "Column 'created_at' uses timestamp without time zone",
            )
        }

        fn major_finding() -> Finding {
            finding_of(
                RuleId::Pgm501,
                Severity::Major,
                "db/b.sql",
                "Foreign key 'fk_customer' has no covering index",
            )
        }

        fn critical_finding() -> Finding {
            finding_of(
                RuleId::Pgm001,
                Severity::Critical,
                "db/b.sql",
                "CREATE INDEX on existing table 'orders' should use CONCURRENTLY",
            )
        }

        #[tokio::test]
        async fn a_403_with_every_finding_below_the_threshold_exits_0_and_writes_the_outputs() {
            let mock_server = MockServer::start().await;
            mount_empty_comment_listings(&mock_server).await;
            mount_comment_posting_failure(&mock_server, 403).await;

            let conclusion = conclude(
                &mock_server,
                info_finding(),
                major_finding(),
                FAIL_ON_CRITICAL,
            )
            .await;

            assert_eq!(conclusion.result.expect("a 403 is not a tool error"), 0);
            assert_eq!(conclusion.outputs, "exit-code=0\nfindings-count=2\n");
        }

        #[tokio::test]
        async fn a_403_with_a_finding_at_the_threshold_exits_1_and_writes_the_outputs() {
            let mock_server = MockServer::start().await;
            mount_empty_comment_listings(&mock_server).await;
            mount_comment_posting_failure(&mock_server, 403).await;

            let conclusion = conclude(
                &mock_server,
                info_finding(),
                critical_finding(),
                FAIL_ON_CRITICAL,
            )
            .await;

            assert_eq!(conclusion.result.expect("a 403 is not a tool error"), 1);
            assert_eq!(conclusion.outputs, "exit-code=1\nfindings-count=2\n");
        }

        #[tokio::test]
        async fn a_403_logs_the_hint_after_every_finding_and_annotates_each() {
            let mock_server = MockServer::start().await;
            mount_empty_comment_listings(&mock_server).await;
            mount_comment_posting_failure(&mock_server, 403).await;

            let conclusion = conclude(
                &mock_server,
                info_finding(),
                critical_finding(),
                FAIL_ON_CRITICAL,
            )
            .await;

            let listing = "  [inline] INFO PGM101 db/a.sql:3-4 -- \
                           Column 'created_at' uses timestamp without time zone\n  \
                           [summary:OutsideDiff] CRITICAL PGM001 db/b.sql:3-4 -- \
                           CREATE INDEX on existing table 'orders' should use CONCURRENTLY\n";
            assert!(
                conclusion.log.starts_with(listing),
                "log: {}",
                conclusion.log
            );
            assert_eq!(conclusion.log.matches("PGM101").count(), 1, "listed twice");
            assert!(conclusion.log.contains(PERMISSION_ERROR_HINT));
            assert!(
                conclusion
                    .log
                    .contains("no comments were posted on PR #1. Its 2 finding(s) are")
            );
            assert_eq!(
                sentences_naming_pull_request_target(&conclusion.log),
                [
                    "Do not switch the workflow to pull_request_target to get comments: \
                  that hands a run steered by the pull request's files the base \
                  repository's token and secrets"
                ]
            );
            assert_eq!(
                conclusion.annotations,
                "::notice file=db/a.sql,line=3,endLine=4,title=pg-migration-lint PGM101::\
                 Column 'created_at' uses timestamp without time zone\n\
                 ::error file=db/b.sql,line=3,endLine=4,title=pg-migration-lint PGM001::\
                 CREATE INDEX on existing table 'orders' should use CONCURRENTLY\n"
            );
        }

        #[tokio::test]
        async fn a_403_after_a_comment_was_removed_is_not_logged_as_no_comments_posted() {
            let mock_server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/repos/o/r/pulls/1/comments"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                        "url": "https://example.com/c",
                        "pull_request_review_id": null,
                        "id": 10,
                        "node_id": "n",
                        "diff_hunk": "",
                        "path": "db/gone.sql",
                        "position": null,
                        "original_position": null,
                        "commit_id": "c",
                        "original_commit_id": "c",
                        "user": null,
                        "body": "**error** fixed since (PGM001)\n\n\
                                 <!-- pg-migration-lint:inline key=PGM001-00ff -->",
                        "created_at": "2024-01-01T00:00:00Z",
                        "updated_at": "2024-01-01T00:00:00Z",
                        "html_url": "https://example.com/c",
                        "pull_request_url": "https://example.com/pr",
                        "_links": {},
                        "line": 1,
                    }])),
                )
                .mount(&mock_server)
                .await;
            Mock::given(method("DELETE"))
                .and(path("/repos/o/r/pulls/comments/10"))
                .respond_with(ResponseTemplate::new(204))
                .mount(&mock_server)
                .await;
            mount_empty_comment_listings(&mock_server).await;
            mount_comment_posting_failure(&mock_server, 403).await;

            let conclusion = conclude(
                &mock_server,
                info_finding(),
                critical_finding(),
                FAIL_ON_CRITICAL,
            )
            .await;

            assert_eq!(conclusion.result.expect("a 403 is not a tool error"), 1);
            assert!(
                conclusion.log.contains(
                    "Warning: posting comments on PR #1 stopped part-way: 0 inline comment(s) \
                     were posted, 0 updated and 1 removed before it. Its 2 finding(s) are"
                ),
                "log: {}",
                conclusion.log
            );
            assert!(!conclusion.log.contains("no comments were posted"));
            assert_eq!(conclusion.annotations.lines().count(), 2);
        }

        #[tokio::test]
        async fn a_403_that_names_a_rate_limit_is_not_reported_as_a_missing_permission() {
            let mock_server = MockServer::start().await;
            mount_empty_comment_listings(&mock_server).await;
            for posting in ["/repos/o/r/pulls/1/reviews", "/repos/o/r/issues/1/comments"] {
                Mock::given(method("POST"))
                    .and(path(posting))
                    .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                        "message": "You have exceeded a secondary rate limit. \
                                    Please wait a few minutes before you try again.",
                        "documentation_url": "https://docs.github.com/rest",
                    })))
                    .mount(&mock_server)
                    .await;
            }

            let conclusion = conclude(
                &mock_server,
                info_finding(),
                critical_finding(),
                FAIL_ON_CRITICAL,
            )
            .await;

            assert_eq!(conclusion.result.expect("a 403 is not a tool error"), 1);
            assert_eq!(conclusion.outputs, "exit-code=1\nfindings-count=2\n");
            assert!(conclusion.log.contains(RATE_LIMIT_ERROR_HINT));
            assert!(!conclusion.log.contains(PERMISSION_ERROR_HINT));
            assert_eq!(conclusion.annotations.lines().count(), 2);
        }

        #[tokio::test]
        async fn a_429_is_reported_as_a_rate_limit_whatever_its_message_and_is_not_a_tool_error() {
            let mock_server = MockServer::start().await;
            mount_empty_comment_listings(&mock_server).await;
            mount_comment_posting_failure(&mock_server, 429).await;

            let conclusion = conclude(
                &mock_server,
                info_finding(),
                critical_finding(),
                FAIL_ON_CRITICAL,
            )
            .await;

            assert_eq!(conclusion.result.expect("a 429 is not a tool error"), 1);
            assert_eq!(conclusion.outputs, "exit-code=1\nfindings-count=2\n");
            assert!(conclusion.log.contains(RATE_LIMIT_ERROR_HINT));
            assert!(!conclusion.log.contains(PERMISSION_ERROR_HINT));
            assert_eq!(conclusion.annotations.lines().count(), 2);
        }

        #[tokio::test]
        async fn a_review_github_refuses_is_logged_as_incomplete_and_not_as_up_to_date() {
            let mock_server = MockServer::start().await;
            mount_empty_comment_listings(&mock_server).await;
            Mock::given(method("POST"))
                .and(path("/repos/o/r/pulls/1/reviews"))
                .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
                    "message": "Unprocessable Entity",
                    "documentation_url": "https://docs.github.com/rest",
                })))
                .mount(&mock_server)
                .await;
            mount_comment_posting_success(&mock_server).await;

            let conclusion = conclude(
                &mock_server,
                info_finding(),
                critical_finding(),
                FAIL_ON_CRITICAL,
            )
            .await;

            assert_eq!(
                conclusion
                    .result
                    .expect("a refused review is no tool error"),
                1
            );
            assert_eq!(conclusion.outputs, "exit-code=1\nfindings-count=2\n");
            assert!(
                conclusion.log.ends_with(
                    "github-review: PR #1 comments are incomplete, see the warnings above -- \
                     inline comments: 0 unchanged, 0 new, 0 updated, 0 removed, \
                     1 not posted (listed in the summary comment); summary comment created\n"
                ),
                "log: {}",
                conclusion.log
            );
        }

        #[tokio::test]
        async fn a_posting_error_other_than_403_and_429_is_a_tool_error_and_writes_no_outputs() {
            let mock_server = MockServer::start().await;
            mount_empty_comment_listings(&mock_server).await;
            mount_comment_posting_failure(&mock_server, 422).await;

            let conclusion = conclude(
                &mock_server,
                info_finding(),
                major_finding(),
                FAIL_ON_CRITICAL,
            )
            .await;

            let error = conclusion.result.expect_err("a 422 is a tool error");
            assert!(format!("{error:#}").starts_with("Failed to post PR comments"));
            assert_eq!(conclusion.outputs, "");
            assert_eq!(conclusion.annotations, "");
        }

        #[tokio::test]
        async fn successful_posting_emits_no_annotations_and_follows_the_threshold() {
            let mock_server = MockServer::start().await;
            mount_empty_comment_listings(&mock_server).await;
            mount_comment_posting_success(&mock_server).await;

            let conclusion = conclude(
                &mock_server,
                info_finding(),
                critical_finding(),
                FAIL_ON_CRITICAL,
            )
            .await;

            assert_eq!(conclusion.result.expect("posting succeeds"), 1);
            assert_eq!(conclusion.outputs, "exit-code=1\nfindings-count=2\n");
            assert_eq!(conclusion.annotations, "");
            assert!(conclusion.log.ends_with(
                "github-review: PR #1 comments are up to date -- inline comments: \
                         0 unchanged, 1 new, 0 updated, 0 removed; summary comment created\n"
            ));
        }
    }

    #[rstest::rstest]
    #[case::the_default(None)]
    #[case::text_alone(Some(&["text"][..]))]
    #[case::sarif_alone(Some(&["sarif"][..]))]
    #[case::sarif_next_to_text(Some(&["text", "SARIF"][..]))]
    fn the_sarif_report_is_written_whatever_the_output_formats(#[case] formats: Option<&[&str]>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut config = pg_migration_lint::Config::default();
        config.output.dir = dir.path().join("reports");
        if let Some(formats) = formats {
            config.output.formats = formats.iter().map(ToString::to_string).collect();
        }

        write_sarif_report(&[], &config.report_directory_from(dir.path())).expect("write");

        assert!(config.output.dir.join("findings.sarif").exists());
    }

    #[test]
    fn write_outputs_to_errors_when_path_is_unwritable() {
        let result = write_outputs_to(
            std::path::Path::new("/nonexistent-directory/github-output"),
            0,
            0,
        );
        assert!(result.is_err());
    }

    #[test]
    fn write_outputs_errors_when_github_output_env_is_unset() {
        // SAFETY: no other test in this process reads or writes
        // `GITHUB_OUTPUT`, so this can't race with another test.
        unsafe {
            std::env::remove_var("GITHUB_OUTPUT");
        }

        let result = write_outputs(0, 0);

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("GITHUB_OUTPUT"));
    }
}
