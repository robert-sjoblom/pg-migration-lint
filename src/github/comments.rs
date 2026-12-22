//! PR comment posting for the `github-review` subcommand.
//!
//! [`post_comments`] reconciles the pull request's comments with this run's
//! findings instead of deleting and reposting them:
//! - Inline review comments are found by a hidden marker in their body,
//!   not by actor/login, so a changed token or identity does not matter.
//!   [`reconcile`] decides which stay untouched, which get a new body,
//!   which go, and which findings need a new comment. Only the new ones
//!   are posted, as one batched review without a body
//!   (`POST /repos/{owner}/{repo}/pulls/{pr}/reviews`); a run with nothing
//!   new submits no review.
//! - The summary comment (a PR "conversation"/issue comment, tagged with
//!   [`summary_marker`]) is found by its shape, never as "the last comment
//!   of the current actor", and edited in place only when its body differs.
//!
//! A comment is the tool's own only when its body has the exact shape the
//! tool writes, so a comment that quotes or copies a marker is left alone.
//!
//! Every marker names the run's [`CommentScope`], and a run reconciles only
//! the comments of its own scope and those without one, so several runs on
//! one pull request each keep their own inline comments and their own
//! summary comment.
//!
//! Three `octocrab` API quirks in the pinned version (see `Cargo.toml`)
//! shaped the implementation below:
//! - [`octocrab::models::pulls::ReviewComment`] (the type
//!   `PullRequestHandler::reviews().create_review`'s `comments` parameter
//!   wants) is `#[non_exhaustive]` with no public constructor, so it can't
//!   be built from outside the `octocrab` crate. The batched review is sent
//!   through `Octocrab::post` with the same request body instead.
//! - `IssueHandler::update_comment` sends an HTTP `POST` to
//!   `/repos/{owner}/{repo}/issues/comments/{comment_id}`, a route GitHub
//!   only defines `GET`/`PATCH`/`DELETE` handlers for. Comment bodies, of
//!   issue comments and review comments alike, are therefore updated with
//!   `Octocrab::patch`.
//! - `pulls().comment(id).delete()` returns `Ok` whatever status GitHub
//!   answers with, so a refused deletion would go unnoticed. Review comments
//!   are deleted with `Octocrab::_delete` and the status is checked here.

use anyhow::Context;
use octocrab::Octocrab;
use octocrab::models::CommentId;
use pg_migration_lint::neutralise::markdown;
use pg_migration_lint::output::{also_at_lines, sarif_level};
use pg_migration_lint::rules::DOCS_BASE_URL;
use pg_migration_lint::{Finding, Rule as _, RuleId, stderr_line};

use super::filter::{InlineEntry, SeverityCounts, SummaryEntry, SummaryReason};
use super::{ApiClients, single_line};

mod reconcile;
mod scope;
#[cfg(test)]
mod tests;

pub use scope::CommentScope;
#[cfg(test)]
use scope::MAX_TOKEN_BYTES;

use reconcile::{ExistingComment, InlineMarker, InlinePlan, same_text};

/// How the hidden marker of the bot-posted PR summary (issue) comment
/// starts. The marker is how later runs find the comment, so it can be
/// updated in place instead of duplicated. It is not an inline marker
/// ([`reconcile`]): the two comment kinds live in different GitHub APIs
/// (review comments vs. issue comments) and are never searched for
/// together.
const SUMMARY_MARKER_START: &str = "<!-- pg-migration-lint:summary";
const MARKER_END: &str = " -->";

/// The marker that ends the summary comment of a run with `scope`.
fn summary_marker(scope: &CommentScope) -> String {
    format!(
        "{SUMMARY_MARKER_START}{}{MARKER_END}",
        scope.marker_attribute()
    )
}

/// Upper bound on the summary comment's body, in bytes of UTF-8.
///
/// GitHub rejects an issue comment whose body is longer than 65536
/// characters with HTTP 422. Bytes are counted here instead of `chars()`
/// because a string never has more characters, nor more UTF-16 code units,
/// than it has UTF-8 bytes, so the byte count is the conservative one
/// whichever of them GitHub means. The 5536 bytes of headroom cover anything
/// GitHub might count that this tool does not, such as `\r\n` line endings.
const SUMMARY_BODY_MAX_BYTES: usize = 60_000;

/// Upper bound, in characters, on the inline review error quoted in the
/// summary comment. The error is the only part of the body other than the
/// finding list whose length this tool does not control.
const INLINE_ERROR_MAX_CHARS: usize = 500;

