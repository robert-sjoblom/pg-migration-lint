# Pull request comments (`github-review`)

`github-review` runs on every push to a pull request. A run reconciles the comments earlier runs left with the findings it has. It does not delete everything and post again, so a thread keeps its replies and its resolved state.

`src/github.rs` has the run, the API clients and the failure handling. `src/github/comments.rs` lists and posts comments and builds the summary comment. `src/github/comments/reconcile.rs` has the markers, keys and matching, and `src/github/comments/scope.rs` the scopes and tokens. What users see is in `docs/github-actions.md`.

## Which comments are the tool's own

A comment is the tool's when its body has the tool's shape. The author isn't looked at, so a changed token or bot identity makes no difference. The body, trimmed, has to start the way the tool's bodies start and end with a hidden marker in a known form.

An inline comment is a top-level review comment that starts with `**error** `, `**warning** ` or `**note** ` and ends with one of:

```text
<!-- pg-migration-lint:inline scope={token} key={key} -->
<!-- pg-migration-lint:inline key={key} -->
<!-- pg-migration-lint:inline -->
```

Only the first form is written. The other two are read so that comments of older releases are still found. `{key}` is ASCII letters, digits and `-`.

A summary comment is an issue comment whose first line is `## pg-migration-lint`, alone or followed by `` (`{scope name}`) ``, and that ends with `<!-- pg-migration-lint:summary scope={token} -->` or `<!-- pg-migration-lint:summary -->`.

Everything else is left alone: a reply, a quoted copy, a comment with text after the marker or before the badge, and a marker in a form this version does not know (another attribute, another attribute order, a scope without a key). A later version may have written that marker.

A comment someone copies whole and unquoted as a new top-level comment can't be told from the tool's own.

`<!-- pg-migration-lint:inline-resolved -->` marks a comment whose finding is gone and whose thread has replies. It is not an inline marker, so later runs ignore the comment.

## Scope

Several runs can lint one pull request, such as one job per service. Every marker a run writes names the run's scope. A run reconciles the comments of its own scope and the comments without a scope. A comment of another scope is never matched, edited, deleted or counted. Two runs with the same scope are the same owner.

The scope is the first of these that applies (`CommentScope::of_run`):

1. `--comment-scope`, unless blank. Runs of whitespace count as one space.
2. The path of the `--config` file relative to the repository root, unless it is `pg-migration-lint.toml` in the working directory.
3. The working directory relative to the repository root. `.` at the root.

The config path is used as written, made absolute and cleaned of `.` and `dir/..`. The config file itself is never resolved as a symlink, so two services that link `lint.toml` to one shared file are two scopes. A config file or working directory outside the repository root gives an absolute path as scope, with a stderr warning, because another runner won't get the same one.

A marker spells the scope as a token. ASCII letters, digits, `.`, `_`, `/` and `-` stand for themselves. Every other byte is `%XX`. A `-` right after another `-` is `%2D` too, so a token never holds `--` and can't end the HTML comment early. Scopes are compared by token. A token is at most 200 bytes. An explicit scope with a longer token is an error (exit 2). A derived one is cut to its first 183 bytes, `.`, and the FNV-1a 64 hash of the whole token as 16 hex digits.

A comment without a scope goes to whichever run lists it first. If one of that run's findings takes it, the edit gives it the run's scope. If none does, it is treated as a comment whose finding is gone.

## The key of a finding

The key is `{rule id}-{hash}`. The hash is FNV-1a 64, as 16 hex digits, over three texts, each followed by a zero byte: the rule id, the file's path as GitHub spells it, and the message of the statement the comment is anchored at.

FNV-1a is implemented in `scope.rs` because a key written by one release has to be read by every later one. `std`'s hasher makes no such promise. Changing the hash input orphans every comment on every open pull request.

The message goes in with the names it quotes, so findings on different objects have different keys. A line number in the message does not: `line 12`, with `line` as a word of its own, is hashed as `line #`. PGM003 names another statement's line that way, and that line moves when lines above it change.

Not in the key: the finding's own line, its severity, and the other lines of a grouped finding. A group's key is that of its first statement in the diff.

## Matching comments to findings

`plan_inline_comments` is pure. It gets the tool's comments and the run's inline findings and returns what to keep, edit, delete, mark resolved and post.

A finding can take a comment on its file whose `line` is within the finding's statement (start line through end line) and that is not outdated. GitHub moves a live comment's `line` with the diff, so the comment of an unchanged finding is still on its statement. A comment is never moved.

