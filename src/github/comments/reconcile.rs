//! Decides what a run does with the inline review comments an earlier run
//! left on the pull request: which stay, which get a new body, which go,
//! and which findings need a new comment.
//!
//! Pure (no I/O): [`super::post_comments`] lists the comments, asks
//! [`plan_inline_comments`] and carries the plan out.
//!
//! A comment is this tool's own when its body has the exact shape the tool
//! writes ([`InlineMarker::parse`]): it starts with a severity badge and
//! ends with a hidden marker in a form this version knows. The marker
//! carries the finding's [`finding_key`], which leaves out the line, so a
//! finding keeps its comment, and with it the thread's replies and resolved
//! state, when lines above it are added or removed.
//!
//! The marker also carries the [`CommentScope`] of the run that wrote it.
//! A run plans only for the comments of its own scope and for those
//! without one; a comment of another scope belongs to another run on the
//! same pull request and is not in the plan at all.

use octocrab::models::CommentId;
use pg_migration_lint::neutralise::markdown;
use pg_migration_lint::output::{also_at_lines, sarif_level};

use super::super::filter::InlineEntry;
use super::scope::{CommentScope, fnv1a_64, split_scope_attribute};

const INLINE_MARKER_START: &str = "<!-- pg-migration-lint:inline";
const KEY_ATTRIBUTE: &str = " key=";
const MARKER_END: &str = " -->";

/// The marker of an inline comment that a release before finding keys
/// posted.
pub(super) const UNKEYED_INLINE_MARKER: &str = "<!-- pg-migration-lint:inline -->";

/// The marker of a comment whose finding is gone but whose thread has
/// replies. It is not an inline marker, so later runs leave the comment
/// alone.
pub(super) const RESOLVED_MARKER: &str = "<!-- pg-migration-lint:inline-resolved -->";

/// What the hidden marker of a live inline comment says about its run and
/// its finding. [`UNKEYED_INLINE_MARKER`] has neither field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InlineMarker {
    /// The token of the [`CommentScope`] of the run that wrote the comment,
    /// or `None` for a comment from before scopes existed.
    pub(super) scope: Option<String>,
    /// The [`finding_key`] of the finding the comment was posted for, or
    /// `None` for a comment from before keys existed.
    pub(super) key: Option<String>,
}

impl InlineMarker {
    fn of(scope: &CommentScope, entry: &InlineEntry) -> Self {
        Self {
            scope: Some(scope.token().to_string()),
            key: Some(finding_key(entry)),
        }
    }
}

/// How every inline comment body of this tool starts: the badge of one of
/// the three SARIF levels.
const LEVEL_BADGES: [&str; 3] = ["**error** ", "**warning** ", "**note** "];

impl InlineMarker {
    /// The marker of `body` when `body` is a live inline comment of this
    /// tool: it starts with a severity badge and ends with an inline marker
    /// in a form this version writes or an earlier one wrote.
    ///
    /// Anything else is not the tool's comment and is never edited or
    /// deleted: a quoted copy (it starts with `> `), a comment with text
    /// after the marker, and a marker with an attribute, a scope without a
    /// key, or a scope or key shape this version does not know, which a
    /// later version may have written.
    pub(super) fn parse(body: &str) -> Option<Self> {
        let starts_with_badge = LEVEL_BADGES
            .iter()
            .any(|badge| body.trim_start().starts_with(badge));
        marker_span(body)
            .filter(|_| starts_with_badge)
            .map(|(marker, _)| marker)
    }
}

/// The inline marker that ends `body` and the byte range from its start to
/// the end of `body`.
fn marker_span(body: &str) -> Option<(InlineMarker, std::ops::Range<usize>)> {
    let text = body.trim_end();
    let start = text.rfind(INLINE_MARKER_START)?;
    let attributes = text[start + INLINE_MARKER_START.len()..].strip_suffix(MARKER_END)?;
    if attributes.is_empty() {
        let unkeyed = InlineMarker {
            scope: None,
            key: None,
        };
        return Some((unkeyed, start..body.len()));
    }
    let (scope, after_scope) = split_scope_attribute(attributes)?;
    let key = after_scope.strip_prefix(KEY_ATTRIBUTE)?;
    let is_key = !key.is_empty()
        && key
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-');
    let marker = InlineMarker {
        scope: scope.map(str::to_string),
        key: Some(key.to_string()),
    };
    is_key.then_some((marker, start..body.len()))
}