/// A failed attempt to post the batched inline review (see
/// [`post_comments`]): the summary comment then has to carry what the
/// inline comments would have.
#[derive(Debug, Clone, Copy)]
struct InlineFailure<'a> {
    /// The rendered error GitHub answered the review with.
    error: &'a str,
    /// The findings the review would have posted inline.
    unposted: &'a [&'a InlineEntry],
}

/// Why a finding is listed in the summary comment instead of shown inline.
#[derive(Debug, Clone, Copy)]
enum NotInlineReason {
    /// [`super::filter::split_findings`] routed it to the summary.
    Routed(SummaryReason),
    /// It was routed inline, but the inline review could not be posted.
    InlineReviewFailed,
}

impl NotInlineReason {
    fn describe(self) -> &'static str {
        match self {
            Self::Routed(SummaryReason::OutsideDiff) => "outside this pull request's diff",
            Self::Routed(SummaryReason::PatchTooLarge) => {
                "file's diff is too large for GitHub to report line ranges"
            }
            Self::InlineReviewFailed => "inline comment could not be posted",
        }
    }
}

/// The repository and pull request every helper in this module posts
/// comments against, and the scope of the comments this run owns there.
/// Grouping these four (otherwise repeated on every call) also keeps
/// [`post_comments`] under clippy's argument-count limit.
#[derive(Debug, Clone, Copy)]
pub struct PullRequestRef<'a> {
    /// Repository owner (user or organization login).
    pub owner: &'a str,
    /// Repository name.
    pub repo: &'a str,
    /// Pull request number.
    pub number: u64,
    /// Which of the tool's comments on the pull request are this run's.
    pub scope: &'a CommentScope,
}

impl std::fmt::Display for PullRequestRef<'_> {
    /// Renders as `owner/repo#number`, matching how this tool's own
    /// diagnostic log lines (see [`super::run`]) already refer to a PR.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}#{}", self.owner, self.repo, self.number)
    }
}

/// What [`post_comments`] did to the pull request's comments.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PostedComments {
    /// Inline comments left exactly as they were.
    pub inline_kept: usize,
    /// Inline comments posted for findings that had none.
    pub inline_posted: usize,
    /// Inline comments whose body was edited.
    pub inline_updated: usize,
    /// Inline comments of findings that are gone: deleted, or marked
    /// resolved when their thread has replies.
    pub inline_removed: usize,
    /// Findings without a comment whose review GitHub refused. The summary
    /// comment lists them.
    pub inline_unposted: usize,
    /// Edits and deletions of existing comments that GitHub refused. Each
    /// got a warning on stderr.
    pub failed_writes: usize,
    /// What happened to the summary comment.
    pub summary: SummaryChange,
}

impl PostedComments {
    /// Whether the run changed nothing on the pull request and had nothing
    /// to change.
    pub fn is_unchanged(&self) -> bool {
        self.inline_posted + self.inline_updated + self.inline_removed == 0
            && self.is_complete()
            && matches!(
                self.summary,
                SummaryChange::Unchanged | SummaryChange::Absent
            )
    }

    /// Whether every write the run attempted went through.
    pub fn is_complete(&self) -> bool {
        self.inline_unposted + self.failed_writes == 0
    }
}

impl std::fmt::Display for PostedComments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "inline comments: {} unchanged, {} new, {} updated, {} removed",
            self.inline_kept, self.inline_posted, self.inline_updated, self.inline_removed,
        )?;
        if self.inline_unposted > 0 {
            write!(
                f,
                ", {} not posted (listed in the summary comment)",
                self.inline_unposted
            )?;
        }
        if self.failed_writes > 0 {
            write!(f, ", {} edit(s) or deletion(s) refused", self.failed_writes)?;
        }
        write!(
            f,
            "; summary comment {}",
            match self.summary {
                SummaryChange::Absent => "absent",
                SummaryChange::Unchanged => "unchanged",
                SummaryChange::Created => "created",
                SummaryChange::Updated => "updated",
                SummaryChange::Deleted => "deleted",
            }
        )
    }
}

/// Why [`post_comments`] stopped, with what it had written by then.
#[derive(Debug)]
pub struct PostingError {
    /// The inline comments the run posted, edited and removed before the
    /// failure. They stay on the pull request.
    pub written_before: PostedComments,
    /// The failure.
    pub error: anyhow::Error,
}

impl PostingError {
    /// Whether the run had changed nothing on the pull request when it
    /// failed.
    pub fn wrote_nothing(&self) -> bool {
        let written = &self.written_before;
        written.inline_posted + written.inline_updated + written.inline_removed == 0
    }
}

