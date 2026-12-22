---
layout: default
title: GitHub Actions Integration
---
{% raw %}
# GitHub Actions Integration

pg-migration-lint ships as a GitHub Action, `robert-sjoblom/pg-migration-lint@v3`. It lints the migration files a pull request changes and posts the findings as inline review comments. The same run writes a SARIF report. You can upload that to GitHub Code Scanning if you want.

## The GitHub Action

Copy this file to `.github/workflows/migration-lint.yml` in your repository:

```yaml
name: PostgreSQL Migration Lint

on:
  pull_request:

permissions:
  contents: read
  pull-requests: write

concurrency:
  group: migration-lint-${{ github.event.pull_request.number }}
  cancel-in-progress: true

jobs:
  lint-migrations:
    runs-on: ubuntu-latest
    timeout-minutes: 15
    steps:
      - name: Checkout PR head
        uses: actions/checkout@v7
        with:
          ref: ${{ github.event.pull_request.head.sha }}
          persist-credentials: false

      - name: Lint changed migrations
        uses: robert-sjoblom/pg-migration-lint@v3
        with:
          fail-on: major
```

### What each part does

- **`on: pull_request`.** The action needs a pull request event. It takes the pull request's number from the event. On an event without one, such as `push`, `merge_group` or `workflow_dispatch`, it fails with exit code 2. To lint on those events, run the binary yourself. See [Alternative: run the binary without the Action](#alternative-run-the-binary-without-the-action). That workflow runs on `pull_request` as well. For another event, change `on:` and the base its `git diff` step compares with. `github.base_ref` is empty outside a pull request.

- **`runs-on: ubuntu-latest`.** The action installs the Linux x86_64 release binary, so it needs a Linux x86_64 runner. On a macOS, Windows or ARM runner it stops with an error. The download step is a bash script that uses `gh`, `tar` and `sha256sum`. GitHub-hosted runners have them. On a self-hosted runner or in a container, install them first.

- **`permissions:`** `pull-requests: write` lets the action post review comments. A `permissions:` block sets every scope it doesn't list to `none`, so `contents: read` has to be listed too, or `actions/checkout` can't read a private repository.

- **`concurrency:`** Cancels a run when a newer push to the same pull request has superseded it, so two quick pushes don't race each other. If such a race leaves a duplicate summary comment, the next run removes it.

- **`ref: ${{ github.event.pull_request.head.sha }}`.** Checks out the pull request's head commit. By default `actions/checkout` checks out the merge commit. With the head commit, the line numbers of the comments match the files GitHub shows. The default shallow clone is enough, because the action gets the list of changed files from the GitHub API and not from `git diff`.