/// What identifies an inline finding from one run to the next: its rule,
/// the path GitHub knows its file by, and the message of the statement the
/// comment is anchored at, names and all, so findings on different objects
/// have different keys. The finding's line and severity are left out, and a
/// line number the message itself holds is read as [`LINE_PLACEHOLDER`]
/// ([`with_line_numbers_as_placeholder`]), so a shifted line or a changed
/// severity override keeps the key.
///
/// The message is hashed with [`fnv1a_64`], not with `std`'s hasher: a key
/// written by one release has to be read by every later one.
pub(super) fn finding_key(entry: &InlineEntry) -> String {
    let rule_id = entry.finding.rule_id.to_string();
    let message = with_line_numbers_as_placeholder(entry.finding.message.as_str());
    let hash = fnv1a_64(
        [
            rule_id.as_bytes(),
            entry.path.as_bytes(),
            message.as_bytes(),
        ]
        .into_iter()
        .flat_map(|part| part.iter().copied().chain(std::iter::once(0))),
    );
    format!("{rule_id}-{hash:016x}")
}

const LINE_NUMBER_PREFIX: &str = "line ";
const LINE_PLACEHOLDER: char = '#';

/// `message` with the digits of every `line <digits>` replaced by one
/// [`LINE_PLACEHOLDER`], where `line` is a word of its own. That is how a
/// rule message names another statement's line (PGM003: `The COMMIT on line
/// 12`), which changes when lines above it are added or removed while the
/// finding stays the same. No other number is touched: a digit in a name or
/// a type is part of what the finding is about.
fn with_line_numbers_as_placeholder(message: &str) -> String {
    let mut normalized = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(found) = rest.find(LINE_NUMBER_PREFIX) {
        let after_prefix = found + LINE_NUMBER_PREFIX.len();
        let is_own_word = !normalized
            .chars()
            .chain(rest[..found].chars())
            .next_back()
            .is_some_and(|before| before.is_alphanumeric() || before == '_');
        let digits = rest[after_prefix..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        normalized.push_str(&rest[..after_prefix]);
        if is_own_word && digits > 0 {
            normalized.push(LINE_PLACEHOLDER);
            rest = &rest[after_prefix + digits..];
        } else {
            rest = &rest[after_prefix..];
        }
    }
    normalized.push_str(rest);
    normalized
}

/// Builds one inline review comment's body: a severity badge, the finding's
/// message, its rule id, for a grouped finding a paragraph naming the lines
/// of its other statements, and the hidden marker with the run's `scope`
/// and the finding's key. The rule's explanation is in the summary comment,
/// once per rule. The message holds names from the migrations and is
/// written as [`markdown::text_with_code`]; the key is of the message as
/// the rule gave it.
///
/// The badge is [`sarif_level`], the vocabulary of the summary comment's
/// severity table, so the two never disagree on what counts as an error.
pub(super) fn inline_comment_body(entry: &InlineEntry, scope: &CommentScope) -> String {
    let marker = format!(
        "{INLINE_MARKER_START}{}{KEY_ATTRIBUTE}{}{MARKER_END}",
        scope.marker_attribute(),
        finding_key(entry)
    );
    let message = markdown::text_with_code(entry.finding.message.runs());
    inline_comment_body_of(entry, &message, &marker)
}

/// Releases before finding keys showed no part of a message as code.
fn unkeyed_inline_comment_body(entry: &InlineEntry) -> String {
    let message = markdown::text(entry.finding.message.as_str());
    inline_comment_body_of(entry, &message, UNKEYED_INLINE_MARKER)
}

fn inline_comment_body_of(entry: &InlineEntry, message_as_markdown: &str, marker: &str) -> String {
    let finding = &entry.finding;
    let other_lines = also_at_lines(finding.start_line, &finding.additional_locations)
        .map(|also_at| format!("{also_at}\n\n"))
        .unwrap_or_default();
    format!(
        "**{}** {message_as_markdown} ({})\n\n{other_lines}{marker}",
        sarif_level(&finding.severity),
        finding.rule_id,
    )
}

/// The body that replaces `body` when its finding is gone and the thread
/// has replies: a line saying so, the old text quoted, and
/// [`RESOLVED_MARKER`] in place of the inline marker.
fn resolved_comment_body(body: &str) -> String {
    let without_marker = match marker_span(body) {
        Some((_, marker)) => &body[..marker.start],
        None => body,
    };
    let quoted: String = without_marker
        .trim()
        .lines()
        .map(|line| format!("> {line}\n"))
        .collect();
    format!(
        "_pg-migration-lint no longer reports this finding here._\n\n{quoted}\n{RESOLVED_MARKER}"
    )
}

/// A top-level review comment on the pull request that is this tool's own
/// ([`InlineMarker::parse`]).
#[derive(Debug, Clone)]
pub(super) struct ExistingComment {
    pub(super) id: CommentId,
    pub(super) path: String,
    /// The line of the current diff the comment sits on, or `None` when
    /// GitHub shows it as outdated.
    pub(super) line: Option<u64>,
    pub(super) body: String,
    pub(super) marker: InlineMarker,
    /// Whether anyone replied in the comment's thread.
    pub(super) has_replies: bool,
}

/// What one run does to the pull request's inline comments.
#[derive(Debug, Default)]
pub(super) struct InlinePlan<'a> {
    /// How many comments stay exactly as they are.
    pub(super) kept: usize,
    /// Comments whose finding is still reported but whose body is not the
    /// one this run would write.
    pub(super) update: Vec<CommentUpdate<'a>>,
    /// Comments whose finding is gone and whose thread has no replies.
    pub(super) delete: Vec<CommentId>,
    /// Comments whose finding is gone and whose thread has replies, with
    /// the body that says so.
    pub(super) mark_resolved: Vec<(CommentId, String)>,
    /// Findings that have no comment yet.
    pub(super) post: Vec<&'a InlineEntry>,
}