/// What a run did to the pull request's summary comment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SummaryChange {
    /// There was none and none was needed.
    #[default]
    Absent,
    /// It already had this run's body.
    Unchanged,
    /// There was none, so one was posted.
    Created,
    /// Its body was edited in place.
    Updated,
    /// The run has no findings, so it was deleted.
    Deleted,
}

/// Reconciles the pull request's comments with this run's findings.
///
/// Inline comments ([`reconcile::plan_inline_comments`]): a finding that
/// already has a comment keeps it, untouched when the body is the same and
/// edited in place otherwise. A comment whose finding is gone is deleted,
/// unless its thread has replies: they would lose the comment they answer,
/// so it is edited to say the finding is gone. A finding without a comment
/// gets one, and all of those are posted as one review. Nothing new means
/// no review.
///
/// The summary comment is created, edited in place when its body differs,
/// or, on a run with no findings at all, deleted. Extra summary comments,
/// which two runs racing each other can leave, are deleted.
///
/// All of this touches only the comments `pr.scope` owns: those of the
/// run's own scope and those without a scope. The inline comments and the
/// summary comment of another scope stay exactly as they are, also on a
/// run with no findings.
///
/// `commit_sha` is the PR's head commit SHA -- the `commit_id` GitHub's
/// "create a review" endpoint anchors each inline comment's `path`+`line`
/// against.
///
/// A comment that is gone when the run edits or deletes it (HTTP 404)
/// counts as dealt with. Any other failure to edit or delete one existing
/// comment, and a failure to post the review, is deliberately **not**
/// fatal: each gets a warning on stderr and a count in the result, and the
/// findings the review would have carried are folded into the summary
/// comment's body with the error.
///
/// # Errors
///
/// Returns an error if listing the existing comments fails, or if creating,
/// updating or, on a clean run, deleting the summary comment fails. The
/// error says what the run had written by then.
pub async fn post_comments(
    api: &ApiClients,
    pr: PullRequestRef<'_>,
    commit_sha: &str,
    inline: &[InlineEntry],
    summary: &[SummaryEntry],
    severity_counts: SeverityCounts,
    rule_ids: &[RuleId],
) -> Result<PostedComments, PostingError> {
    let existing = list_own_review_comments(api.resending(), pr)
        .await
        .map_err(|error| PostingError {
            written_before: PostedComments::default(),
            error,
        })?;
    let plan = reconcile::plan_inline_comments(&existing, inline, pr.scope);
    let applied = apply_to_existing_comments(api.resending(), pr, &plan).await;
    let without_comment: Vec<&InlineEntry> = plan
        .post
        .iter()
        .chain(&applied.comment_gone)
        .copied()
        .collect();

    let mut posted = PostedComments {
        inline_kept: plan.kept,
        inline_posted: without_comment.len(),
        inline_updated: applied.updated,
        inline_removed: applied.removed,
        failed_writes: applied.failed,
        ..PostedComments::default()
    };

    if inline.is_empty() && summary.is_empty() {
        posted.summary = delete_summary_comments(api.resending(), pr)
            .await
            .map_err(|error| PostingError {
                written_before: posted,
                error,
            })?;
        return Ok(posted);
    }

    let inline_error = match post_inline_review(api, pr, commit_sha, &without_comment).await {
        Ok(()) => None,
        Err(err) => {
            let rendered = format!("{err:#}");
            stderr_line!("Warning: failed to post inline review comments on {pr}: {rendered}");
            posted.inline_posted = 0;
            posted.inline_unposted = without_comment.len();
            Some(rendered)
        }
    };

    let inline_failure = inline_error.as_deref().map(|error| InlineFailure {
        error,
        unposted: &without_comment,
    });
    let body = summary_comment_body(summary, severity_counts, rule_ids, inline_failure, pr.scope);
    let (summary_change, failed_duplicate_deletions) = upsert_summary_comment(api, pr, &body)
        .await
        .map_err(|error| PostingError {
            written_before: posted,
            error,
        })?;
    posted.summary = summary_change;
    posted.failed_writes += failed_duplicate_deletions;

    Ok(posted)
}

