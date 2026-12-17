---
layout: default
title: Security Model
---
{% raw %}
# Security Model

This page says what pg-migration-lint does with the files it lints. It also says what you can count on when you lint pull requests you don't trust, and what you can't. It covers v3.0.0 and later. The details are in [Liquibase Support](liquibase) and [GitHub Actions Integration](github-actions).

## What linting does

- **SQL is parsed, never run.** The linter reads migration files and parses them with PostgreSQL's parser, used as a library. Then it replays them against its own model of the schema. It connects to no database and has no setting for one.
- **It starts one program.** That's `java`, for the Liquibase bridge JAR, and only in a project with `[migrations] strategy = "liquibase"`. It never starts a `liquibase` binary.
- **The network.** In a plain lint run the linter itself opens no network connection. The bridge's JVM is covered [below](#what-is-not-protected). `pg-migration-lint github-review`, which the GitHub Action runs, calls the GitHub REST API (`GITHUB_API_URL`) with the token it's given. It reads the pull request and its changed files, and it posts, edits and deletes its own comments. The Action's download step fetches the release files with `gh`.
- **Only files of the project are read.** That goes for a migration file and for every file a changelog names. Each is read only when, with its symbolic links resolved, it's a regular file of at most 64 MiB under one of these:

  - the working directory
  - the directory of the config file, when that holds the working directory
  - a `migrations.paths` or `liquibase.search_paths` entry of the config file

  Nothing is read from a `.git` directory or from `/proc`, `/sys` or `/dev`. A refused migration file fails the run (exit 2). So does a refused file that a changelog names. Neither is left out silently. There are three exceptions:

  - An `includeAll` passes over a `.git` directory.
  - A file can be refused when it's read a second time, for the line numbers of its changesets or for its suppression comments. That gives a warning, and the file's findings are kept.
  - A changed file that isn't a loaded migration is passed over without a warning when the check for whether it holds a changeset can't read it.

  The full rules, and what they don't cover, are in [Which files a changelog can read](liquibase#which-files-a-changelog-can-read).