/// A comment to edit in place for a finding that is still reported.
#[derive(Debug)]
pub(super) struct CommentUpdate<'a> {
    pub(super) id: CommentId,
    pub(super) body: String,
    /// The finding, which needs a new comment when this one turns out to
    /// be gone.
    pub(super) entry: &'a InlineEntry,
}

/// A finding of this run and the existing comment it takes, if any.
struct WantedComment<'a> {
    entry: &'a InlineEntry,
    body: String,
    marker: InlineMarker,
    /// The body an earlier release, which wrote no key, gave the finding.
    unkeyed_body: String,
    comment: Option<usize>,
}

impl WantedComment<'_> {
    /// Whether `line` is one of the lines of the statement the finding is
    /// reported on. The comment was posted on the anchor line of its day,
    /// which a later push can move within the statement, while the comment
    /// stays where it is.
    fn statement_holds(&self, line: u64) -> bool {
        let finding = &self.entry.finding;
        usize::try_from(line)
            .is_ok_and(|line| (finding.start_line..=finding.end_line).contains(&line))
    }

    fn is_anchored_at(&self, line: u64) -> bool {
        usize::try_from(line).is_ok_and(|line| line == self.entry.anchor_line)
    }
}

/// How well a comment has to fit a finding for one matching pass to hand it
/// over. The passes run in this order, each over every finding that still
/// has no comment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    /// The comment already has the body this run would write.
    SameBody,
    /// The comment has the finding's key and another body: the finding's
    /// message or other lines changed, or the comment has no scope yet.
    SameKey,
    /// The comment has no key and the body an earlier release would have
    /// written for the finding.
    UnkeyedSameBody,
}

impl Fit {
    fn holds(self, comment: &ExistingComment, wanted: &WantedComment<'_>) -> bool {
        match self {
            Self::SameBody => {
                comment.marker == wanted.marker && same_text(&comment.body, &wanted.body)
            }
            Self::SameKey => comment.marker.key == wanted.marker.key,
            Self::UnkeyedSameBody => {
                comment.marker.key.is_none() && same_text(&comment.body, &wanted.unkeyed_body)
            }
        }
    }
}

/// Where in the finding's statement a matching pass looks for a comment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    AnchorLine,
    WholeStatement,
}