/// Lists the pull request's top-level review comments that are this tool's
/// own ([`InlineMarker::parse`]), of every scope, each with whether its
/// thread has replies.
///
/// Ownership goes by the body, not by the comment's author/login: this must
/// keep working regardless of which token/identity posted the previous
/// run's comments (e.g. a bot app token swapped for a PAT, or vice versa).
/// A reply is never one of this tool's comments.
async fn list_own_review_comments(
    octocrab: &Octocrab,
    pr: PullRequestRef<'_>,
) -> anyhow::Result<Vec<ExistingComment>> {
    let first_page = octocrab
        .pulls(pr.owner, pr.repo)
        .list_comments(Some(pr.number))
        .per_page(LISTING_PAGE_SIZE)
        .send()
        .await
        .with_context(|| format!("Failed to list review comments on {pr}"))?;

    let comments: Vec<octocrab::models::pulls::Comment> = octocrab
        .all_pages(first_page)
        .await
        .with_context(|| format!("Failed to walk paginated review comments on {pr}"))?;

    let replied_to: std::collections::HashSet<_> = comments
        .iter()
        .filter_map(|comment| comment.in_reply_to_id)
        .collect();

    Ok(comments
        .into_iter()
        .filter(|comment| comment.in_reply_to_id.is_none())
        .filter_map(|comment| {
            let marker = InlineMarker::parse(&comment.body)?;
            Some(ExistingComment {
                id: comment.id,
                path: comment.path,
                line: comment.line,
                has_replies: replied_to.contains(&comment.id),
                body: comment.body,
                marker,
            })
        })
        .collect())
}

/// The largest page GitHub's list endpoints return.
const LISTING_PAGE_SIZE: u8 = 100;

/// How one edit or deletion of an existing comment ended.
enum WriteOutcome {
    Done,
    /// GitHub answered 404: someone, or a run racing this one, already
    /// removed the comment.
    CommentGone,
    Failed(octocrab::Error),
}

impl WriteOutcome {
    fn of<T>(result: Result<T, octocrab::Error>) -> Self {
        match result {
            Ok(_) => Self::Done,
            Err(octocrab::Error::GitHub { source, .. }) if source.status_code.as_u16() == 404 => {
                Self::CommentGone
            }
            Err(error) => Self::Failed(error),
        }
    }
}

async fn edit_review_comment(
    octocrab: &Octocrab,
    pr: PullRequestRef<'_>,
    comment_id: CommentId,
    body: &str,
) -> WriteOutcome {
    let route = format!(
        "/repos/{}/{}/pulls/comments/{comment_id}",
        pr.owner, pr.repo
    );
    WriteOutcome::of(
        octocrab
            .patch::<serde_json::Value, _, _>(route, Some(&serde_json::json!({ "body": body })))
            .await,
    )
}

/// Deletes one review comment.
///
/// Not through `octocrab`'s `pulls().comment(id).delete()`, which does not
/// look at the response's status and so returns `Ok` for a 403 or a 404.
async fn delete_review_comment(
    octocrab: &Octocrab,
    pr: PullRequestRef<'_>,
    comment_id: CommentId,
) -> WriteOutcome {
    let route = format!(
        "/repos/{}/{}/pulls/comments/{comment_id}",
        pr.owner, pr.repo
    );
    match octocrab._delete(route, None::<&()>).await {
        Ok(response) => WriteOutcome::of(octocrab::map_github_error(response).await),
        Err(error) => WriteOutcome::Failed(error),
    }
}

/// What [`apply_to_existing_comments`] did.
#[derive(Default)]
struct AppliedPlan<'a> {
    updated: usize,
    /// Deleted, marked resolved, or already gone.
    removed: usize,
    failed: usize,
    /// Findings whose comment was to be edited but is gone, so they need a
    /// new one.
    comment_gone: Vec<&'a InlineEntry>,
}

/// Carries out what `plan` says about the comments that already exist:
/// edits the changed ones, deletes the ones whose finding is gone, and
/// marks those of them with replies as resolved instead.
///
/// A write GitHub refuses gets a warning on stderr and is counted; the
/// others still run.
async fn apply_to_existing_comments<'a>(
    octocrab: &Octocrab,
    pr: PullRequestRef<'_>,
    plan: &InlinePlan<'a>,
) -> AppliedPlan<'a> {
    let mut applied = AppliedPlan::default();
    let warn = |action: &str, comment_id: CommentId, error: octocrab::Error| {
        let error = anyhow::Error::new(error);
        stderr_line!(
            "Warning: failed to {action} inline review comment {comment_id} on {pr}: {error:#}"
        );
    };

    for update in &plan.update {
        match edit_review_comment(octocrab, pr, update.id, &update.body).await {
            WriteOutcome::Done => applied.updated += 1,
            WriteOutcome::CommentGone => applied.comment_gone.push(update.entry),
            WriteOutcome::Failed(error) => {
                applied.failed += 1;
                warn("update", update.id, error);
            }
        }
    }

    for (comment_id, body) in &plan.mark_resolved {
        match edit_review_comment(octocrab, pr, *comment_id, body).await {
            WriteOutcome::Done | WriteOutcome::CommentGone => applied.removed += 1,
            WriteOutcome::Failed(error) => {
                applied.failed += 1;
                warn("mark as resolved", *comment_id, error);
            }
        }
    }

    for comment_id in &plan.delete {
        match delete_review_comment(octocrab, pr, *comment_id).await {
            WriteOutcome::Done | WriteOutcome::CommentGone => applied.removed += 1,
            WriteOutcome::Failed(error) => {
                applied.failed += 1;
                warn("delete", *comment_id, error);
            }
        }
    }

    applied
}