- **`timeout-minutes: 15` and `persist-credentials: false`.** The pull request chooses the files the job reads, so the job has a time limit and `actions/checkout` doesn't keep its token for the rest of the job. With `persist-credentials` left on, `actions/checkout` up to v5 keeps the token in `.git/config`. From v6 on it keeps it in a file under `$RUNNER_TEMP` that `.git/config` points to. The action doesn't need those credentials. See [Linting pull requests from forks](security#linting-pull-requests-from-forks).

- **`fail-on: major`.** The step fails when a finding has Major severity or higher. That blocks the pull request when branch protection requires the check. Without the input the threshold is `critical`.

`@v3` follows the newest 3.x release. You get fixes and new rules without editing the workflow, so a pull request can get new findings with no change on your side. To upgrade on your own schedule, pin a release tag, like `@v3.0.0`, or its commit SHA. [Which release each ref installs](#which-release-each-ref-installs) has every case. The [releases page](https://github.com/robert-sjoblom/pg-migration-lint/releases) lists the releases.

The `v3` tag itself can lag behind a release for a while, when the release workflow can't move it and the tag has to be moved by hand. The binary still comes from the newest 3.x release.

### Which release each ref installs

The ref after `@` chooses the release whose binary the action installs.

| Ref | Release installed |
|---|---|
| `@v3` (a major version) | The newest published release of that major that has the binary and its `.sha256`, and with `bridge: true` the JAR and its `.sha256` too. For some minutes after a release that's the release before it. The first release of a major has none before it, so until its files are uploaded the step fails. The only ref that follows new releases. |
| `@v3.0.0` (an exact tag) | Exactly that release. |
| a commit SHA | Exactly the release that `[package]` `version` in the `Cargo.toml` at that commit names. For the commit of a release tag it is the tag's own release. |
| a branch, such as `@main` | The release its `Cargo.toml` names, which is the last release made from the branch. It is not a build of the branch. |

So a commit SHA pins the action's code and the binary together. Nothing changes until the SHA does. [What a commit SHA pins](#what-a-commit-sha-pins) has the details.

```yaml
      - name: Lint migrations
        uses: robert-sjoblom/pg-migration-lint@<commit SHA of the v3.0.0 tag> # v3.0.0
```

Replace the placeholder with the full SHA of the commit the tag points to. `git ls-remote https://github.com/robert-sjoblom/pg-migration-lint refs/tags/v3.0.0` prints it, and the release page links to the commit.

Dependabot and Renovate, when enabled for GitHub Actions, open a pull request that moves such a pin to each new release. They keep the `# vX.Y.Z` comment up to date. A pin-update pull request can be opened in the minutes after a release, before its assets are uploaded. It then fails once with the run-again message. Renovate's `minimumReleaseAge` avoids that.

Every release commit updates the version in `Cargo.toml` and nothing else changes it, so a commit between two releases installs the earlier one. For a full commit SHA the run names the release in a line of the job log. For a branch or any other such ref it prints a notice that names the release and says that it's not a build of the ref. In the minutes after a release commit is merged, its release or its binary may not be published yet. The run then fails and says to run the job again. That holds for action code from 3.0.0 on. The action code of v2.17.0 installs the newest 2.x release for a commit SHA or a branch, so set the `version` input with it. The action code of v2.16.x fails for a commit SHA while the latest release is a 3.x one. Use `@v2` or an exact tag there.

The `version` input chooses the release whatever the ref is. The action installs exactly that release and fails when it doesn't exist. The action code and the binary then come from different releases, so keep `version` on the same major version as the action code.

The `version` input exists from v2.17.0 on. Action code from an older release, tag or commit doesn't know it. The run only warns about an unexpected input and installs the release its ref leads to. For a commit SHA it looks up the newest release of any major version, and fails when that's a 3.x release. The oldest release `version` accepts is v2.16.0, the first whose binary has the `github-review` subcommand the action runs.

### What a commit SHA pins

From v3.0.0 on a commit SHA pins more than the action's code. It pins the bytes of the binary too, and of the bridge JAR with `bridge: true`.

The commit of a release holds the SHA-256 of that release's files in `release-checksums.txt`. The file is committed in the release pull request, together with the build of the files and before the release exists. The release workflow publishes only files that have those hashes. The action verifies what it downloads against the file whenever the release it installs is the one the file names.

| The action is pinned to | Verified against |
|---|---|
| the commit SHA of a release, or a later commit before the next release | `release-checksums.txt` in that commit |
| an exact release tag, such as `@v3.0.0` | `release-checksums.txt` in the tag's commit |
| `@v3`, while the tag is on the newest v3 release | `release-checksums.txt` in the tag's commit |
| `@v3` in the minutes after a newer release, before the tag has moved | the `.sha256` assets of the newer release |
| anything, with `version:` naming another release than the commit's own | the `.sha256` assets of that release |
| a commit older than v3.0.0, which has no `release-checksums.txt` | the `.sha256` assets of the release |
| a commit SHA or a branch whose `Cargo.toml` names one release, or an exact release tag, while the commit's `release-checksums.txt` is for another release, without `version:` | nothing: the step fails |

The last row is a commit that isn't the commit of a release whose files were built, such as the branch of the release pull request. The error says to pin a release tag, the commit SHA of one or a major version tag, or to set `version:`.

A release asset that was replaced after the release doesn't have the committed hash any more. The step fails and installs nothing. The `.sha256` assets of a release can't give you that. Whoever can replace an asset can replace its `.sha256` too, so they guard against a damaged download only. Only a commit SHA is immutable. A tag can be moved, and the committed file is then the one in the commit the tag was moved to.

The job log says which one a run used, in a line that starts with `pg-migration-lint: release vX.Y.Z is verified against`. A `release-checksums.txt` that is present but can't be read fails the step. The action never falls back to the `.sha256` assets because of it.

The pin doesn't cover everything. The committed hashes say which files the release workflow built. They don't say that those files are good. You still trust:

- GitHub (its runners, and the store that keeps the files between build and release)
- the release workflow and its scripts
- the build's inputs
- the contents of the release pull request's branch at build time

Of the build's inputs only the Maven container image the JAR is built in is pinned to a hash. The others aren't. Those are the stable Rust toolchain of the day, `musl-tools` from apt, and the crates and Maven dependencies. Crates are held to `Cargo.lock`. The build isn't reproducible, so the hashes can't be checked by building the tag again.

### Inputs

| Input | Default | Description |
|---|---|---|
| `github-token` | `${{ github.token }}` | Token for GitHub API calls (fetching changed files, posting comments) and for downloading the action's own release binary. Usually fine to leave at its default. |
| `working-directory` | `.` | Directory to run pg-migration-lint from, relative to the repository root. |
| `config-path` | _(none)_ | Path to a `pg-migration-lint.toml` config file, passed through as `--config`. A path that doesn't exist fails the run (exit 2). Without the input the linter reads `pg-migration-lint.toml` in the working directory, and uses the built-in defaults when that file isn't there. |
| `fail-on` | _(tool default: `critical`)_ | Severity threshold passed through as `--fail-on`: `critical`, `major`, `minor`, `info`, `none`. |
| `comment-scope` | _(where the run lints)_ | Names the comments this run owns on the pull request, passed through as `--comment-scope`. A run edits and deletes only the comments of its own scope. Without it the scope is the `config-path` file when one is given and the `working-directory` otherwise, relative to the repository root. Set it when two jobs on one pull request have the same `working-directory` and `config-path`. See [Several jobs on one pull request](#several-jobs-on-one-pull-request). Exists from v3.0.0 on. An older binary rejects the flag, so leave the input unset with one. |
| `version` | _(chosen by the action ref)_ | Release whose binary the action runs, written `v3.0.0` or `3.0.0`. The action installs exactly that release. It fails when the release doesn't exist, or has no binary or no checksum for it. Any other value, such as `v3` or `latest`, is an error. So is any release older than v2.16.0. Without the input the ref the action is pinned to chooses the release. Then `@v3` follows the newest v3.x.y release, an exact tag and a commit SHA install exactly their own release, and a branch installs the release its `Cargo.toml` names. Exists from v2.17.0 on. Older action code ignores it. |
| `bridge` | `false` | `true` also installs the Liquibase bridge JAR of the same release as the binary. The JAR is verified like the binary. The check is against the checksums committed with the action when they are for that release, and against the release's `liquibase-bridge.jar.sha256` otherwise. `true` also sets `PG_MIGRATION_LINT_BRIDGE_JAR` to the JAR's path for the rest of the job, so the linter finds it without a `bridge_jar_path` in the config file. A JAR that can't be verified fails the step and nothing is installed. So does a release older than v3.0.0. `false` downloads no JAR, and so does an empty value. Any other value is an error. Exists from v3.0.0 on. Older action code ignores it. See [Liquibase](#liquibase-changelogs). |

### Outputs

| Output | Description |
|---|---|
| `exit-code` | Exit code of the linter: 0 = no findings at or above the threshold, 1 = findings at or above the threshold. On exit code 2 (a tool or configuration error) this output is empty. |
| `findings-count` | Total number of findings. Repeated findings grouped into one (see [Repeated findings](#repeated-findings)) count once. |

### Liquibase changelogs

If your migrations are Liquibase changelogs, set `bridge: true`. The action then installs the bridge JAR along with the binary, from the same release, so the two always match and the workflow needs no download step and no second version number.

```yaml
name: PostgreSQL Migration Lint

on:
  pull_request:

permissions:
  contents: read
  pull-requests: write

concurrency:
  group: migration-lint-${{ github.event.pull_request.number }}
  cancel-in-progress: true

jobs:
  lint-migrations:
    runs-on: ubuntu-latest
    timeout-minutes: 15
    steps:
      - name: Checkout PR head
        uses: actions/checkout@v7
        with:
          ref: ${{ github.event.pull_request.head.sha }}
          persist-credentials: false

      - name: Lint changed migrations
        uses: robert-sjoblom/pg-migration-lint@v3
        with:
          bridge: true
          fail-on: major
```

The config file is `pg-migration-lint.toml` at the root of the repository. It needs `strategy = "liquibase"` and the master changelog. The [Liquibase quick start](liquibase#quick-start) has the file and the Spring Boot layout.

The bridge is the only Liquibase loader, so a bridge that can't run fails the run (exit 2), and nothing has to be set for that. The linter never starts a `liquibase` binary, and the action installs none. Without `bridge: true`, without a `liquibase.bridge_jar_path` in the config file that names a JAR of your own, and without a JAR at the default path (see [Which JAR is used](liquibase#which-jar-is-used)), a Liquibase project fails with `Bridge JAR not found at: <path>`, followed by the advice to set `bridge: true`. The `update-sql` and `auto` strategies of 2.x were removed in 3.0. See [Upgrading from update-sql or auto](liquibase#upgrading-from-update-sql-or-auto).

How it fits together:

- **The JAR is verified.** The action downloads `liquibase-bridge.jar` from the release it installs the binary from and checks its SHA-256. The hash comes from `release-checksums.txt` in the action's own commit when that file is for the release being installed (see [what a commit SHA pins](#what-a-commit-sha-pins)). Otherwise it comes from `liquibase-bridge.jar.sha256` of the same release. The step fails and installs nothing, the binary included, when there is no checksum for the JAR, when the checksum can't be downloaded, or when it doesn't match. There is no way to install a JAR without the check.

- **The linter finds the JAR through an environment variable.** The action sets `PG_MIGRATION_LINT_BRIDGE_JAR` to the JAR's path for the rest of the job. The linter uses that path when the config file doesn't set `liquibase.bridge_jar_path`. A `bridge_jar_path` in the config file always wins, so a repository that keeps its own JAR isn't affected. Remove the key to use the installed one. `pg-migration-lint --validate-config` prints which of the two set the path.

- **Java is yours to provide.** The bridge runs as `java -jar` and needs Java 17 or newer. GitHub-hosted `ubuntu-latest` runners have one on `PATH`. On a self-hosted runner or a container without Java, or on a runner whose default Java is older, such as `ubuntu-22.04` with Java 11, add [`actions/setup-java`](https://github.com/actions/setup-java) before the lint step:

  ```yaml
      - uses: actions/setup-java@v6
        with:
          distribution: temurin
          java-version: '21'
  ```

  Without Java the linter stops with ``Failed to execute java: no `java` was found on PATH`` and names this fix.

- **`bridge` needs release v3.0.0 or newer**, the first with a checksum for the JAR and the first whose binary reads the variable. With `version:` set to an older release and `bridge: true`, the step fails before it downloads anything. Without `bridge: true` nothing about the JAR is downloaded or checked, whatever the release.

- **`bridge: false` doesn't undo an earlier `bridge: true`.** When a job uses the action twice, the variable and the JAR that a step with `bridge: true` set up stay in place for the steps after it. A later use of the action without `bridge` still has them.

- **`bridge` is off by default** so that repositories with plain SQL migrations download nothing they don't use, and so that a JAR is never skipped silently. When you ask for it and it can't be verified, the run fails.

### Comments across pushes

The action runs on every push. Each run compares its findings with the comments it already left on the pull request.

- A finding that is still reported keeps its inline comment untouched, with the thread's replies and its resolved state. That also holds when its line shifted because lines above it were added or removed. A thread you resolved stays resolved. When only a line number in the finding's message changed, the comment's text is edited in place. So is a comment that a release with a different way of writing it left.
- A new finding gets a new inline comment. All new comments of a run are submitted as one review. A run with nothing new submits no review, so nobody is notified.
- The comment of a finding that is gone is deleted. When someone replied in its thread, it's edited to say that the finding is no longer reported, and it isn't deleted, so the replies stay. The action never resolves a thread itself.
- When you change the line a comment sits on and the finding is still there, GitHub marks the old comment as outdated. The action treats it like a finding that is gone and comments on the current line.
- A group of [repeated findings](#repeated-findings) has one comment, identified by the group's first statement in the diff. When that statement goes away, or another one comes before it, the group gets a new comment.
- The summary comment is a single comment per scope (see [Several jobs on one pull request](#several-jobs-on-one-pull-request)). It's edited in place, and deleted when a run of that scope has no findings left.

Table names, file names and the other text a finding quotes come from the pull request, so the action writes them into its comments, its annotations and the job log as text and nothing more. In a comment a name such as `*x*`, `<b>` or `[a](https://example.com)` is shown as those characters and doesn't become emphasis, HTML or a link. `@name` in a migration notifies nobody. A control character is shown as its escape sequence (`\u{1b}`), and a name can't start a workflow command (`::error::`) in the log. Names made of ordinary characters look as they always did.

The SQL the linter itself writes in a message is shown as code, for example `CONCURRENTLY` or `ADD CONSTRAINT ... NOT VALID`. So are config settings, flags and tool annotations such as `-- +goose NO TRANSACTION`. A name from the pull request is never shown as code. The text output and the SARIF report hold the same message without the code formatting.

To keep GitHub from linking it, a name that holds `@`, `#` before a digit, a URL or a leading `www.` is written with an invisible zero-width space at that place, so copy such a name from the migration file or the job log, and don't copy it from the comment.

The action recognises its own comments by how they start and by the hidden HTML comment they end with. Both have to match exactly. If you edit one of the action's comments, keep both, or the action no longer sees the comment as its own and posts a new one. Quoting a comment or replying to it is always safe. The action never changes a comment that only quotes one of its own.

With Liquibase changelogs the line of a finding isn't always the line of the changelog file (see [Line numbers](liquibase#line-numbers)), so after a push that shifts a changelog file a comment can be posted again or end up on another changeset's finding.

### Several jobs on one pull request

More than one job can run the action on the same pull request, for example one job per service of a monorepo. This needs v3.0.0 or later. With an older release, the jobs on one pull request remove each other's comments.

```yaml
jobs:
  lint-migrations:
    runs-on: ubuntu-latest
    timeout-minutes: 15
    strategy:
      matrix:
        service: [billing, orders]
    steps:
      - uses: actions/checkout@v7
        with:
          ref: ${{ github.event.pull_request.head.sha }}
          persist-credentials: false
      - uses: robert-sjoblom/pg-migration-lint@v3
        with:
          working-directory: services/${{ matrix.service }}
```

Each job lints the changed migrations under its own `working-directory`. A change to `services/orders/db/migrations/V002__index.sql` doesn't lint `services/billing/db/migrations/V002__index.sql`.

The comments, the finding lines in the job log and the annotations name a file by its path from the repository root, like the pull request's file list does. That's `services/billing/db/migrations/V002__index.sql`. The SARIF report names it relative to the `working-directory`, so `db/migrations/V002__index.sql`. In the action, [`strip_prefix`](configuration#strip_prefix) changes the SARIF report only.

The repository root is the directory with `.git` that holds the pull request's files. The action looks for it from the `working-directory` up to the workspace. After a plain `actions/checkout` that's the workspace. With `path:` it's the checkout directory. A submodule that the pull request adds is never the root.

Don't run a job with a `working-directory` inside a submodule or a nested clone. If that directory holds every path the pull request lists, it is taken for the root. The job then has the scope `.`, lints its own file for the root's path, and shares the root job's comments. If you must run one there, set `comment-scope`.

A checkout without `.git` works too, but use one with `.git`, which the default `actions/checkout` gives you. Without `.git` the root is the highest directory up to the workspace that holds a file of the pull request, and it has to hold them all. Otherwise the root falls back to the workspace. With a checkout in a `path:` directory, that run warns, lints nothing and changes its scope. A pull request author can cause it. A listed file that is missing on disk does it. So does a file the pull request adds under the checkout directory's name, like `main` for `path: main`.

In a checkout with `.git`, a pull request can't move the root for a job that doesn't run inside a submodule or a nested clone. That doesn't protect a workflow that runs from the pull request's own workflow file, where `working-directory` is the author's to change. See [What decides what runs](security#what-decides-what-runs).

Outside GitHub Actions, `pg-migration-lint github-review` finds the root the same way, and `$GITHUB_WORKSPACE` is the workspace. It takes the nearest directory with `.git`, at or above the working directory and inside `$GITHUB_WORKSPACE`, that holds every file of the pull request. With no `.git` there it takes the highest directory that holds a file of the pull request, if that directory holds them all. Otherwise the root is the nearest `.git`, then `$GITHUB_WORKSPACE`. With neither there's no repository root. The scope is then relative to the working directory, and the run lints none of the pull request's files.

In a source tree without `.git` on a CI system that doesn't set the variable, every run without `--config` that starts in the directory it lints has the scope `.`. Give each of several runs on one pull request a `--comment-scope` of its own.

`--config`, `--comment-scope` and the other flags of `github-review` go after it. A flag written before `github-review` is a usage error (exit 2).

Every comment the action writes carries a scope in its hidden marker, except a comment it edited to say that the finding is no longer reported. That one has no scope, and no run touches it again. A run compares, edits and deletes only the comments of its own scope. So each job keeps its own inline comments and its own summary comment, and a job without findings removes only its own.

The scope is where the job lints, relative to the repository root:

- the `config-path` file, when the input is set, for example `services/billing/ci/lint.toml`
- the `working-directory` otherwise, for example `services/billing`, or `.` for the repository root. A `config-path` that names `pg-migration-lint.toml` in the working directory, the file the tool reads anyway, counts as not set.

It doesn't depend on the job's name, the run or the runner. In a checkout with `.git` it is the same on every push. The summary comment of every scope but `.` names its scope in the title, as in ``## pg-migration-lint (`services/billing`)``.

Two jobs that have the same `working-directory` and `config-path` have the same scope and would remove each other's comments. That happens with a matrix whose legs differ in something else only, since GitHub gives the legs of a matrix one job id and the action doesn't look at it. Give each leg a scope of its own:

```yaml
      - uses: robert-sjoblom/pg-migration-lint@v3
        with:
          comment-scope: ${{ matrix.name }}
```

Any text works as a scope, up to 200 bytes in the form the marker holds it. In that form a letter, a digit, `.`, `_`, `/` or `-` is one byte, and anything else is three per byte. In a run of `-`, every second one is three too. A longer scope is an error and the step fails.

An explicit scope is taken as written, except for whitespace. A run of whitespace counts as one space, and whitespace at either end is dropped. `services/billing/` is another scope than `services/billing`, and only `.` is the scope of the repository root. A job whose `comment-scope` is the scope another job derives shares that job's comments, and the two remove each other's.

Keep the scope the same from push to push. It changes when you rename the service directory. It also changes when you set, remove, rename or move `config-path` on an existing setup. A job at the repository root that gets `config-path: ci/lint.toml` goes from the scope `.` to `ci/lint.toml`. On pull requests that are open at that moment, the comments and the summary of the old scope are no longer any job's. They are left as they are until someone deletes them, and the job posts its findings again under the new scope. To keep the old comments, set `comment-scope` to the old scope along with the change. In the example that's `comment-scope: .`.

A config file or working directory outside the repository root, such as a config file generated in the runner's temporary directory, has no path relative to the root. The scope is then its absolute path. The summary title shows that path, and a self-hosted runner with another checkout or temporary directory doesn't share it. The action prints a warning in the job log when that happens. Set `comment-scope` to a name of your own.

When directories in the repository are symlinks, write `config-path` relative to the working directory, or set `comment-scope`. An absolute `config-path` can be named through the directory its symlinks lead to, which two jobs may share.

Comments that a release before scopes left on a pull request have none. Any job takes them for its own, and this settles once per pull request:

- The job that sees such an inline comment first keeps it when it matches one of its findings, and the comment then carries that job's scope. Otherwise the job removes it. When the comment's finding is another job's, that job posts a comment of its own.
- A comment with replies is not deleted. The job that sees it first without a matching finding edits it to say that the finding is no longer reported. It does so even when the finding is another job's and still there. The replies stay under the edited comment, and the other job posts a new comment for the finding.
- The old summary comment goes to one job, and the other job creates its own.
- The legs of a matrix run at the same time, so two jobs can both act on the same old comment. One more run of each job, such as the next push, may be needed before every job has only its own comments.

When the jobs are in different workflows, give each workflow a `concurrency:` group name of its own. With one shared name and `cancel-in-progress`, the workflows cancel each other, and a cancelled job does not update its comments.

### Down migrations

Down migrations are files whose name ends in `.down.sql`, in any letter case. They are ignored, so a pull request that changes only down files gets no findings. The action posts no comments and removes the comments an earlier run left on the pull request.

Every other `.sql` file is linted as a forward migration, including one named like `V012__scale_down.sql`. If your down migrations are named `X_down.sql`, rename them to `X.down.sql` or keep them outside `migrations.paths`.

### Changed files that are not linted

The action passes every changed file of the pull request to the linter. The linter lints the ones that are loaded migrations. Another service's file gets no warning.

A changed file gets a warning when it looks like a migration but isn't a loaded one. These files get it:

- a `.sql` file under `migrations.paths` that was not loaded
- with Liquibase, a changelog with changesets that no changeset was loaded from. It has to be under the master changelog's directory. When `liquibase.search_paths` is set, it has to be under one of those paths instead

The warning is a `Warning: changed file '...'` line in the job log and a warning annotation on the file. The annotation shows on the workflow run and in the pull request's changed files. Other files get no warning.

Only `.sql` files directly in a migrations directory are loaded, so `.sql` files kept in a subdirectory of one (seeds, test data) get the warning when a pull request changes them. A file that the pull request deletes gets no warning, and neither does the old path of a renamed file.

A run makes at most four of these annotations. When more than four files get the warning, the first three are annotated and a fourth annotation says how many more there are. The job log has the warning of every such file.

A changed file with no file at its path, whose path ends like a migration's path, gets a warning too. The job log has the first 5 of those and a count of the rest.

The warning doesn't change the exit code.

### Pull requests from forks

A `pull_request` run that comes from a fork gets a read-only `GITHUB_TOKEN`, whatever the `permissions:` block asks for, so the action can't post comments there. It logs a warning, prints the findings in the job log and adds them as workflow annotations, and passes or fails by `fail-on` as usual. Pull requests from branches of the same repository are unaffected.

A GitHub rate limit (HTTP 429, or a 403 that names a rate limit) is handled the same way. The action logs a warning, prints the findings in the job log, adds them as annotations, and passes or fails by `fail-on`. Comments of an earlier run can stay on the pull request until a later run gets through.

Don't move the lint to the `pull_request_target` or `workflow_run` trigger to get comments there. See the [Security Model](security#privileged-triggers), which also has a workflow for linting pull requests from forks.

### GitHub Enterprise Server

The `github-review` step calls the REST API at `GITHUB_API_URL`. GitHub documents that the runner sets it to `https://<your-host>/api/v3` on GitHub Enterprise Server, so that step needs no extra input. Outside Actions, set `GITHUB_API_URL` yourself when you run `pg-migration-lint github-review` against an Enterprise Server. When it is unset or empty the API is `https://api.github.com`.

The step before it downloads the release binary, and it doesn't read `GITHUB_API_URL`. It runs the `gh` CLI with `GH_TOKEN` set to the `github-token` input and names no host. It fetches the release assets of the repository the action was loaded from. The action sets neither `GH_HOST` nor `GH_ENTERPRISE_TOKEN` and has no input for either. So on Enterprise Server the download is not known to work.

None of this has been tested against a real Enterprise Server installation.

## Uploading SARIF to Code Scanning

This part is optional. Every run of the action also writes a SARIF report to `findings.sarif` in the output directory, which is `build/reports/migration-lint` unless `[output] dir` in your config file says otherwise. The action writes the report whatever formats `[output] formats` lists. That setting applies to the plain `pg-migration-lint` run only, not to the action. Upload the report with `github/codeql-action/upload-sarif` and the findings also show up as Code Scanning alerts.

Code Scanning is free for public repositories. A private repository needs [GitHub Code Security](https://docs.github.com/en/get-started/learning-about-github/about-github-advanced-security), a paid GitHub Advanced Security product. Only organisations on GitHub Team or GitHub Enterprise can buy it, so a private repository owned by a personal account or by an organisation on the Free plan can't use Code Scanning. Without it the upload step fails. The action's pull request comments need no licence.

```yaml
name: PostgreSQL Migration Lint

on:
  pull_request:

permissions:
  contents: read
  pull-requests: write
  security-events: write
  actions: read

concurrency:
  group: migration-lint-${{ github.event.pull_request.number }}
  cancel-in-progress: true

jobs:
  lint-migrations:
    runs-on: ubuntu-latest
    timeout-minutes: 15
    steps:
      - name: Checkout PR head
        uses: actions/checkout@v7
        with:
          ref: ${{ github.event.pull_request.head.sha }}
          persist-credentials: false

      - name: Lint changed migrations
        uses: robert-sjoblom/pg-migration-lint@v3
        with:
          fail-on: major

      - name: Upload SARIF
        if: always() && hashFiles('build/reports/migration-lint/findings.sarif') != ''
        uses: github/codeql-action/upload-sarif@v4
        with:
          sarif_file: build/reports/migration-lint/findings.sarif
```

What the extra lines do:

- **`security-events: write`.** Lets `upload-sarif` send the report to Code Scanning. A pull request from a fork doesn't get this permission, see the paragraph below.

- **`actions: read`.** `upload-sarif` needs it in a private repository.

- **`if: always() && hashFiles(...) != ''`.** The lint step fails when it finds something at or above `fail-on`, and that would skip the steps after it. `always()` runs the upload anyway. The `hashFiles` test skips the upload when no report was written, for example after a configuration error.

- **`sarif_file`.** A relative `[output] dir` is resolved against the directory of the config file. Without a config file the report goes under `working-directory`. Adjust the path in both places if you set either of them.

  From 3.0 on the report is written only inside the project. `[output] dir` must be under `working-directory`, or under the directory of the config file when that holds `working-directory`. No directory on the way to it may be a symbolic link, and `findings.sarif` may not be one either. A run with an `[output] dir` elsewhere, such as an absolute path to the runner's temporary directory, fails as a configuration error (exit 2) before it lints or comments. Keep the report in the checkout and point `sarif_file` at it there.

  A config file kept beside the checkout names a directory in it by an absolute path into `working-directory`, or by a relative path that leads there, such as `dir = "../checkout/out"` with the config file in a directory next to the checkout.

  The working directory itself is trusted. When `working-directory` names a path inside the checkout, a pull request can replace that path with a symbolic link. The run then reads its config and migrations from the directory the link leads to, and writes its report under that directory. In a workflow that lints pull requests you don't trust, check before the action runs that no part of the path is a symbolic link. For `svc` that's `test "$(realpath svc)" = "$GITHUB_WORKSPACE/svc"`.

Code Scanning has to be enabled for the repository. For a pull request from a fork, GitHub's documentation says that code scanning [accepts uploads from runs the `pull_request` event triggers](https://docs.github.com/en/code-security/code-scanning/troubleshooting-code-scanning/resource-not-accessible-by-integration), also without the `security-events: write` scope, which a fork's read-only token doesn't have. That page is written about pull requests from Dependabot and doesn't name forks. This project hasn't tested an upload from a fork.

## Alternative: run the binary without the Action

Use this workflow when you want Code Scanning alerts but no pull request comments. It downloads the release binary, which is built for Linux x86_64 only, and passes it the changed files itself.

Code Scanning in a private repository needs a licence here too, see [Uploading SARIF to Code Scanning](#uploading-sarif-to-code-scanning).

```yaml
name: Migration Lint

on:
  pull_request:
    paths:
      - 'db/migrations/**'

permissions:
  contents: read
  security-events: write
  actions: read

jobs:
  lint:
    runs-on: ubuntu-latest
    timeout-minutes: 15
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
          persist-credentials: false

      - name: List changed migration files
        id: changes
        env:
          BASE_REF: ${{ github.base_ref }}
        run: |
          git -c core.quotePath=false diff --name-only "origin/$BASE_REF...HEAD" -- 'db/migrations/*.sql' > "$RUNNER_TEMP/changed-migrations.txt"
          if [ -s "$RUNNER_TEMP/changed-migrations.txt" ]; then
            echo "found=true" >> "$GITHUB_OUTPUT"
          else
            echo "found=false" >> "$GITHUB_OUTPUT"
          fi

      - name: Download pg-migration-lint
        if: steps.changes.outputs.found == 'true'
        run: |
          version=3.0.0
          archive="pg-migration-lint-$version-x86_64-unknown-linux-musl.tar.gz"
          base="https://github.com/robert-sjoblom/pg-migration-lint/releases/download/v$version"
          curl -fLO "$base/$archive"
          curl -fLO "$base/$archive.sha256"
          sha256sum -c "$archive.sha256"
          tar xzf "$archive" pg-migration-lint
          chmod +x pg-migration-lint

      - name: Run linter
        if: steps.changes.outputs.found == 'true'
        run: |
          ./pg-migration-lint \
            --changed-files-from "$RUNNER_TEMP/changed-migrations.txt" \
            --format sarif \
            --fail-on critical

      - name: Upload SARIF
        if: always() && steps.changes.outputs.found == 'true'
        uses: github/codeql-action/upload-sarif@v4
        with:
          sarif_file: build/reports/migration-lint/findings.sarif
```

### What each step does

- **`timeout-minutes: 15` and `persist-credentials: false`.** As in the workflow at the top of this page. The `git diff` step works on what the checkout already fetched, so it doesn't need the credentials either.

- **`fetch-depth: 0`.** By default `actions/checkout` makes a shallow clone, with only the latest commit. The `git diff` step needs the full commit history to compare your PR branch against the base branch. Without this, the diff fails or gives wrong results.

- **`permissions:`** `security-events: write` is required to upload SARIF to Code Scanning, and `upload-sarif` needs `actions: read` in a private repository. A `permissions:` block sets every scope it doesn't list to `none`, so `contents: read` has to be listed for `actions/checkout` to read a private repository.

- **List changed migration files.** Runs `git diff --name-only` to list the SQL files that changed between the base branch and the PR head, and writes them to a file, one path per line. The paths start at the repository root. The same list works when the `Run linter` step has a `working-directory:`. Only that service's files are linted. The step output `found` is only ever `true` or `false`, and the later steps are skipped when no migration file changed.

- **No workflow expressions inside `run:`.** File names come from the pull request. A `${{ }}` expression is pasted into the script before the shell runs it, so a file named with `$(...)` would run as a command. That is why the base branch reaches the script through `env:` and the file list through `--changed-files-from`.

- **`version=3.0.0`.** The URL names a version on purpose. The archive has no `latest` URL, so the job runs the same release until you change `version`. The [releases page](https://github.com/robert-sjoblom/pg-migration-lint/releases) lists them. Releases before 3.0.0 call the archive `pg-migration-lint-x86_64-linux.tar.gz`.

- **`curl -f`.** Makes the download fail on an HTTP error. Without it curl saves the error page. `sha256sum -c` then checks the archive against the checksum published with the release.

- **`tar xzf "$archive" pg-migration-lint`.** Unpacks the binary only. The archive also holds `LICENSE-APACHE`, `LICENSE-MIT` and `THIRD-PARTY-LICENSES.txt`, and a `tar xzf` without the name would put them in your checkout, over files of the same name.

- **`--format sarif`.** Writes the report to `build/reports/migration-lint/findings.sarif`. A 2.x binary writes it without the flag as well. From 3.0 on a run without the flag prints the findings in the job log as text and writes no file, so the upload step would fail. To get both from 3.0 on, leave the flag out and set `formats = ["sarif", "text"]` under `[output]` in the config file.

- **`--fail-on critical`.** The linter exits with code 1 if any finding has Critical severity. That blocks the PR when branch protection requires the check to pass. Set it to `major`, `minor`, or `info` to be stricter, or `none` to never fail. Letter case doesn't matter. Any other value is an error (exit code 2) before anything is linted. That includes `blocker`, which was removed in 3.0.

- **`if: always()` on the SARIF upload step.** The "Run linter" step exits with code 1 when it finds Critical issues, and that normally skips the steps after it. With `always()` the SARIF file is uploaded anyway.

## Repeated findings

When one rule fires at least `group_threshold` times in one file at the same severity, the SARIF report holds one result for them. Findings that say the linter has not seen their table created are counted and grouped apart from the rest. The default is 5, and you set it under `[output]` in `pg-migration-lint.toml`. Code Scanning shows the result as one alert at the lowest line. The alert message ends with the other lines, for example `Also at lines 2, 3, 4.` Set `group_threshold = 0` to get one alert per finding. See [group_threshold](configuration#group_threshold).

GitHub rejects a SARIF upload when one result has more than 1,000 locations. A bigger group is written as several results of up to 1,000 locations each, so it shows as several alerts.
{% endraw %}