Several findings can share a key, so matching runs in passes from best fit to worst, each pass over every finding that has no comment yet:

1. A comment whose body is already the one this run would write. First on the anchor line, then anywhere in the statement.
2. A comment with the finding's key and another body. Same two places.
3. A comment without a key whose body is what an older release would have written for the finding. Same two places.

When one pass could give a finding several comments, one with the run's scope goes before one without a scope, then one with replies, then the one listed first. Of two identical comments the one nobody replied to is the one deleted.

What happens next:

- Matched, same body: nothing is sent.
- Matched, other body: the comment is edited in place. That covers a changed line number in the message, changed other lines of a group, a severity override and a marker without a scope or key.
- No match: the finding gets a new comment on its anchor line. All new comments go in one review with `event: COMMENT` and no body. No new findings, no review.
- A comment no finding took: deleted when its thread has no replies. With replies it is edited to `_pg-migration-lint no longer reports this finding here._`, the old text quoted, and the resolved marker.
- An outdated comment has no `line`, so no finding takes it.
- The path is part of the key, so a renamed file gets new comments and the old ones go.

The tool never resolves or reopens a thread.

## The summary comment

There is one issue comment per scope. The title is `## pg-migration-lint` for the scope `.` and ``## pg-migration-lint (`{scope}`)`` for any other, with a backtick in the scope shown as `'`. It is created when the scope owns none, and edited when its body differs after trimming and line-ending cleanup. When the scope owns several, the oldest of the run's own scope is kept, or the oldest without a scope when none has it, and the rest are deleted. A run with no findings deletes the ones its scope owns. The body is kept under 60,000 bytes by dropping the rule explanations first.

A run whose writes all went through leaves nothing to do. A second run with the same findings sends no write request.

## What GitHub does

Measured on a pull request on 2026-12-13. The matching depends on each of these.

- A live comment's `line` follows later pushes. Comments posted on lines 2 and 4 read `line` 4 and 6 after two lines were inserted above them. `original_line` kept 2 and 4.
- The `line` values and the pull request's head commit changed together. In one timing, 1.2 s after a push both were old, and at 2.6 s both were new. A comment's `line` moved no later than the head did.
- A comment whose own line was changed is outdated and its `line` is `null`.
- A reply's `in_reply_to_id` is the id of the thread's top-level comment, also for a reply to a reply. So a thread has replies when any comment names its top-level comment there.
- A review with event `COMMENT`, `comments` and no `body` is accepted. GitHub's API documentation says a body is required, so the code sends the review once more with the body `pg-migration-lint findings` if it gets a 422.

## Failures

- Editing or deleting a comment that is already gone (404) counts as done. A finding whose comment was to be edited gets a new comment in the review. A summary comment that was to be edited is created again.
- Any other failure to edit or delete one inline comment, or to delete a duplicate summary comment, gets a stderr warning and the run goes on.
- When the review can't be submitted the run goes on. The summary comment quotes the error and lists the findings that got no comment.
- A failure to list comments, to create or edit the summary comment, or to delete it on a clean run ends the posting. On 403 (a fork's read-only token, or a rate limit) the run warns, prints each finding as a workflow annotation and exits by `--fail-on`. Any other status is a tool error (exit 2).
- Requests answered with 5xx or 429, or whose connection fails, are sent again only when a repeat changes nothing: `GET`, `PATCH`, `DELETE`. Up to three more times, at once. The two `POST`s are sent once, because GitHub may have created the review or comment before it answered with the error. `ApiClients` has one client for each policy because `octocrab` fixes the retry policy per client.

The exit code does not depend on what was posted.

## Limitations

- Two jobs with the same scope remove each other's comments where their findings differ. Matrix legs that lint one directory with one config file need a `--comment-scope` each.
- Two runs of one scope at the same time can both post a comment for a finding and both create a summary comment. The next run keeps one of each. A run of an older push that writes last leaves its comments until the next run.
- Liquibase: statements of different changesets in one changelog file can share lines, because a statement's line in an XML changelog is counted from the changeset's line. Comments are found again by line, so a comment can be edited to the text of another changeset's finding with the same key, or be deleted and posted again.
- When two findings with one key have statements that share a line, and a comment sits on that line and on the anchor line of neither, the finding listed first takes it.
- Nothing waits for a rate limit. A request answered with 403 is not sent again.
- A submitted review can't be deleted. Reviews with a body that older releases submitted stay in the timeline.