/// The body of a review that GitHub refuses without one.
const REVIEW_BODY_WHEN_REQUIRED: &str = "pg-migration-lint findings";

/// Posts every `new_findings` entry as a single batched PR review (one
/// `POST /repos/{owner}/{repo}/pulls/{pr}/reviews` call carrying every
/// comment), or does nothing at all when there are none.
///
/// The review has no body, so it adds nothing to the conversation but its
/// comments. GitHub's documentation says a `COMMENT` review requires a
/// body, while the web interface submits reviews without one; when GitHub
/// answers 422 the review is sent once more with
/// [`REVIEW_BODY_WHEN_REQUIRED`]. Neither of the two is sent again after
/// any other error ([`ApiClients::sending_once`]).
async fn post_inline_review(
    api: &ApiClients,
    pr: PullRequestRef<'_>,
    commit_sha: &str,
    new_findings: &[&InlineEntry],
) -> anyhow::Result<()> {
    if new_findings.is_empty() {
        return Ok(());
    }

    let comments: Vec<serde_json::Value> = new_findings
        .iter()
        .map(|entry| {
            serde_json::json!({
                "path": entry.path,
                "line": entry.anchor_line,
                "side": "RIGHT",
                "body": reconcile::inline_comment_body(entry, pr.scope),
            })
        })
        .collect();

    let mut request_body = serde_json::json!({
        "commit_id": commit_sha,
        "event": "COMMENT",
        "comments": comments,
    });

    let route = format!(
        "/repos/{}/{}/pulls/{}/reviews",
        pr.owner, pr.repo, pr.number
    );
    let without_body: Result<serde_json::Value, _> =
        api.sending_once().post(&route, Some(&request_body)).await;
    let result = match without_body {
        Err(octocrab::Error::GitHub { source, .. }) if source.status_code.as_u16() == 422 => {
            request_body["body"] = REVIEW_BODY_WHEN_REQUIRED.into();
            api.sending_once().post(&route, Some(&request_body)).await
        }
        other => other,
    };
    result
        .map(|_| ())
        .with_context(|| format!("Failed to create the batched inline review on {pr}"))
}

/// Creates the PR's summary comment, or edits it in place when its body is
/// not `body`; one that is gone when it is edited (HTTP 404) is created
/// again. Extra summary comments are deleted, and the second value counts
/// the ones GitHub refused to delete, each with a warning on stderr.
async fn upsert_summary_comment(
    api: &ApiClients,
    pr: PullRequestRef<'_>,
    body: &str,
) -> anyhow::Result<(SummaryChange, usize)> {
    let create = || async {
        api.sending_once()
            .issues(pr.owner, pr.repo)
            .create_comment(pr.number, body)
            .await
            .with_context(|| format!("Failed to create the summary comment on {pr}"))
            .map(|_| SummaryChange::Created)
    };

    let octocrab = api.resending();
    let mut existing = find_summary_comments(octocrab, pr).await?.into_iter();
    let Some(first) = existing.next() else {
        return Ok((create().await?, 0));
    };

    let mut deleted_duplicates = 0;
    let mut failed_deletions = 0;
    for duplicate in existing {
        match delete_issue_comment(octocrab, pr, duplicate.id).await {
            Ok(()) => deleted_duplicates += 1,
            Err(error) => {
                failed_deletions += 1;
                stderr_line!(
                    "Warning: failed to delete duplicate summary comment {} on {pr}: {error:#}",
                    duplicate.id
                );
            }
        }
    }

    if same_text(&first.body, body) {
        let change = if deleted_duplicates == 0 {
            SummaryChange::Unchanged
        } else {
            SummaryChange::Updated
        };
        return Ok((change, failed_deletions));
    }

    let route = format!(
        "/repos/{}/{}/issues/comments/{}",
        pr.owner, pr.repo, first.id
    );
    let edited = octocrab
        .patch::<serde_json::Value, _, _>(route, Some(&serde_json::json!({ "body": body })))
        .await;
    let change = match WriteOutcome::of(edited) {
        WriteOutcome::Done => SummaryChange::Updated,
        WriteOutcome::CommentGone => create().await?,
        WriteOutcome::Failed(error) => {
            return Err(error)
                .with_context(|| format!("Failed to update the summary comment on {pr}"));
        }
    };
    Ok((change, failed_deletions))
}