- **The report is written only inside the project.** Every run of the Action writes `findings.sarif` under `[output] dir` (default `build/reports/migration-lint`). A plain lint run writes it when it writes a SARIF report. `[output] dir` must be under the working directory, or under the directory of the config file when that holds the working directory. No directory from there down to it may be a symbolic link, and neither may the report file. The report file must not be a hard link. The directory must not be in a `.git` directory. Anything else is a configuration error (exit 2). It's raised before anything is linted or posted, and nothing is written. The report file is opened without following a link. An existing report file that is a regular file is overwritten.
- **Text from migrations is written as text.** Table names, file names, changeset ids and what the bridge prints come from the pull request. In the job log and in workflow annotations a control character is written as its escape sequence, and a name can't start a workflow command. In pull request comments Markdown in a name isn't rendered either, and `@name` notifies nobody. In the SARIF report a message is plain text with control characters escaped. Every line of the bridge's stderr is shown after `[bridge] `, so it can't pass for a line of the linter. See [Comments across pushes](github-actions#comments-across-pushes) and [What the bridge prints](liquibase#what-the-bridge-prints).

## What the bridge does with a changelog

The bridge is a Java program that embeds Liquibase. It parses changelogs and has Liquibase generate their SQL for an offline database. There's no database connection. It's built to run nothing that a changelog names:

- **No command.** An `executeCommand` change is skipped, never started.
- **No class.** The class of a `customChange` isn't loaded, so the changelog is read even when the class is absent. The class of a `customPrecondition` or of an `includeAll` `resourceComparator` isn't constructed. A changelog with an `includeAll` `filter`, or with a value of the form `text!{some.Class}`, is refused and the run fails. Preconditions are never evaluated. See [What the bridge runs](liquibase#what-the-bridge-runs).
- **Files.** Liquibase opens files on disk only under the rule above. The linter works out the readable directories from its configuration and passes them to the bridge (`--readable-root`).
- **Environment.** `java` doesn't get the linter's environment. It gets the variables a JVM needs (`PATH`, `JAVA_HOME`, `JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS`, `_JAVA_OPTIONS`, `HOME`, `TMPDIR`, `TEMP`, `TMP`, `TZ`, `LANG`, `LANGUAGE` and `LC_*`) and the ones `[liquibase] pass_env` lists. `GITHUB_TOKEN` and the job's secrets aren't among them unless `pass_env` names them. A `${NAME}` in a changelog is filled in only from Liquibase's own parameters (`database.*`, `LIQUIBASE_EXECUTION_*`), from the changelogs' own properties and from the `pass_env` variables. It's never filled in from a Java system property. See [Environment variables in changelogs](liquibase#environment-variables-in-changelogs).
- **Time and output.** Each run of `java` is stopped after `[liquibase] timeout_seconds` (default 300, at most 86400). It's also stopped when it prints more than 128 MiB on stdout. At most 1 MiB of its stderr is kept. See [Time and output limits](liquibase#time-and-output-limits).
- **Older JARs.** A bridge JAR from before v3.0.0 has none of this. The linter asks the JAR for its protocol first, and an older one gets no changelog. See [An older bridge JAR](liquibase#an-older-bridge-jar).

### What is not protected

- **The network is not blocked.** XML is parsed with Liquibase's `secureParsing` on. The bridge sets it where it outranks the environment. A test covers the system property that would turn it off, and a changelog has no way to set it. There are two more tests. In one, an XML changelog names a schema the JAR doesn't hold. It fails with Liquibase's error, and the schema isn't fetched. The test only checks the error. In the other, an XML external entity names a file, and the changelog fails. Beyond that, the bridge's own classes open no connection. No test watches the network, and nothing stops the JVM from opening a connection.
- **It is not a sandbox.** The linter and the JVM run as the user of the job, with that user's access to the machine. Nothing on this page contains a bug in the SQL parser, in the JVM or in Liquibase.
- **The linter's own work is not bounded**, in time or in memory. The limits above are on `java`. That's what the job's `timeout-minutes` is for.
- **The working directory is trusted as it is.** Reads and the report are bounded by the working directory, with whatever symbolic links lead to it. Say a workflow names a path inside the checkout as the working directory (the Action's `working-directory: svc`). A pull request can replace that path with a symbolic link. The run then reads its config file and migrations from the directory the link leads to, and writes its report under it. A workflow that lints pull requests it doesn't trust should check, before the Action runs, that no part of that path is a symbolic link. [Uploading SARIF to Code Scanning](github-actions#uploading-sarif-to-code-scanning) shows the check.
- **The report's directories are checked and then used by path.** That holds against what a pull request puts in the checkout before the run. It doesn't hold against something that changes the directory while the linter runs.
- **A file inside the project is readable whatever it holds**, and words from it can show up in findings and errors. Keep credentials out of the checkout. A changelog can also tell whether a path outside the project exists.
- **`JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS` and `_JAVA_OPTIONS`** reach the JVM, and the JVM prints their content. Keep secrets out of them. The other variables that are always passed are for paths, the locale and the time zone.
- **A self-hosted runner.** A pull request can run code in the job (see [What decides what runs](#what-decides-what-runs)). On a self-hosted runner that code has the machine, what earlier jobs left on it, and its network. Lint pull requests from forks on GitHub-hosted or ephemeral runners only.
- **Releases before v3.0.0** have none of the limits on this page, with or without the bridge. The `@v2` in examples elsewhere in these docs installs such a release.
- **Windows** is not tested.

## What decides what runs

The linter trusts the config file (`pg-migration-lint.toml`), the command line, the environment it's started in, and the bridge JAR. It doesn't trust migration files, changelogs or the files they name. Everything above is about those.

In a pull request's checkout the config file is the pull request's. So is a JAR in the repository. That holds unless the workflow takes them from somewhere else. A pull request that edits or adds the config file can:

- **Turn the lint off.**

  - `[rules] disabled` disables rules.
  - `fail_on = "none"` under `[cli]` keeps findings from failing the run. The Action's `fail-on` input wins over it.
  - `[migrations] paths` can point away from the migrations.

  Other keys change what is reported. Among them:

  - `migrations.transaction_mode`, which PGM003 and PGM024 read
  - `migrations.default_schema`, the schema an unqualified name means
  - `rules.enabled`, the opt-in rules
  - `output.group_threshold`, which changes how repeated findings are grouped and leaves the exit code alone

  Without touching the config file, an author can:

  - silence a finding with a suppression comment
  - name a file `X.down.sql`, which is ignored as a down migration
  - put a `.sql` file in a subdirectory of a migrations directory, where it isn't loaded and gets only a warning

  The lint helps a reviewer. It's no gate against an author who wants to get past it. Stopping that is the reviewer's job. All of this shows in the diff.
- **Run code in the job.** `[liquibase] bridge_jar_path` can name a JAR the pull request adds, and the linter runs it with `java -jar`. The key wins over the JAR that `bridge: true` installs. Without the key and without an installed JAR, the default path is `tools/liquibase-bridge.jar` beside the config file. That's a path in the checkout too. A project with plain SQL migrations isn't exempt, because the pull request can set `strategy = "liquibase"`. See [Which JAR is used](liquibase#which-jar-is-used).
- **Read more.** `pass_env` lets a changelog read the listed variables of the lint step, `GITHUB_TOKEN` included. A `migrations.paths` or `liquibase.search_paths` entry outside the working directory makes that directory readable.
- **Run longer.** `timeout_seconds` can be raised to a day.
- **Move the report within the project.** `[output] dir` names the directory `findings.sarif` is written to. That can be any directory of the project outside `.git` that no symbolic link leads to (see [What linting does](#what-linting-does)). A `findings.sarif` that's already there is overwritten, a tracked one included.

Under the `pull_request` trigger none of this gives a pull request more than it normally has. The run is for the pull request's merge commit, so the pull request can change the workflow file as well. What protects the project there is how little GitHub gives the job of a pull request from a fork. It gets a read-only token and no secrets.

The Action doesn't take the binary from the checkout. With `bridge: true` it doesn't take the JAR from there either. It downloads both from the release it installs and checks their SHA-256. The hash comes from `release-checksums.txt` in the Action's own commit when that file is for the release. Otherwise it comes from the release's `.sha256` assets, and those guard against a damaged download only. A file that doesn't match fails the step, and nothing is installed. Pin the Action by the commit SHA of a release from v3.0.0 on and leave the `version` input out. Then the Action's code and the bytes of both files are fixed. [What a commit SHA pins](github-actions#what-a-commit-sha-pins) has the cases and says what the pin doesn't cover.

## Linting pull requests from forks

Use the `pull_request` trigger:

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
        uses: robert-sjoblom/pg-migration-lint@<commit SHA of the v3.0.0 tag> # v3.0.0
        with:
          bridge: true
          fail-on: major
```

Replace the placeholder with the full SHA of the commit the tag points to. `git ls-remote https://github.com/robert-sjoblom/pg-migration-lint refs/tags/v3.0.0` prints it, and the release page links to the commit.

Leave `bridge: true` out for plain SQL migrations.

- **`pull_request`.** GitHub's documentation of [the trigger](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#pull_request) says that for a pull request from a fork the `GITHUB_TOKEN` is read-only and secrets aren't passed to the runner. A private repository has [settings](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/enabling-features-for-your-repository/managing-github-actions-settings-for-a-repository) that send write tokens and secrets to pull requests from forks. Leave them off.
- **What a fork then gets.** The Action can't post comments with a read-only token. It logs a warning, prints the findings in the job log, adds them as workflow annotations, and passes or fails by `fail-on` as usual. Pull requests from branches of the repository itself get comments. See [Pull requests from forks](github-actions#pull-requests-from-forks).
- **`permissions:`** Ask for what the job uses and nothing more. [The GitHub Action](github-actions#the-github-action) and [Uploading SARIF to Code Scanning](github-actions#uploading-sarif-to-code-scanning) say which scopes those are.
- **`timeout-minutes`.** It bounds the whole job, the linter's own work included. GitHub's default is 360 minutes. A normal job takes a minute or two, so 15 is there to stop one that hangs. If the bridge hangs, the linter stops it after `timeout_seconds` (300 by default) and says so. If you raise `timeout_seconds`, raise `timeout-minutes` too, or the job is cancelled first and the linter's message never shows.
- **`persist-credentials: false`.** Without it `actions/checkout` keeps the token for the rest of the job. Up to v5 it's in `.git/config`. From v6 on it's in a file under `$RUNNER_TEMP` that `.git/config` points to. By default the linter and the bridge read neither, because a `.git` directory is refused and `$RUNNER_TEMP` isn't part of the checkout. A configured path could name `$RUNNER_TEMP`, though, and other steps of the job aren't held to any of this. The Action doesn't need the credentials. It gets its token through the `github-token` input.
- **`runs-on: ubuntu-latest`.** A GitHub-hosted runner, which is thrown away after the job. Don't lint pull requests from forks on a self-hosted runner that's kept between jobs (see [What is not protected](#what-is-not-protected)).
- **No secrets in the job.** Set no `env:` with secrets on the job or its steps. The linter has the environment of its step. Only the `java` it starts gets less.
- **Pin by commit SHA**, as above. A tag can be moved. A commit SHA can't. That holds for every action a workflow uses. The examples in these docs write `actions/checkout` by its major tag to keep them short. Pin it the same way.
- **`bridge: true`** for Liquibase changelogs, and no `bridge_jar_path` in the config file. Then the JAR is the released one the Action verified.

## Do not lint a pull request's checkout with the project's token
{: #privileged-triggers}

Workflows triggered by `pull_request_target` or `workflow_run` run with the base repository's token and secrets, even when the pull request comes from a fork. Don't check out a pull request's head and lint it in such a workflow. The same goes for any workflow that checks out a pull request's head while it has the repository's write token or secrets, such as one started by `issue_comment` or `workflow_dispatch`.

`actions/checkout` itself refuses to check out a fork's pull request code under `pull_request_target` and `workflow_run` unless `allow-unsafe-pr-checkout: true` is set. Its release notes give that for v7.0.0 and for the backports v6.1.0, v5.1.0, v4.4.0, v3.7.0 and v2.8.0. Older releases don't refuse. Leave the input unset.

The reason is in [What decides what runs](#what-decides-what-runs). The checkout's config file steers a process that holds the token. With `bridge_jar_path` naming a JAR of the pull request, the pull request's code runs in the job and can take the token and every secret of the job. The limits on what a changelog can do are no help, because the config file is trusted by design. Taking the config file and the JAR from the base branch removes that route. It still leaves a linter that is not a sandbox reading files from a fork next to a write token.

Lint under `pull_request`, as above. Pull requests from forks then get their findings as annotations and as a passed or failed check, and no comments. Accept that. The linter has no mode that posts comments for findings another run produced. To show findings on the pull request itself, add the [SARIF upload](github-actions#uploading-sarif-to-code-scanning). GitHub's documentation says that code scanning [accepts uploads from runs the `pull_request` event triggers](https://docs.github.com/en/code-security/code-scanning/troubleshooting-code-scanning/resource-not-accessible-by-integration), without the `security-events: write` scope. That page is written about pull requests from Dependabot and doesn't name forks. This project hasn't tested an upload from a fork.

## Reporting a vulnerability

Report a vulnerability privately, the way the repository's [security policy](https://github.com/robert-sjoblom/pg-migration-lint/blob/main/SECURITY.md) describes. Don't open a public issue for it.
{% endraw %}