/// Matches `existing` comments to the `inline` findings of this run.
///
/// Only the comments `scope` owns take part: those of the run's own scope
/// and those without one. A comment of another scope is another run's. It
/// is not matched, counted, edited or deleted, whatever this run reports.
/// A comment without a scope that a finding takes is edited, which gives
/// it the run's scope, so that no other run takes it afterwards.
///
/// A finding takes a comment on its path whose line lies in the finding's
/// statement and that is not outdated. GitHub moves a comment's line along
/// with the diff, so the comment of an unchanged finding is on the lines
/// of its statement, and a comment on any other line belongs to another
/// statement: several findings of a file can have one key, and an edit
/// changes a comment's text but never its line.
///
/// Several findings of one statement can have one key too, so the passes
/// go from the best fit to the worst, each over all findings: the comment
/// that already has the finding's body, on the anchor line and then
/// elsewhere in the statement; the comment with the finding's key, in the
/// same two places; the unkeyed comment with the body an earlier release
/// would have written, again in the same two places. Among the comments
/// one pass can hand a finding, one that already has the run's scope goes
/// before one without a scope, and then one whose thread has replies goes
/// first, so that of two identical comments the bare one is the one
/// deleted.
///
/// A matched comment is kept when its body is already the one this run
/// would write and updated otherwise; it is never moved. A finding without
/// a match gets a new comment. Every comment no finding took, outdated
/// ones included, is deleted, or marked resolved when its thread has
/// replies.
pub(super) fn plan_inline_comments<'a>(
    existing: &[ExistingComment],
    inline: &'a [InlineEntry],
    scope: &CommentScope,
) -> InlinePlan<'a> {
    let existing: Vec<&ExistingComment> = existing
        .iter()
        .filter(|comment| scope.owns(comment.marker.scope.as_deref()))
        .collect();
    let mut wanted: Vec<WantedComment<'a>> = inline
        .iter()
        .map(|entry| WantedComment {
            entry,
            body: inline_comment_body(entry, scope),
            marker: InlineMarker::of(scope, entry),
            unkeyed_body: unkeyed_inline_comment_body(entry),
            comment: None,
        })
        .collect();
    let mut taken = vec![false; existing.len()];

    let passes = [
        (Fit::SameBody, Place::AnchorLine),
        (Fit::SameBody, Place::WholeStatement),
        (Fit::SameKey, Place::AnchorLine),
        (Fit::SameKey, Place::WholeStatement),
        (Fit::UnkeyedSameBody, Place::AnchorLine),
        (Fit::UnkeyedSameBody, Place::WholeStatement),
    ];
    for (fit, place) in passes {
        for wanted in wanted.iter_mut().filter(|wanted| wanted.comment.is_none()) {
            let found = existing
                .iter()
                .enumerate()
                .filter(|(position, comment)| {
                    !taken[*position]
                        && comment.path == wanted.entry.path
                        && comment.line.is_some_and(|line| match place {
                            Place::AnchorLine => wanted.is_anchored_at(line),
                            Place::WholeStatement => wanted.statement_holds(line),
                        })
                        && fit.holds(comment, wanted)
                })
                .min_by_key(|(position, comment)| {
                    (
                        comment.marker.scope.is_none(),
                        !comment.has_replies,
                        *position,
                    )
                })
                .map(|(position, _)| position);
            if let Some(position) = found {
                taken[position] = true;
                wanted.comment = Some(position);
            }
        }
    }

    let mut plan = InlinePlan::default();
    for wanted in wanted {
        match wanted.comment.map(|position| existing[position]) {
            Some(comment) if same_text(&comment.body, &wanted.body) => plan.kept += 1,
            Some(comment) => plan.update.push(CommentUpdate {
                id: comment.id,
                body: wanted.body,
                entry: wanted.entry,
            }),
            None => plan.post.push(wanted.entry),
        }
    }

    for (comment, _) in existing.iter().zip(&taken).filter(|(_, taken)| !**taken) {
        if comment.has_replies {
            plan.mark_resolved
                .push((comment.id, resolved_comment_body(&comment.body)));
        } else {
            plan.delete.push(comment.id);
        }
    }

    plan
}

/// Whether two comment bodies are the same text, whatever GitHub did to
/// line endings and to whitespace at either end when it stored one of them.
pub(super) fn same_text(left: &str, right: &str) -> bool {
    left.trim().replace("\r\n", "\n") == right.trim().replace("\r\n", "\n")
}