/// Deletes every summary comment `pr.scope` owns.
///
/// Called on a clean (zero-finding) run: this run has nothing to say, but a
/// previous run's summary comment may still be sitting on the pull request
/// claiming otherwise.
async fn delete_summary_comments(
    octocrab: &Octocrab,
    pr: PullRequestRef<'_>,
) -> anyhow::Result<SummaryChange> {
    let existing = find_summary_comments(octocrab, pr).await?;
    for comment in &existing {
        delete_issue_comment(octocrab, pr, comment.id)
            .await
            .with_context(|| format!("Failed to delete a stale summary comment on {pr}"))?;
    }
    Ok(if existing.is_empty() {
        SummaryChange::Absent
    } else {
        SummaryChange::Deleted
    })
}

/// Deletes one issue comment. One that is already gone (HTTP 404) counts as
/// deleted.
async fn delete_issue_comment(
    octocrab: &Octocrab,
    pr: PullRequestRef<'_>,
    comment_id: CommentId,
) -> anyhow::Result<()> {
    let deleted = octocrab
        .issues(pr.owner, pr.repo)
        .delete_comment(comment_id)
        .await;
    match WriteOutcome::of(deleted) {
        WriteOutcome::Done | WriteOutcome::CommentGone => Ok(()),
        WriteOutcome::Failed(error) => Err(error.into()),
    }
}

/// An issue comment that is a summary comment of this run's scope, or one
/// without a scope ([`summary_comment_scope`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SummaryComment {
    id: CommentId,
    body: String,
}

/// How the title line of every summary comment of this tool starts.
const SUMMARY_TITLE: &str = "## pg-migration-lint";

/// The title line of the summary comment of a run with `scope`: the tool's
/// name and, for any scope but the root one, the scope's name, so that a
/// reader of a pull request with several summary comments can tell which
/// is for what.
fn summary_title(scope: &CommentScope) -> String {
    format!("{SUMMARY_TITLE}{}", scope.title_suffix())
}

/// The scope of a summary comment of this tool.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SummaryScope {
    /// A release before scopes existed wrote the comment.
    Unscoped,
    /// The token of the [`CommentScope`] of the run that wrote the comment.
    Scoped(String),
}

/// The scope of `body` when `body` has the exact shape of this tool's
/// summary comment: its first line is [`SUMMARY_TITLE`], alone or followed
/// by a scope's name in parentheses, and it ends with a summary marker
/// that has a scope attribute or no attribute at all. A comment that
/// merely contains the marker, such as a quoted copy or one with text
/// after it, and one whose marker has a form this version does not know,
/// is not the tool's and is never edited or deleted.
fn summary_comment_scope(body: &str) -> Option<SummaryScope> {
    let text = body.trim();
    let title_line = text.lines().next()?;
    let scope_name = title_line.strip_prefix(SUMMARY_TITLE)?;
    let has_title =
        scope_name.is_empty() || (scope_name.starts_with(" (`") && scope_name.ends_with("`)"));
    if !has_title {
        return None;
    }

    let marker_start = text.rfind(SUMMARY_MARKER_START)?;
    let attributes = text[marker_start + SUMMARY_MARKER_START.len()..].strip_suffix(MARKER_END)?;
    match scope::split_scope_attribute(attributes)? {
        (None, "") => Some(SummaryScope::Unscoped),
        (Some(token), "") => Some(SummaryScope::Scoped(token.to_string())),
        _ => None,
    }
}

