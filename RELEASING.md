# Releasing

For maintainers. Releases are made by
[release-please](https://github.com/googleapis/release-please) and two
workflows: `.github/workflows/release-please.yml`, which runs on every push
to `main`, and `.github/workflows/prepare-release.yml` ("Prepare release"),
which a maintainer starts by hand before merging the release pull request.

In short:

1. Check the release pull request.
2. Start "Prepare release". It also looks for advisories and stops on one.
3. Wait for the green `release-checksums` status on the checksum commit.
4. Read "Files changed" of that commit, then merge at once, merging nothing
   else in between.
5. Watch the publish jobs.

**Never re-run a "Prepare release" run**, with "Re-run all jobs", "Re-run
failed jobs" or the re-run of one job, at any time, also not after the
merge. The moment a "Re-run all jobs" starts, GitHub deletes the files the
run had built, and a release whose checksums name that run can then not be
published. A re-run of failed jobs or of one job was seen to leave the files
alone, but the workflow does not find out which kind a re-run is: it refuses
every one, builds nothing, and sets the status to failure. The remedy is
always the same: start a new run with "Run workflow". It builds again only
if the files are gone. The publish jobs of "Release Please" are another
matter: those can be run again.

## What is different from a plain release-please setup

The files of a release, the archive and `liquibase-bridge.jar`, are built
**before** the release pull request is
merged, and their SHA-256 values are committed onto the pull request in
`release-checksums.txt`. The commit a release tag points at therefore holds
the hashes of the release's own files, and the GitHub Action verifies its
downloads against that committed file. Pinning the Action to a commit SHA then
fixes the binary and the JAR along with the Action's code: a release asset
that is replaced later no longer has the committed hash, and the Action
refuses it.

The archive of release X.Y.Z is
`pg-migration-lint-X.Y.Z-x86_64-unknown-linux-musl.tar.gz`.
`archive_asset_of_version` in `scripts/release-checksums.sh` is the one place
that makes the name, for the release scripts and for the Action. Releases
before 3.0.0 have `pg-migration-lint-x86_64-linux.tar.gz`. The Action code of
2.17.0, pinned by commit SHA, installs the newest release that has an asset
of that old name, whatever its major version. So never upload a file named
`pg-migration-lint-x86_64-linux.tar.gz` to a release from 3.0.0 on: those
pins would install it and run a 3.x binary under 2.x Action code.

The archive has five members, all at the top level: the binary
`pg-migration-lint`, the project's `LICENSE-APACHE` and `LICENSE-MIT`,
`THIRD-PARTY-LICENSES.txt` and `THIRD-PARTY-LICENSES-RUST-STD.html`. See
[The licences in the archive](#the-licences-in-the-archive).

After the merge nothing is built. The release job publishes the files that
were built in the pull request, and only if they have the committed hashes.
This does not rely on reproducible builds.

## What is still trusted

The committed hashes say which files "Prepare release" built. They do not say
that those files are good. A release still trusts:

- GitHub: the runners, the artifact store between build and publish, and the
  repository itself.
- The workflow files and the scripts in `scripts/release/` as they are on
  `main` when the build runs.
- The build's inputs. Two are pinned to a hash. One is the Maven image the
  JAR is built in, which the workflow reads from the `build` stage of
  `bridge/Dockerfile` and refuses unless it is written with its digest; see
  [Moving the Maven image](#moving-the-maven-image). The other is
  cargo-about, which writes `THIRD-PARTY-LICENSES.txt` and is downloaded
  only after the binary has left the build runner. The rest is not pinned
  to a hash: the stable Rust toolchain of the day, `musl-tools` from apt, and
  the crates and Maven dependencies (crates are held to `Cargo.lock` by
  `--locked`).
- The maintainers and the settings of the repository. The ruleset on `main`
  allows squash merges only and requires pull requests. The publish check
  below does not depend on the squash-only rule, but the rest of this
  procedure is written for it.
- `CHANGELOG.md` as it is on the release pull request's branch when the
  build runs. The workflow refuses a branch that changes anything but
  `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` and `release-checksums.txt`, or
  whose `release-checksums.txt` is not exactly what it writes itself. It
  builds only from a tree that is the tree of `main`'s head with nothing but
  those four files changed, and in which `Cargo.toml` and `Cargo.lock`
  differ from `main`'s head in nothing but the one line with the version of
  `pg-migration-lint`; this is checked on the merged tree itself, each time
  the merge is made. That leaves the contents of `CHANGELOG.md`, which no check reads: they are the
  maintainer's to read, in step 4 of "Making a release". A changelog is not
  compiled, and with `Cargo.toml` held to `main`'s nothing can name it as a
  build script.

What a build can read. `release-checksums.txt` is the one tracked file that
no hash covers, because it is committed after the build. No file of that name
therefore exists on a build runner when the build starts. The release
branch's is never written to disk: the build jobs write the merged tree out
from git's objects into `build/` without it, and verify every written file
against the tracked bytes. `main`'s own, of the release before, is written by
the checkout of `main` and removed again when the job narrows that checkout
to its `scripts/` directory. Last before building, the job fails if anything
named `release-checksums.txt` is in the runner's workspace. Besides the
runner's own software, a build can then read `build/` (covered by the source
id), `main`'s scripts (reviewed, and in the source id as well) and git's own
directory in the checkout. That holds the object store, compressed objects
and no plain file of the release branch, and a few plain text files (refs,
reflogs, `FETCH_HEAD`, `config`) with branch names and commit SHAs.

What the publish job checks about the build, and what that does and does not
cover: it takes files only from a "Prepare release" run that ran at a commit
which is in the history of the release's commit and has the same tree as the
release's commit outside the four files a release changes. A run executes
the workflow file and scripts of its own commit, so this means the files were
built by the workflows and scripts that are in the release's commit, the ones
reviewed on `main`. It keeps out a run started on a tag or branch that is
merely named `main`, a run at an older commit of `main` with other workflows
or scripts, and a run at one commit of a rebase-merged pull request whose
next commit took a change back. It does not cover what is not in the tree
(the runner image, the toolchain, registries), it does not make the reviewed
workflows right, and it does not stop someone who can get a change to the
workflows or scripts reviewed and merged into `main`.

## What the workflows do

**On every push to `main`** (`release-please.yml`), nothing is built:

1. release-please opens or updates the release pull request
   (`chore(main): release X.Y.Z`, label `autorelease: pending`).
2. If a release pull request is open, the job "Check the release pull request
   against main" compares the checksums committed on it with the source tree
   that merging it would give now (`main` merged with the pull request's
   head), and sets the commit status `release-checksums` on the pull
   request's head. This is a comparison only and takes about a minute. It
   runs no advisory check, so it sets success only on a head where "Prepare
   release" recorded that they passed. See
   [The advisory checks](#the-advisory-checks).
3. If the push was the merge of the release pull request, release-please makes
   the tag and the GitHub release, and the publish jobs run.

**"Prepare release"** (`prepare-release.yml`), started by hand on `main`:

1. It refuses to run on any ref but `main`, and for any commit but the one
   `main` is at now, finds the open release pull request and checks that it
   changes only the four files named above, that each of them is a regular
   file on its branch, that the branch starts from one commit of `main` and
   has changed `Cargo.toml` and `Cargo.lock` since then only in the version
   of `pg-migration-lint`, the same in both, and that its
   `release-checksums.txt`, if it has one, is byte for byte what this
   workflow writes.
2. It takes the source tree that merging the pull request would give, and
   refuses it unless it is the tree of `main`'s head with only the four
   files changed, and `Cargo.toml` and `Cargo.lock` differing from `main`'s
   head only in that version line. The build jobs make the merge again and
   check the same. It builds the binary and the JAR from it without a build
   cache, on runners that hold no `release-checksums.txt` when the build
   starts, writes the licences of the crates in the binary from the same
   tree, copies the licence texts of the Rust standard library from the
   toolchain it built with, packs the archive,
   and keeps the files for 90 days as a workflow artifact of that run, named
   `release-files-vX.Y.Z-<hash of release-checksums.txt>`.

   While it builds, three jobs look for advisories. See
   [The advisory checks](#the-advisory-checks). The files are kept only
   when all three pass.
3. It commits `release-checksums.txt` onto the pull request's branch
   (`chore(release): record the checksums of the vX.Y.Z release files`). The
   file names the version, the source id of the tree the files were built
   from, the id of the workflow run that built them, and the two hashes.
   `scripts/release-checksums.sh` documents the format.
4. It sets the status `release-advisories` of that commit to success, which
   records that the advisory checks passed, and then the status
   `release-checksums` to success, with the commit of `main` the files were
   built for in the description.

Only one "Prepare release" run works at a time; a second one waits. When the
pull request already holds checksums of files built from the same sources,
the run builds nothing. It sets both statuses to pending, runs the advisory
checks and sets both to success when they pass.

The built files exist in one place only, as an artifact of the run that
built them, and GitHub deletes every artifact of a run the moment "Re-run
all jobs" is used on it, whatever the new attempt then does. A re-run of the
failed jobs or of one job was seen to leave the artifacts alone. The
workflow does not find out which kind a re-run is, so a second attempt of a
"Prepare release" run refuses to work in every job, whichever it was. When
the open release pull request's checksums name that run, the attempt also
sets the status to failure, because the green status stood for files that
may be gone. A new run then puts things right: it builds again when the
files are gone, and sets the status to success without building when they
are still there.

The failure is set only when a job of the re-run reaches the step that
refuses: after a full re-run that is the first job, about ten seconds in.
Until then the old green status is still shown, over files that are already
deleted. It stands longer when the re-run waits because another "Prepare
release" run is in progress, when it is cancelled before that step, or when
its checkout fails. It is then corrected by the next push to `main` or the
next "Prepare release" run, both of which look for the files. This is one
more reason to merge only what you have just seen turn green yourself.

A "Prepare release" run that shows red can still be the run a release is
published from. A refused later attempt makes the run red, and after a
partial re-run its files are still there. The publish jobs do not read the
run's conclusion: they check which workflow the run is of, how and where it
was started, its commit, and that it has the artifact with the committed
hashes. A release published from a red run of that kind is as good as any
other, and this is expected.

**The status `release-checksums`** on the head of the release pull request:

| Status | Description starts with | Meaning |
|---|---|---|
| success | "Checksums of the vX.Y.Z release files, built for main at ..." or "The committed checksums ... match main at ..." | This commit holds the checksums of files built from exactly the sources a merge gives. Ready to merge. |
| pending | "Building the vX.Y.Z release files ..." | "Prepare release" is running. Wait. |
| pending | "Checking vX.Y.Z for advisories ..." | "Prepare release" is running. The checksums are current and the advisory checks aren't done. Wait. |
| pending | "The vX.Y.Z release files are not built ..." | Normal between releases, and after release-please rewrote its branch. Run "Prepare release" when you want to release. |
| pending | "main moved since the release files were built ..." | A push to `main` changed what a merge gives. Run "Prepare release" again. |
| pending | "The built vX.Y.Z release files can no longer be used ..." | The artifact expired or was deleted. Run "Prepare release" again. |
| pending | "The advisory checks have not passed for this commit ..." | The checksums are current, and `release-advisories` on this commit is pending or missing. Run "Prepare release". It builds nothing when the files are still there. |
| failure | "The advisory checks failed for this commit ..." | The checksums are current, and `release-advisories` on this commit is failure. See [The advisory checks](#the-advisory-checks). |
| failure | "Prepare release did not finish ..." or "The release pull request could not be checked ..." | Open the linked run. |
| failure | "Run N was re-run: its vX.Y.Z release files may be gone ..." | Someone re-ran the run that built the files. A full re-run has deleted them; a partial one has not. Do not merge. Start "Prepare release" anew: it builds again only if they are gone. |
| none | | No workflow has looked at this commit yet. Do not merge. |

The status is green only on a commit for which it was computed. A push to
`main` takes it away again, usually within about a minute, unless the push
leaves the merged tree as it was. That happens only if the "Release Please"
run of the push runs and gets as far as its status job. It does not when the
pushed commit skips workflows (`[skip ci]` and the like in its message), when
GitHub Actions is down or the run is cancelled, or when the job cannot post
the status. The green status then stays, on a commit it is no longer true
for. This is why step 4 of "Making a release" compares commits, and why the
publish job checks the sources again after the merge.

release-please rewrites its branch by force when a push changes the release
notes; that drops the checksum commit, and the new head gets "not built". A
push that changes no release note (a `chore:` commit, for example) leaves the
branch alone, and its head gets "main moved". Either way, run "Prepare
release" again when you want to release; a second checksum commit on top of
the first is fine.

No workflow pushes to `main`. The checksum commit goes to the release pull
request's branch only, and only as a fast-forward of the head the files were
built for.

`release-checksums.txt` is written by "Prepare release" and by nothing else.
CI fails a pull request that adds, changes or deletes it (the
`release-checksums.txt untouched` job), unless `github-actions[bot]` opened it
from a `release-please--` branch of this repository. On the release pull
request itself the job normally does not run at all, because CI waits for
approval there (step 3 of "Making a release"); the exception only keeps the
job from failing if someone approves those runs. That job catches a
mistake, such as a file edited by hand or carried along in a merge. It does
not stop anyone who means to get past it: a pull request runs its own copy of
the job and can change it, and the job is not required for merging. A reviewer
who sees `release-checksums.txt` in an ordinary pull request's diff rejects
it. A wrong file on `main` cannot get wrong files published, because the
publish job accepts only files of a "Prepare release" run as described under
"What is still trusted"; it can make a release unpublishable.

## The advisory checks

"Prepare release" runs three checks on the commit of `main` it was started
on. They're the CI jobs of the same names, and both workflows run the same
steps from `.github/actions/`.

| Job | Looks at | Accepted advisories are in |
|---|---|---|
| `Bridge advisories` | the libraries in the bridge JAR | `bridge/osv-scanner.toml` |
| `Security audit` | the crates in `Cargo.lock`, with `cargo audit` | `.cargo/audit.toml`, which doesn't exist while nothing is accepted |
| `Deny (licenses, advisories, duplicates)` | the crates in `Cargo.lock`, with `cargo deny` | `deny.toml` |

The status is pending while they run. If one of them fails, the run doesn't
keep the release files and commits nothing, and the status goes to failure.
That's also true when the pull request came with current checksums and a
green status from an earlier run. When files are being built, the two build
jobs still finish, and the status goes to failure only after them. That's
as long as the binary takes to build, four to six minutes in the
rehearsals. Until then it reads "Building ...". What the build jobs upload
is gone after a day, and nothing publishes from it.

What you do next depends on why the job failed.

| The job failed because | Do this |
|---|---|
| it found an advisory in a bridge library | [bridge/README.md](bridge/README.md#advisories) says how to fix or accept it. Do that on `main` with a pull request, then start "Prepare release" again. |
| it found an advisory in a crate that has a fixed version | Raise the crate on `main` with a pull request, then start "Prepare release" again. |
| it found an advisory in a crate and there's no version to move to | Check whether the linter runs the code it's about. If it doesn't, accept it as below, in a pull request to `main`. Then start "Prepare release" again. |
| a download failed (Maven Central answers HTTP 429, crates.io or GitHub is down) | Start "Prepare release" again. Don't re-run the failed job. |

`cargo audit` fails on a vulnerability. `cargo deny` fails on a
vulnerability too, and on a crate RustSec lists as unmaintained or unsound.
So an accepted vulnerability goes in both files below, and an accepted
unmaintained or unsound crate only in `deny.toml`. Put the reason in a
comment.

```toml
# deny.toml
[advisories]
ignore = ["RUSTSEC-0000-0000"]
```

```toml
# .cargo/audit.toml
[advisories]
ignore = ["RUSTSEC-0000-0000"]
```

`cargo audit` reads `.cargo/audit.toml` from the directory it runs in, which
is the root of the checkout in both workflows. Neither file has an expiry
date, so take the entry out when a fixed version is there.

A release run can only read caches saved by runs on `main`. CI on `main`
saves them, so a release run normally downloads nothing from Maven Central.
It has to download when the cache is gone. GitHub drops a cache nobody read
for 7 days, and a job only saves its cache when it passes.

The jobs get a token that can only read the repository, and no secret.

The checks read `main`, and the files are built from `main` merged with the
release pull request. The two differ in `CHANGELOG.md`,
`release-checksums.txt` and the version of `pg-migration-lint` in the two
Cargo files, and the workflow refuses anything else. So the dependencies
checked are the ones built.

The checks run when you start "Prepare release". Nothing looks again at
merge time, and publishing never looks at advisories. An advisory that comes
out in between is caught by the next CI run or the weekly one.

A failed check stays red. "Prepare release" keeps the result of the checks
in a second status on the same commit, `release-advisories`.

| `release-advisories` | Set by | Meaning |
|---|---|---|
| pending | the first job of a "Prepare release" run | This run's checks haven't passed. It stays pending when the run is cancelled or fails somewhere else. |
| success | the job that commits the checksums, or the one that confirms them | All three checks passed in this run. |
| failure | the job that reports a failed run | One of the three checks failed. |
| none | | "Prepare release" never checked this commit. |

`release-checksums` goes to success only on a commit whose
`release-advisories` is success. With failure it goes to failure, and with
pending or none it goes to pending. Every workflow sets the status through
the same script, `scripts/release/set-commit-status.sh`, and that script
reads `release-advisories` of the commit it's about to mark.

"Release Please" runs no check and never writes `release-advisories`. So
after a failed check it sets `release-checksums` to failure again, however
often you re-run it. Two pushes to `main` that leave the tree as it was end
at failure too. Only a new "Prepare release" run that passes turns the
status green.

Each commit has its own `release-advisories`. A commit pushed on top of the
checksum commit has none, so it can't go green before "Prepare release" ran
for it.

A new run starts by setting `release-advisories` back to pending, also on a
commit that was green. If the run then dies before its checks finish,
`release-advisories` stays pending and you start "Prepare release" again.

A "Release Please" run that reads a success just before a new "Prepare
release" run sets pending can post its own success right after it.
`release-checksums` is then green while `release-advisories` is pending.
Wait for a running "Prepare release" to finish before you merge. When it
ends, it sets `release-checksums` again. If it died without doing that, the
green stays until the next "Release Please" run. That happens when a cancel
also stops the job that reports the failure, or when that job can't post
the status. Then re-run the newest "Release Please" run, or start "Prepare
release" again.

Both are plain commit statuses. Anyone with write access to the repository
can set them by hand.

## The licences in the archive

The archive carries the licence texts that have to go along with the binary.

| Member | What it is |
|---|---|
| `LICENSE-APACHE`, `LICENSE-MIT` | The project's own licence files, byte for byte the ones in the repository. |
| `THIRD-PARTY-LICENSES.txt` | The licence text of every Rust crate compiled into the binary, and under each text the crates it covers. After the crates, the licence texts of what else is linked in: libpg_query with the PostgreSQL code in it, musl libc and the Rust standard library. |
| `THIRD-PARTY-LICENSES-RUST-STD.html` | The copyright notices of the Rust standard library and of the crates it is built from. It's `COPYRIGHT-library.html` of the Rust toolchain that compiled the binary, unchanged. |

Nobody writes `THIRD-PARTY-LICENSES.txt` by hand. It has three parts. The
`build` job of "Prepare release" writes the first: it runs cargo-about on
the tree it built the binary from, so that part lists the crates of that
`Cargo.lock`. `pack-release-files.sh` appends the second from
`linked-in-licences/`; see
[What is linked in besides the crates](#what-is-linked-in-besides-the-crates).
The third is the Rust standard library's, from the toolchain of the `build`
job; see [The Rust standard library](#the-rust-standard-library).

For the first part, `about.toml` says which crates count: the ones the
release target `x86_64-unknown-linux-musl` needs with the default features,
without build scripts, their dependencies and test dependencies. `about.hbs`
is the template. To see that part, run
`scripts/release/write-crate-licences.sh` with a cargo-about 0.9.3 in the
repository root.

`http-serde` ships no licence file. It gets a generic MIT text with
`<year> <copyright holders>` where the copyright line would be. `ryu` and `sync_wrapper` ship an Apache-2.0 file, but cargo-about
doesn't use it and prints its own Apache-2.0 text for them. Their files name
no copyright holder either.

`aws-lc-sys` and `aws-lc-rs` each keep all their licence texts in one
`LICENSE` file. `about.toml` points cargo-about at that file and holds its
SHA-256. The `aws-lc-sys` `LICENSE` is printed four times, once under each of
its licence headings (Apache-2.0, BSD-3-Clause, ISC, MIT). When a Dependabot
bump of either crate changes its `LICENSE`, cargo-about warns and still exits
0. `write-crate-licences.sh` fails when cargo-about prints anything, so the
`Crate licences (release archive)` job fails until you've read the new text
and updated the checksum in `about.toml`.

`pg_query` ships no licence file either. Its `LICENSE` is in its repository,
and `about.toml` has a `git` clarification for it: cargo-about downloads the
file from GitHub, from the commit the crate was published from, and uses it
when it has the SHA-256 in `about.toml`. When the download fails,
cargo-about warns and exits 0, `write-crate-licences.sh` fails without
writing a file, and the job fails. In CI, run the job again. In "Prepare
release", start a new run. cargo-about 0.9.3 can take a clarification's
text only from the crate or from its repository, so the download can't be
replaced by a file in this repository. When a new `pg_query` version has another `LICENSE`,
the job fails until you've read it and updated the checksum.

Any other message from cargo-about fails the job too. A run that's right
prints nothing. If it says a crate has no licence field, add a `clarify`
section for that crate to `about.toml`, the way `aws-lc-sys` has one.

`pack-release-files.sh` refuses to write checksums for an archive that
doesn't hold exactly the five members, and the publish job checks the
members again and compares the two licence files with the tagged commit's.

### What is linked in besides the crates

The binary is linked statically. Besides the crates it holds C code from the
`pg_query` crate, musl libc and the Rust standard library. The texts of the
C code are files in `linked-in-licences/`. `INDEX` in that directory lists
them, each with its SHA-256 and the heading it gets in the archive.
`pack-release-files.sh` appends them to `THIRD-PARTY-LICENSES.txt` in that
order. The texts of the standard library are not checked in; see
[The Rust standard library](#the-rust-standard-library).

Every file is a byte for byte copy of what its source ships. Don't type or
edit one.

| File | What it is | Where it comes from |
|---|---|---|
| `libpg_query-LICENSE` | libpg_query, the C library in the `pg_query` crate | `LICENSE` of `pganalyze/libpg_query` on GitHub, at the commit the `libpg_query` submodule of `pganalyze/pg_query.rs` points to |
| `postgresql-COPYRIGHT` | The PG sources in libpg_query | `COPYRIGHT` of `postgres/postgres` on GitHub, at the tag of the PG version libpg_query has (`PG_VERSION` in `libpg_query/pg_query.h` of the crate; `REL_18_6` for 18.6) |
| `upb-LICENSE` | upb, the Protobuf runtime in libpg_query | `vendor/upb/LICENSE` of `pganalyze/libpg_query`, same commit |
| `utf8_range-LICENSE` | utf8_range, part of that upb | `vendor/upb/third_party/utf8_range/LICENSE` of `pganalyze/libpg_query`, same commit |
| `xxhash-notice` | xxHash, in libpg_query | The comment at the top of `libpg_query/vendor/xxhash/xxhash.h` in the crate, its first 34 lines. libpg_query has no separate licence file for xxHash. |
| `musl-COPYRIGHT` | musl libc | `COPYRIGHT` in `musl-VERSION.tar.gz` from `musl.libc.org/releases/`; see [musl libc](#musl-libc) |

The commit of `pganalyze/pg_query.rs` that a crate version was published
from is in `.cargo_vcs_info.json` in the crate.

A pack fails, before anything is packed, when a text the `INDEX` lists is
missing, empty or doesn't have the SHA-256 in the `INDEX`, and when the
directory holds a file the `INDEX` doesn't list. `test-release-scripts.sh`
runs the same check on every pull request.

That check doesn't know what the binary is built from. A new `pg_query`
version needs a person: `test-release-scripts.sh` fails until the headings
in the `INDEX` name the version in `Cargo.lock`. Fetch the five files for
the new version again, replace the ones that changed, and update their
SHA-256 and the versions in the headings.

### The Rust standard library

The release is built with the stable Rust toolchain of the day, so its
licence texts are not checked in. They come from the toolchain that compiles
the binary. Right after the build, the `build` job runs
`scripts/release/collect-toolchain-licences.sh`, which copies these files
from the toolchain (`rustc --print sysroot`):

| File in the toolchain | What it is |
|---|---|
| `share/doc/rust/COPYRIGHT-library.html` | The copyright notices of the standard library and of the crates it is built from, with the licence texts of those crates. About 1.5 MB. |
| `share/doc/rust/licenses/ID.txt` | The text of each licence the page names for the standard library's own files. For Rust 1.100 that's `Apache-2.0`, `MIT`, `BSD-2-Clause`, `LLVM-exception` and `Unicode-3.0`. The script reads the list from the page. |

rustup's `rustc` component ships both, and every rustup profile installs
that component, so the workflow installs nothing extra for them. The
`COPYRIGHT`, `LICENSE-MIT` and `LICENSE-APACHE` at the top of Rust's
download archives are not installed by rustup. The page says what
`COPYRIGHT` says, for the standard library.

The script also writes down `rustc --version --verbose` and the musl version
(see [musl libc](#musl-libc)). The files go to the `record-checksums` job as
the artifact `built-toolchain-licences`, next to `built-binary`.

`pack-release-files.sh` puts the page into the archive as
`THIRD-PARTY-LICENSES-RUST-STD.html`. It's a separate member because it's
HTML: a browser shows it as Rust wrote it, and inside a text file it would
be 1.5 MB of markup. The licence texts go to the end of
`THIRD-PARTY-LICENSES.txt`, under a heading with the output of
`rustc --version --verbose` and the SHA-256 of the page.

The pack fails, and packs nothing:

- when one of those files is missing or empty. The message names the file.
  There's no fallback. If a future Rust no longer ships a file, find out
  which rustup component has it and add that component to
  `Install Rust stable` in `prepare-release.yml`, or change the script if
  Rust moved the text.
- when the binary doesn't name the toolchain the texts came from. rustc
  writes `rustc version X.Y.Z (HASH DATE)` into every binary it compiles
  (the `.comment` section), and the script looks for exactly the version the
  `build` job wrote down. So the archive never holds the texts of another
  Rust than the binary's. This also fails if the release profile ever strips
  that section from the binary.
- when the page isn't laid out as the script expects, so that it can't tell
  which licences the page names. Read the new page and change
  `std_licence_ids_are_read` in `scripts/release/common.sh`.

A new Rust version needs nothing from a person as long as the pack passes.

### musl libc

The binary is linked statically with musl libc. It's the `libc.a` that Rust
ships in the `rust-std` component of the target
(`lib/rustlib/x86_64-unknown-linux-musl/lib/self-contained/libc.a`), not the
one of `musl-tools` from apt. `musl-tools` gives the build `musl-gcc` and
the musl headers, which the `cc` crate compiles libpg_query with. A
rehearsal release was checked: `vfprintf`, `getaddrinfo`, `realpath` and
the `malloc` in its binary are, instruction for instruction, the ones in
Rust's `libc.a`.

The toolchain ships no licence file for musl, so `musl-COPYRIGHT` is checked
in. Its heading in the `INDEX` starts with `musl libc X.Y.Z,`, the version
the text is for.

`collect-toolchain-licences.sh` reads the version of the toolchain's
`libc.a` in the `build` job. musl keeps it as a string in the member
`version.lo`, and the script reads it with `ar` and `strings`. The pack
fails when that version isn't the one in the heading, and when the version
can't be read. The message says which version the toolchain links and which
one the text is for.

When it fails because Rust moved to a new musl:

1. Download `musl-X.Y.Z.tar.gz` for the version in the message from
   `musl.libc.org/releases/` and check its signature or hash.
2. Copy its `COPYRIGHT` over `linked-in-licences/musl-COPYRIGHT`.
3. In `linked-in-licences/INDEX`, put the new SHA-256 and the new version in
   the line of `musl-COPYRIGHT`.
4. Merge that as a `chore:` pull request, then start "Prepare release"
   again.

### A crate with a licence that isn't accepted

`accepted` in `about.toml` and `allow` in `deny.toml` are the same list. A
test fails when they differ. A crate under any other licence fails two CI
jobs on the pull request that brings it in: `Deny (licenses, advisories,
duplicates)` and `Crate licences (release archive)`. If it gets to `main`
anyway, the `deny` job and the `build` job of "Prepare release" fail, and
nothing is committed.

Read the licence first. If the binary may ship under it, add its SPDX id to
both lists, in the pull request that fails. On a Dependabot pull request,
push that commit to its branch, or merge the two-line change to `main` first
and let Dependabot rebase. If the licence isn't acceptable, the crate can't
come in.

### Moving cargo-about

`scripts/ci/install-cargo-about.sh` pins the cargo-about version and the
SHA-256 of its archive. Change both constants in one pull request. The
`Crate licences (release archive)` job then runs the new version. Dependabot
doesn't propose new versions of it.

## Moving the Maven image

The bridge JAR of a release is built in the image that the `build` stage of
`bridge/Dockerfile` names as `maven:TAG@sha256:DIGEST`. "Prepare release"
reads it from there with `scripts/release/bridge-build-image.sh` and builds
nothing when the line is not in that form. `Dockerfile.test`, in which CI
runs the bridge's tests, names the same image in its `bridge-build` stage.

A maintainer moves the image, in a pull request of its own:

1. Choose the tag: the full Maven version and the Java version the bridge
   is built with, such as `3.9.16-eclipse-temurin-21`.
2. Read the digest of the tag's image index from the registry:

   ```bash
   docker buildx imagetools inspect maven:3.9.16-eclipse-temurin-21
   ```

   The `Digest:` line at the top is the one to use. It names the index of
   all platforms, not the image of one.
3. Write the same `maven:TAG@sha256:DIGEST` in both files: the `build` stage
   of `bridge/Dockerfile` and the `bridge-build` stage of `Dockerfile.test`.
4. Run `bash scripts/tests/test-release-scripts.sh`. It fails when the two
   files name different images, or when `bridge/Dockerfile` is no longer a
   file the release workflow reads an image from.

In the pull request the same suite runs in the `Download script test` job,
and a change to `Dockerfile.test` starts the `Dockerfile.test` workflow,
which builds the bridge in the new image and runs its tests. Neither is a
required check: the ruleset on `main` requires none, so look at both before
merging.

Do this when a new Maven or Temurin release is out, and when the image of
the current tag was rebuilt (the registry then has another digest for it).
Dependabot is configured never to propose another tag for this image: it
reads the Java version in the tag as a build number and would propose images
with a later Java. It may open a pull request that changes only the digest
in both files; whether the hosted service does that is not known, so do not
wait for one.

The image decides the Maven and the JDK, not the Maven plugins: `bridge/pom.xml`
names the version of every plugin a build runs, Dependabot proposes their
updates, and `maven-enforcer-plugin` fails a build that runs a plugin the POM
gives no version, or that runs on a Maven outside the range the POM names:
3.9 or a later 3.x, and no Maven 4, its alpha, beta and rc versions
included. A plugin run from the command line only, as
`maven-dependency-plugin` is in the Dockerfiles, is called as
`groupId:artifactId:goal`, which takes the version from the POM, and is
listed in the `additionalPlugins` of the enforcer rule.

## Making a release

1. **Check the release pull request.** Read the changelog it proposes: is
   this the release you want to make? Its commits are release-please's
   `chore(main): release X.Y.Z`, possibly followed by `chore(release): record
   the checksums of the vX.Y.Z release files` from earlier preparations, all
   by `github-actions[bot]`. This look saves a build of the wrong thing; the
   review that counts is the one in step 4, on the commit that is merged.

   Make sure nothing is about to be merged into `main`, and that no "Release
   Please" run is in progress.
2. **Start "Prepare release"**: Actions, "Prepare release", "Run workflow",
   branch `main`. It takes as long as a release build, several minutes.
3. **Wait for the green status.** The newest commit of the pull request must
   be the checksum commit, and its `release-checksums` status must be
   **success**. The status is not a required check, so GitHub does not stop a
   merge without it. Nothing else in CI runs on the release pull request. Its
   commits are pushed with `GITHUB_TOKEN`, and for each such push GitHub
   creates the pull request's workflow runs ("CI" and the others that run on
   pull requests) but does not start them: they wait for approval, with no
   jobs. The pull request therefore shows workflows awaiting approval and a
   merge state of "unstable", and after the merge those runs are listed as
   failed runs without jobs. All of that is expected. There is no need to
   approve them; the release is built from the merged tree, which "Prepare
   release" has checked, not from anything those runs would do. While the
   run builds, do not re-run it (see the top of this page).
4. **Read "Files changed" on the green commit, then merge at once.** The
   branch can have changed since step 1, so the review is done, or done
   again, now, on the head that carries the green status: CI does not run on
   the release pull request, and its branch is built and merged as it is.
   - The workflow has checked, for this head and the commit of `main` named
     in the status, that merging changes only `CHANGELOG.md`, `Cargo.toml`,
     `Cargo.lock` and `release-checksums.txt`, that after the merge the two
     Cargo files differ from that commit's in nothing but the version of
     `pg-migration-lint`, and that `release-checksums.txt` is what the
     workflow wrote. You do not have to read those three.
   - Nothing has checked what `CHANGELOG.md` says. Read its diff: it is the
     release notes of this release, and nothing else.

   Merge with a squash merge, the only kind the ruleset on `main` allows, and
   merge nothing else into `main` between the moment the status turned green
   and this merge. Do not edit `release-checksums.txt`. Before you merge,
   compare the commit named in the status description ("... main at
   0123456789ab ...") with the head of `main`: they must be the same commit.
   If they differ, something was merged in between, whatever colour the
   status has: go back to step 2.
5. **Watch the "Release Please" run of the merge commit.** `Upload release
   assets` checks the committed checksums against the prebuilt files and
   publishes them with their `.sha256` assets; `Move major version tag` then
   moves `vN`, or creates it for the first release of a major version.
6. If `Move major version tag` fails, move the tag by hand as the job's
   error message says. `GITHUB_TOKEN` is said not to be allowed to move a
   tag past a commit that changes files under `.github/workflows` (an HTTP
   403); in a rehearsal the move past such a commit succeeded, so whether
   and when that happens is not known.

## When the status does not turn green

- **"Prepare release" failed.** The status is failure and links to the run.
  - "main has moved ... while the release files were built", or the same
    about the release branch: something was merged during the build. Nothing
    was committed. Start "Prepare release" again.
  - "There is no open release pull request": nothing since the last release
    calls for a release, or release-please has not run yet.
  - "changes files a release does not change", `Cargo.toml` or `Cargo.lock`
    "differs from the base branch's in line N", "does not start from one
    commit of the base branch", or merging "gives a tree that differs from
    that commit's in more than" the four files: the branch holds more than a
    release changes, or has a history release-please does not make. Find out
    who pushed what before doing anything else. In one past release (2.16.1)
    it was release-please itself: its `Cargo.lock` took a dependency update
    back that had been merged minutes before. Such a branch is refused now;
    the next push to `main` that changes the release notes makes
    release-please write it anew.
  - "does not merge cleanly": `main` has changed a file the release pull
    request also changes, so GitHub cannot merge the pull request either. The
    next push that changes the release notes makes release-please rewrite its
    branch on top of `main`.
  - A build error is fixed by a pull request to `main` like any other; then
    start "Prepare release" again.
  - `Bridge advisories`, `Security audit` or `Deny` failed: see
    [The advisory checks](#the-advisory-checks). The status doesn't go to
    success again until a new "Prepare release" run passes.
- **"Prepare release" was cancelled.** The status goes to failure, "Prepare
  release did not finish". It stays as it was when the run was cancelled
  before its first job had finished. It stays pending, "Building ..." or
  "Checking ...", when the cancel also stopped the job that reports the
  failure, or when it landed in the first job after that job had set the
  pending status. Start it again in every case.
- **A re-run of an earlier "Prepare release" run failed at once** with "This
  is attempt 2 of workflow run ...". It always does. If it was "Re-run all
  jobs", it has deleted the files that run had built. If the release pull
  request's checksums name that run, its status is now failure either way.
  Start the workflow anew; before the merge nothing is lost but, after a
  full re-run, the build time. After the merge, run the publish jobs: they
  publish if the files are still there, and otherwise see "When the release
  job fails".
- **A run failed with "This run is for main at ..., and main is now at
  ...".** `main` moved. At the start of a run it means the run waited in the
  queue, and no status was set. At the end, in `Confirm the committed
  checksums`, it means `main` moved while the advisory checks ran, and the
  status is failure. Start the workflow anew.
- **"Prepare release" was started on another branch.** It fails in its first
  job and builds nothing. Start it on `main`.
- **The status is pending "main moved" though "Prepare release" succeeded.**
  A push to `main` came after it, or in the moment it committed. Start it
  again.
- **The status is pending "The advisory checks have not passed for this
  commit".** The checksums are fine. No "Prepare release" run has passed its
  advisory checks on this commit since the last one started. That run may
  still be going. It may have been cancelled, or failed in a job that isn't
  one of the three checks. Start "Prepare release". It builds nothing when
  the files are still there.
- **Someone pushed to the release branch by hand.** The new head has no
  status. Look at what was pushed, then start "Prepare release".

Starting "Prepare release" anew is always safe before the release pull
request is merged: the new run builds from what `main` and the pull request
are at that moment, and commits only if neither moved during the build.
"Re-run jobs" on an earlier run is not the same thing, and is never right:
it builds nothing, and "Re-run all jobs" deletes the files the run had
built by starting.

## Running the publish jobs again

The publish jobs (`Choose the release to publish`, `Upload release assets`,
`Move major version tag`) of "Release Please" can be run again as often as
needed, as long as nobody has used "Re-run all jobs" on the "Prepare
release" run that built the files. Re-running the publish jobs deletes
nothing that matters: they
keep no artifacts of their own. They build nothing and make the same checks
every time, so a second run publishes the same bytes or nothing. When the
release has its four files already, a second run deletes them and uploads
them again, the same bytes under new asset ids, so there is a short moment
in which the release has no files or not all of them, and a download in
that moment fails. There are two ways, and one way that does not work:

- **"Re-run failed jobs"** on the run of the merge commit works. It keeps the
  outputs of the `release-please` job, which say that a release was made.
- **Start "Release Please" by hand**: Actions, "Release Please", "Run
  workflow", branch `main`, `tag` set to the release's tag, such as `v3.0.1`.
  This works whenever the tag and its GitHub release exist. It is the only way
  when the `release-please` job itself failed after it had made the tag, or
  when the run of the merge commit is gone. Started on any other branch, or
  with anything but `vX.Y.Z`, it fails without publishing.
- **"Re-run all jobs" does not publish.** release-please runs again, finds
  the release made already and reports no new release, so the publish jobs are
  skipped. Nothing breaks; use one of the two ways above.

## When the release job fails

`Upload release assets` fails, publishes nothing and leaves `vN` where it was
when the tagged commit does not vouch for the prebuilt files. Its error
message says which case it is:

| Message | Cause | Can it be published? |
|---|---|---|
| the commit has no `release-checksums.txt`, or the file is for another version | The pull request was merged without "Prepare release" having run for it. | No |
| the files were built from other sources | A commit reached `main` between the build and the merge. | No |
| the workflow run has no artifact that can still be downloaded | Someone used "Re-run all jobs" on the "Prepare release" run that built the files, which deletes them; or the pull request was merged more than 90 days after its files were built; or the run or the artifact was deleted. | No |
| the commit of the tag is not in the history of `main` | A tag typed by hand that is no release, or a tag that was moved. | No |
| the workflow run is not a run of `prepare-release.yml` started by hand on `main` at a commit in the history of the tag with the same tree | `release-checksums.txt` was not written by "Prepare release" on `main`. Treat it as an incident. | No |
| a file does not have the committed hash | The artifact is not what the workflow built. Run the job again once; if it repeats, treat it as an incident. | No |
| the archive has the committed SHA-256, but it is not an archive a release publishes | The archive that was built does not hold exactly the binary, the two licence files of the tagged commit, `THIRD-PARTY-LICENSES.txt` and `THIRD-PARTY-LICENSES-RUST-STD.html`. The message says what is wrong. `pack-release-files.sh` checks the same before it writes checksums, so this should not happen. | No |
| could not ask for the run, could not read the release, or a download failed | A GitHub API error. | Yes: run the publish jobs again |

In every "No" row where release-please made the tag, release `vX.Y.Z` is dead.
Its tag is on a commit that has no checksums for it, or whose checksums match
no file that may be published, and neither the commit nor what the tag means
to those who have seen it can be changed afterwards. Rebuilding is not a way
out: a new build has other hashes. What that leaves behind. The next patch
release fixes `@main` and moves `vN`. `@vX.Y.Z` and commit SHA pins from the
dead release up to the patch release fail for good:

- release-please has already made the tag and a GitHub release without files.
- The Action fails for `@vX.Y.Z`, for the commit SHA of the tag, **and for
  `@main` and every later commit** up to the next release commit. They all
  name release `X.Y.Z`, by the tag or in `Cargo.toml`, and it has no files.
  Nothing is downloaded. What the log says depends on `release-checksums.txt`
  at that commit:
  - It is for another version, because the pull request was merged without
    "Prepare release". The run stops before it looks the release up: "is not
    the commit of a release whose files were built". There is no "is verified
    against" line.
  - It is for `X.Y.Z`, as in the other "No" rows. The log says the release
    "is verified against the SHA-256 values committed in
    release-checksums.txt". That line only names where the hashes would come
    from. The run then fails with "release vX.Y.Z ... has no ... asset" and
    says to run the job again if the release was just made. Running it again
    does not help.
  - There is none, which only 3.0.0 merged without "Prepare release" can
    have. The log says the release "is verified against its own .sha256
    assets" and then fails with the same "has no ... asset" error.
- `@vN` keeps working on the previous release of the same major. When the dead
  release is the first of its major, as 3.0.0 is, there is no `vN` tag yet
  and no previous release for it: `@vN` does not exist until the patch release
  is published.
- Dependabot and Renovate see the new tag and open pull requests that pin
  users to the dead release. Those pull requests fail in the users' CI. The
  sooner the patch release is out, the fewer of them there are.
- Downloads by hand from the releases page find no files.

To recover, publish the next patch version as soon as possible:

1. Edit the GitHub release `vX.Y.Z`: say in its notes that it was withdrawn,
   has no files, and which version replaces it. Keep the release and the tag,
   so that release-please counts from them. Do not delete or move the tag:
   update tools have seen it.
2. Merge a pull request to `main` whose squash commit message makes
   release-please propose a release, for example a `fix:` commit that
   describes the republish, with the footer `Release-As: X.Y.(Z+1)` if the
   version should be forced.
3. release-please opens a new release pull request. Follow "Making a release"
   from step 1, and this time merge only on the green status.

The same holds when the files were lost after a good merge, because someone
used "Re-run all jobs" on the "Prepare release" run before the publish jobs
had succeeded: the release cannot be published, running the publish jobs
again does not help, and the way out is to withdraw it and release the next
patch version. Once a release is published, its files are release assets
and a download no longer depends on the run; only publishing it again by
hand does, and a rehearsal saw that fail for a published release whose run
had been re-run in full.

## The first release with checksums

`main` has no `release-checksums.txt` before 3.0.0, and nothing needs to be
done about that. The open release pull request gets the status "The v3.0.0
release files are not built" from the first push to `main` after these
workflows are merged, "Prepare release" adds the file on the pull request's
branch, and the merge brings it to `main`.

## Rehearsing in a scratch repository

The workflows cannot be run locally. `scripts/tests/test-release-scripts.sh`
tests every script they run, against a stubbed `gh` and scratch git
repositories. Of the workflow files it only reads how the advisory jobs are
wired. It doesn't run them. After a change to
`.github/workflows/release-please.yml`,
`.github/workflows/prepare-release.yml` or `scripts/release/`, rehearse in a
scratch repository: a copy with Actions enabled and "Allow GitHub Actions to
create and approve pull requests" switched on.

- Push the tag of the last release, and its major version tag, along with
  `main`. Without them release-please does not know the last release and
  proposes the wrong version.
- To bring a scratch repository you already have up to date, merge one pull
  request there that makes every file the same as on the project's `main`,
  except `CHANGELOG.md`, `release-checksums.txt` and the version of
  `pg-migration-lint` in `Cargo.toml` and `Cargo.lock`. Those stay as the
  scratch repository has them, or release-please loses count. Give the pull
  request a `feat!:` title when the next release should be the first of a
  major version, the release that creates `vN`. If the merge changes
  `.github/dependabot.yml`, Dependabot runs (see below).
- A ruleset on `main` that requires pull requests and allows squash merges
  only makes the rehearsal like the real repository. A private repository
  of an account on GitHub's free plan can't have one. The rulesets API
  answers HTTP 403, "Upgrade to GitHub Pro or make this repository public
  to enable this feature". The rehearsal works without it. What's then not rehearsed is that GitHub refuses a
  direct push to `main` and any merge but a squash, so merge every pull
  request as a squash yourself.
- The repository's own files switch on weekly scheduled workflows and
  Dependabot in the copy too. They use Actions minutes until the scratch
  repository is deleted, so delete it when the rehearsal is over, or disable
  them there. A push to the scratch `main` that changes
  `.github/dependabot.yml` makes Dependabot run at once. It can open several
  pull requests. Each starts CI, and most start `Dockerfile.test` too, about
  30 Actions minutes a pull request if left to finish. You can cancel those
  runs.
- Workflow runs on the release pull request wait for approval and show as
  failed runs without jobs after the merge, as in the real repository (step
  3 of "Making a release").

1. Merge a `feat:` pull request. Check that a release pull request appears
   and that its head gets the pending status "release files are not built".
   Check that the run built nothing.
2. Start "Prepare release" on `main`. Check the pending "Building" status,
   that the three advisory jobs ran and passed, then the checksum commit on
   the release branch and the success status on it, naming the commit of
   `main`. Check that the commit also has the status `release-advisories`,
   success, and that the commit below it has it as pending.
3. Start "Prepare release" again. Check that it builds nothing and sets the
   status to pending "Checking ..." and `release-advisories` to pending.
   Check that it runs the three advisory jobs, and that `Confirm the
   committed checksums` sets both to success after them.
4. Merge a `chore:` pull request. Check that the release branch is untouched
   and that its head goes to pending "main moved" within about a minute.
5. Start "Prepare release" again. Check that a second checksum commit appears
   and is green.
6. Test the refusal of a re-run: use "Re-run all jobs" on the "Prepare
   release" run of step 5. This destroys the files that run built, which is
   what the step is for; never do it outside a rehearsal. Check that the run
   fails in its first job with "This is attempt 2 of workflow run ...",
   builds nothing, lists no artifacts any more, and that the status of the
   release pull request's head, which was green, turns to failure "Run N was
   re-run ..." within half a minute of the re-run. Then start
   "Prepare release" anew and check that it builds again, commits a third
   checksum commit and sets the green status. A re-run of one job of a green
   run is refused in the same way, keeps the artifacts, and a new run then
   sets the status to success without building.
7. Start "Prepare release" on another branch. Check that it fails in its
   first job, and that nothing is committed and no status changes.
8. Merge the release pull request. Check that the release has four assets
   whose hashes are the ones in `release-checksums.txt` at the tag, and that
   `vN` moved, or was created if the release is the first of its major
   version. Download the archive and check that `tar -tzf` lists
   `pg-migration-lint`, `LICENSE-APACHE`, `LICENSE-MIT`,
   `THIRD-PARTY-LICENSES.txt` and `THIRD-PARTY-LICENSES-RUST-STD.html`, that
   `THIRD-PARTY-LICENSES.txt` names the crates of `Cargo.lock`, and that its
   Rust standard library heading has the `rustc` version the build log
   shows.
9. Start "Release Please" by hand on `main` with that tag. Check that it
   publishes the same four files again (they get new asset ids).
10. Use the Action from the scratch repository at that commit SHA and look for
   the log line that says the release is verified against the committed
   checksums. Right after the release, `@vN`, `@vX.Y.Z` and `@main` are
   that same commit. Each installs the same release and prints the same
   line.
11. For the failure path, in a second round: merge another pull request after
    the green status and merge the release pull request without preparing
    again. Check that `Upload release assets` fails with "built from other
    sources", publishes nothing and leaves `vN` where it was.

The advisory checks, in a round of their own before the release pull request
is merged:

1. Make a check fail while the files still have to be built. Merge a
   `chore:` pull request that takes `"MIT"` out of the `allow` list in
   `deny.toml`, then start "Prepare release". Check that `Deny` fails and that the status goes
   from pending "Building ..." to failure "Prepare release did not finish".
   The failure comes when the build jobs are done, one binary build (four to
   six minutes) after `Deny` failed. Check that `Commit the checksums of the release files` is
   skipped, that the release branch has no new commit, and that the run has
   no `release-files-...` artifact. The build jobs leave `built-binary`,
   `built-toolchain-licences`, `built-crate-licences` and
   `built-bridge-jar`. Merge a `chore:` pull request that puts `"MIT"`
   back. If the release pull request held current
   checksums before this step, the tree is now the one they were built
   from: the status stays failure and reads "The advisory checks failed for
   this commit", and a new "Prepare release" builds nothing and ends green.
   If it held none, the new run builds and commits them.
2. Make a check fail when the checksums are current. The tree can't change
   for this, so the failure has to come from outside. In the scratch
   repository's settings, under Actions, General, allow only selected
   actions, and list every action the workflows use but
   `Swatinem/rust-cache`. Wait for running CI to finish first. In a run
   that's under way, a job that uses the action and hasn't started yet
   fails. Start "Prepare release". Check that nothing is built, that the
   green status goes to pending "Checking ...", that
   `Security audit` fails, that `Confirm the committed checksums` is skipped
   and that the status ends at failure "Prepare release did not finish".
   Check that `release-advisories` on the same commit is failure.
3. Check that the failure stays. Leave the actions setting as it is.
   `ci.yml` names `Swatinem/rust-cache` in its own steps, so every run of
   the CI workflow is a startup failure with no jobs. Merge the two pull requests below without waiting
   for CI. A scratch repository without a ruleset has no required checks,
   so nothing stops the merge.
   - Use "Re-run all jobs" on the newest "Release Please" run. Check that
     `release-checksums` is set again and is failure, "The advisory checks
     failed for this commit".
   - Merge a `chore:` pull request that adds a file, then one that deletes
     it again. Check that the status goes to pending "main moved" after the
     first and to failure "The advisory checks failed for this commit" after
     the second.
   - Allow all actions again and start "Prepare release". Check that it ends
     green without building, with `release-advisories` at success.
4. Start "Prepare release" with current checksums and cancel the run while
   the advisory jobs run. Check that `Report that the release was not
   prepared` runs and that the status ends at failure. Check that
   `release-advisories` is still pending. Re-run the newest "Release Please"
   run and check that `release-checksums` goes to pending, "The advisory
   checks have not passed for this commit". Start "Prepare release" and
   check that it ends green.

The job tokens can read and write `release-advisories`. In the rehearsals
GitHub returned a status right after it was set, every time. If it ever
doesn't, a run that passed ends at
pending "The advisory checks have not passed for this commit", and a re-run
of the newest "Release Please" run sets it right.