/// Finds the summary comments `pr.scope` owns by walking every issue
/// comment on the PR: those of the run's own scope, oldest first, and then
/// those without a scope. There is one unless two runs raced each other or
/// a release before scopes existed left its own.
async fn find_summary_comments(
    octocrab: &Octocrab,
    pr: PullRequestRef<'_>,
) -> anyhow::Result<Vec<SummaryComment>> {
    let first_page = octocrab
        .issues(pr.owner, pr.repo)
        .list_comments(pr.number)
        .per_page(LISTING_PAGE_SIZE)
        .send()
        .await
        .with_context(|| format!("Failed to list issue comments on {pr}"))?;

    let comments: Vec<octocrab::models::issues::Comment> = octocrab
        .all_pages(first_page)
        .await
        .with_context(|| format!("Failed to walk paginated issue comments on {pr}"))?;

    let mut owned: Vec<(SummaryScope, SummaryComment)> = comments
        .into_iter()
        .filter_map(|comment| {
            let body = comment.body?;
            let scope = summary_comment_scope(&body)?;
            let summary = SummaryComment {
                id: comment.id,
                body,
            };
            match &scope {
                SummaryScope::Unscoped => Some((scope, summary)),
                SummaryScope::Scoped(token) => {
                    pr.scope.owns(Some(token)).then_some((scope, summary))
                }
            }
        })
        .collect();
    owned.sort_by_key(|(scope, _)| *scope == SummaryScope::Unscoped);
    Ok(owned.into_iter().map(|(_, summary)| summary).collect())
}

/// Builds the summary comment's body: a severity-count table, then a list
/// of every finding that is not shown inline with the reason why (a grouped
/// finding once, naming its other lines), then one `<details>` block per
/// *unique* triggered rule (`rule_ids` is already deduped, so `.explain()`
/// runs once per rule regardless of how many findings it produced), then
/// the [`summary_marker`] of `scope`, whose name the title carries.
///
/// The findings listed are the `summary`-routed ones and, when
/// `inline_failure` is present, the inline-routed ones the failed review
/// did not post, so that every finding is readable in some comment. The
/// failure's error is quoted above them.
///
/// The body is never longer than [`SUMMARY_BODY_MAX_BYTES`]. When the full
/// body is, the rule explanations give way to one docs link per rule; when
/// that is still too long, the finding list is cut after the last finding
/// that fits, most severe first, and a line counts the rest. The table,
/// the error and the marker are always kept.
fn summary_comment_body(
    summary: &[SummaryEntry],
    severity_counts: SeverityCounts,
    rule_ids: &[RuleId],
    inline_failure: Option<InlineFailure<'_>>,
    scope: &CommentScope,
) -> String {
    let header = summary_header(
        scope,
        severity_counts,
        inline_failure.map(|failure| failure.error),
    );
    let footer = format!("{}\n", summary_marker(scope));

    let unposted = inline_failure.map_or(&[][..], |failure| failure.unposted);
    let mut findings: Vec<ListedFinding<'_>> = summary
        .iter()
        .map(|entry| ListedFinding {
            finding: &entry.finding,
            path: &entry.path,
            reason: NotInlineReason::Routed(entry.reason),
        })
        .chain(unposted.iter().map(|entry| ListedFinding {
            finding: &entry.finding,
            path: &entry.path,
            reason: NotInlineReason::InlineReviewFailed,
        }))
        .collect();
    let intro = if unposted.is_empty() {
        "These findings couldn't be anchored to a line in this pull request's diff:"
    } else {
        "These findings are not shown as inline comments:"
    };
    let every_finding = findings_section(intro, &finding_lines(&findings), 0);

    let assemble = |findings: &str, rules: &str| format!("{header}{findings}{rules}{footer}");

    let with_explanations = assemble(&every_finding, &rule_explanations(rule_ids));
    if with_explanations.len() <= SUMMARY_BODY_MAX_BYTES {
        return with_explanations;
    }

    let links = rule_links(rule_ids);
    let with_links = assemble(&every_finding, &links);
    if with_links.len() <= SUMMARY_BODY_MAX_BYTES {
        return with_links;
    }

    findings.sort_by_key(|listed| std::cmp::Reverse(listed.finding.severity));
    let budget = SUMMARY_BODY_MAX_BYTES.saturating_sub(header.len() + links.len() + footer.len());
    assemble(
        &findings_section_within(intro, &finding_lines(&findings), budget),
        &links,
    )
}

/// The part of the summary body above the finding list: the title, the
/// severity-count table and, after a failed inline review, a warning
/// quoting `inline_error` on one line, cut to [`INLINE_ERROR_MAX_CHARS`].
fn summary_header(
    scope: &CommentScope,
    severity_counts: SeverityCounts,
    inline_error: Option<&str>,
) -> String {
    use std::fmt::Write as _;

    let mut header = summary_title(scope);
    header.push_str("\n\n");
    header.push_str("| Severity | Count |\n|---|---|\n");
    let _ = writeln!(header, "| Error | {} |", severity_counts.error);
    let _ = writeln!(header, "| Warning | {} |", severity_counts.warning);
    let _ = writeln!(header, "| Note | {} |", severity_counts.note);
    header.push('\n');

    if let Some(error) = inline_error {
        let error = single_line(error);
        let quoted = match error.char_indices().nth(INLINE_ERROR_MAX_CHARS) {
            Some((cut, _)) => format!("{}...", &error[..cut]),
            None => error,
        };
        let _ = writeln!(
            header,
            "> [!WARNING]\n\
             > Inline review comments could not be posted, so findings inside this \
             pull request's diff are missing from the files view: {}\n",
            markdown::code_span(&quoted),
        );
    }

    header
}

/// A finding the summary comment lists.
#[derive(Debug, Clone, Copy)]
struct ListedFinding<'a> {
    finding: &'a Finding,
    /// The path of its [`InlineEntry`] or [`SummaryEntry`], so the list
    /// names a file as the inline comments do.
    path: &'a str,
    reason: NotInlineReason,
}

/// One markdown list item per finding, each ending in a newline. The
/// finding's path and message hold names from the migrations: the path is
/// written as [`markdown::text`], the message as
/// [`markdown::text_with_code`].
fn finding_lines(findings: &[ListedFinding<'_>]) -> Vec<String> {
    findings
        .iter()
        .map(|listed| {
            let finding = listed.finding;
            let other_lines = also_at_lines(finding.start_line, &finding.additional_locations)
                .map(|also_at| format!(" {also_at}"))
                .unwrap_or_default();
            format!(
                "- **{}** `{}` {}:{}-{} -- {}{other_lines} ({})\n",
                sarif_level(&finding.severity),
                finding.rule_id,
                markdown::text(listed.path),
                finding.start_line,
                finding.end_line,
                markdown::text_with_code(finding.message.runs()),
                listed.reason.describe(),
            )
        })
        .collect()
}

/// The finding list of the summary body: `shown` under a heading and
/// `intro`, then, when `omitted` is not zero, a line saying how many
/// findings the list leaves out and where to read them.
fn findings_section(intro: &str, shown: &[String], omitted: usize) -> String {
    if shown.is_empty() && omitted == 0 {
        return "Every finding landed inline on a line this pull request's diff touches.\n\n"
            .to_string();
    }

    let mut section = String::from("### Findings not shown inline\n\n");
    if !shown.is_empty() {
        section.push_str(intro);
        section.push_str("\n\n");
        section.extend(shown.iter().map(String::as_str));
        section.push('\n');
    }
    match omitted {
        0 => {}
        1 => section.push_str(&omission_notice("1 more finding is")),
        count => section.push_str(&omission_notice(&format!("{count} more findings are"))),
    }
    section
}

fn omission_notice(omitted_findings_are: &str) -> String {
    format!(
        "{omitted_findings_are} not shown here, because this comment would exceed GitHub's \
         size limit. The full list is in the Action log and the SARIF report.\n\n"
    )
}

/// [`findings_section`] with as many of `lines`, from the first on, as keep
/// it within `budget` bytes, and the rest counted as omitted.
fn findings_section_within(intro: &str, lines: &[String], budget: usize) -> String {
    let fits = |shown: usize| {
        findings_section(intro, &lines[..shown], lines.len() - shown).len() <= budget
    };
    let shown = (1..=lines.len())
        .take_while(|&shown| fits(shown))
        .last()
        .unwrap_or(0);
    findings_section(intro, &lines[..shown], lines.len() - shown)
}

/// One `<details>` block per rule holding its full `--explain` text.
fn rule_explanations(rule_ids: &[RuleId]) -> String {
    use std::fmt::Write as _;

    let mut section = String::new();
    if !rule_ids.is_empty() {
        section.push_str("### Rule explanations\n\n");
        for rule_id in rule_ids {
            let _ = writeln!(
                section,
                "<details>\n<summary>{rule_id} -- {}</summary>\n\n{}\n\n</details>\n",
                rule_id.description(),
                rule_id.explain(),
            );
        }
    }
    section
}

/// One list item per rule linking to its section of the published rule
/// docs, for a body the full [`rule_explanations`] would make too long.
fn rule_links(rule_ids: &[RuleId]) -> String {
    use std::fmt::Write as _;

    let mut section = String::new();
    if !rule_ids.is_empty() {
        section.push_str("### Rule explanations\n\n");
        for rule_id in rule_ids {
            let anchor = rule_id.to_string().to_lowercase();
            let _ = writeln!(
                section,
                "- [{rule_id}]({DOCS_BASE_URL}#{anchor}) -- {}",
                rule_id.description(),
            );
        }
        section.push('\n');
    }
    section
}
