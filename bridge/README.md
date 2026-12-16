# Liquibase Bridge JAR

A Java program that embeds Liquibase as a library and produces structured JSON output mapping changesets to their generated SQL statements. This enables `pg-migration-lint` to lint Liquibase changelogs with exact changeset-to-SQL traceability and line number mapping.

## What it does

The bridge takes a Liquibase changelog file as input, iterates through all changesets, generates the SQL that Liquibase would produce for PostgreSQL, and outputs a JSON array to stdout:

```json
[
  {
    "changeset_id": "20240315-1",
    "author": "dev",
    "sql": "CREATE TABLE orders (id INTEGER, status TEXT);",
    "xml_file": "db/changelog/20240315-create-orders.xml",
    "xml_line": 1,
    "run_in_transaction": true
  }
]
```

`xml_file` and `xml_line` are named for XML but hold the file and the changeset's line for every changelog format. `xml_file` is the file the changeset is written in, as the path Liquibase read it from (`getChangeLog().getPhysicalFilePath()`, normalized and without a leading slash), and never the `logicalFilePath` Liquibase records the changeset under: that path is not in the output. Line N of `sql` stands for line `xml_line + N - 1` of the file:

- XML: `xml_line` is the line that holds `id="..."`, and `sql` has one statement per line.
- Formatted SQL: `xml_line` is the `--changeset` line. Each statement is found in the lines of the changeset (`StatementFinder`) and laid out on the line it starts on (`LineAlignedSql`), with blank lines for the lines that hold no statement.
- YAML and JSON: `xml_line` is the line of the `changeSet` key (`ChangelogFile` reads the file with SnakeYAML, which Liquibase uses for both). The statements of a change are on the line that names the change; those of a `sql` change are looked for in its lines first.

A formatted SQL, YAML or JSON changeset the bridge does not find in its file has `xml_line` 1 and every statement on line 1 of `sql`, and the bridge counts it in one warning on stderr. An XML changeset it does not find has `xml_line` 1 and one statement per line.

A `sqlFile` change, and a `createProcedure` or `createView` change written with `path`, has its SQL in a file of its own. The bridge has Liquibase read that file, through the same resource accessor and under the same rules as every other file a changelog names (see below), so `relativeToChangelogFile`, `splitStatements`, `endDelimiter`, `stripComments`, `encoding` and `${property}` substitution are Liquibase's. A change whose `dbms` leaves PostgreSQL out has no SQL and its file is not opened; when that `dbms` holds a name Liquibase knows no database by (`pg`), the bridge says so on stderr. A statement of comments alone is left out. Each such change is an entry of its own, in the order Liquibase runs the changes of the changeset, and only such an entry has these keys:

```json
  {
    "sql_file": "db/sql/20240316-index-orders.sql",
    "changeset_id": "20240316-1",
    "author": "dev",
    "sql": "\n\nCREATE INDEX orders_status_idx ON orders (status);",
    "xml_file": "db/changelog/20240316-index-orders.xml",
    "xml_line": 7,
    "run_in_transaction": true
  }
```

`sql_file` is the file's path under the resource root that holds it, or its absolute path when no root does, and with `--search-path` the entry also has `sql_file_search_path`, the root it was found in. Line N of `sql` is line N of `sql_file`: each statement is on the line it starts on, without the comment lines above it. `xml_file` and `xml_line` still say where the changeset is. The changes of the changeset that are written in the changelog are in entries before and after it, on the lines they would have without it. For a changelog without these changes the output is byte for byte what it was before the bridge read them.

A change whose SQL the bridge does not have is left out alone, and the other changes of its changeset are emitted on their lines. That is a change whose rows are in a CSV file, which the bridge does not read (`loadData`, `loadUpdateData`), a change for which Liquibase throws (`stop`, for one, and a `sqlFile` whose file is not found, with the reason `file not found: <path>, ...`, or whose `encoding` Java does not have, `unknown encoding <name>`), and a change the bridge never runs (`executeCommand`, `customChange`, see below). For each the bridge prints one line on stderr, `Warning: Skipped change 'loadData' of changeset '<id>' (<file>): <reason>`, and a last line that counts the changes of the first two kinds, not those it never runs. A change without SQL, such as `output`, gets no line. A changeset left without SQL has no entry.

The Rust side (`src/input/liquibase_bridge.rs`) parses this JSON and feeds the SQL into the standard linting pipeline.

## Building

No local Java or Maven installation is required. Everything is built inside Docker.

### Using the build script

```bash
./bridge/build.sh
```

This builds the Docker image and extracts the fat JAR to `tools/liquibase-bridge.jar`.

### Using Make

```bash
cd bridge/
make            # Build and extract JAR to ../tools/
make image-only # Build Docker image only
make clean      # Remove JAR and Docker artifacts
```

### Manual Docker commands

```bash
# Build the image
docker build -t pg-migration-lint-bridge bridge/

# Extract the JAR
docker create --name bridge-extract pg-migration-lint-bridge
docker cp bridge-extract:/app/liquibase-bridge.jar tools/
docker rm bridge-extract
```

## Tests and golden files

The Java tests need no local Java either. From the repository root:

```bash
make bridge-verify
```

This builds `Dockerfile.test`, then runs every Rust test with `--features bridge-tests` in the image, and after them the clippy command CI runs: all targets, so test code too, with the `bridge-tests` and `docgen` features. The build runs the Java tests. `GoldenFileTest` compares what the bridge prints for a fixture changelog with the committed `src/test/resources/fixtures/*.expected.json`. A difference fails the build. Nothing in the build writes a golden file.

The tests behind `bridge-tests` run the JAR at `bridge/target/liquibase-bridge-1.0.0.jar`, where the image has it. To run them on another JAR, set `PG_MIGRATION_LINT_BRIDGE_JAR` to its path, as CI does. A relative path is relative to the repository root. If no JAR is at the path, the tests fail and name the variable.

The tests start the linter and `java` with an environment of their own, under the locale `C.UTF-8`: your locale, `JAVA_TOOL_OPTIONS` and other variables do not reach them. Three of your variables do: `PATH`, where `java` is found, `JAVA_HOME`, for a `java` on `PATH` that is a launcher, and `LLVM_PROFILE_FILE`, for coverage builds. `HOME` is not passed. A `java` shim of a version manager that needs `HOME` will not work from these tests: put a real `java` on `PATH`. A debugger attached through `JAVA_TOOL_OPTIONS` (for example `-agentlib:jdwp`) does not reach the bridge from these tests.

Some tests load a changelog in the test process, where the linter's loader starts `java`. That `java` gets what the linter passes on from your environment, your locale included, but not `JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS` or `_JAVA_OPTIONS`: a test binary built with `bridge-tests` removes them from its own environment before it runs a test (Linux only).

The linter reads the same golden files in `tests/bridge_golden_files.rs`, which runs in a plain `cargo test` and needs no Java. If you change the keys, types, paths or line numbers the bridge prints and regenerate a golden file, those tests fail until the linter and the tests match it. No golden file has `sql_file`, `search_path` or `sql_file_search_path`, so only the tests behind `bridge-tests` cover those.

`full-changelog.expected.json` is the output for `tests/fixtures/repos/liquibase-xml`. After an intended change to the bridge's output or to that fixture repo, regenerate it:

```bash
make bridge-golden
```

This overwrites the committed file with the bridge's output and compares nothing. Read the diff before you commit it. `make bridge-generate` does the same and then also rewrites the snapshots of the Rust bridge tests under `tests/snapshots/`.

The other golden files have no make target. Edit them by hand, or run the JAR in the image that `make bridge-golden` builds and save what it prints. For `rollback-changelog.expected.json`, the output for `tests/fixtures/repos/liquibase-rollback`:

```bash
docker build -f Dockerfile.test --target bridge-build -t pg-migration-lint-test-bridge-jar .
docker run --rm pg-migration-lint-test-bridge-jar \
    java -XX:-UsePerfData -Xlog:disable -Xlog:all=warning:stderr -XX:+DisplayVMOutputToStderr \
    -jar target/liquibase-bridge-1.0.0.jar \
    --changelog /build/tests/fixtures/repos/liquibase-rollback/changelog/master.xml \
    > bridge/src/test/resources/fixtures/rollback-changelog.expected.json
```

The first line is the build `make bridge-golden` does, so you can skip it if you've just run that. Read the diff here too.

## Usage

Once the JAR is built, `pg-migration-lint` reads Liquibase changelogs with it. It is the only Liquibase loader: pg-migration-lint never starts the Liquibase CLI.

```toml
# pg-migration-lint.toml
[liquibase]
bridge_jar_path = "tools/liquibase-bridge.jar"
```

You can also invoke it directly for testing:

```bash
java -jar tools/liquibase-bridge.jar --changelog db/changelog/changelog-master.xml
```

Includes resolve relative to the changelog's directory. When they are written relative to a resource root (the Spring Boot layout), pass each root with `--search-path`; `xml_file` is then relative to a root, and `search_path` names the root the file was found in (`null` when none has it). An argument the bridge does not know, or one without its value, is an error (exit 2):

```bash
java -jar tools/liquibase-bridge.jar \
  --changelog src/main/resources/db/changelog/db.changelog-master.yaml \
  --search-path src/main/resources
```

A path written with the `classpath:` or `classpath*:` prefix is not resolved: the bridge reads directories, and Liquibase asks them for the path with its prefix. An `include`, `includeAll` or `<property file="...">` path with the prefix is refused with `Error processing changelog: <changelog>: the path '<path>' was not found: the bridge does not resolve the classpath: prefix. Write the path without the prefix, ...` (`ClasspathPrefix`; a property file with `relativeToChangelogFile` keeps Liquibase's own message, and a refusal of a file outside the project comes first), and a `sqlFile`, `createProcedure` or `createView` `path` with it is skipped as a file not found, with the same advice. The prefix loads in one place: `classpath:` or `classpath:/` on an `include` or `includeAll` with `relativeToChangelogFile` in a changelog that lies directly in a resource root, where Liquibase takes the prefix off itself. `ClasspathPrefixTest` pins this.

A `${name}` in a changelog is filled in from the properties of the changelogs and from the environment variables named with `--pass-env`, one argument per variable, and from no other environment variable and no Java system property:

```bash
java -jar tools/liquibase-bridge.jar \
  --changelog db/changelog/changelog-master.xml \
  --pass-env DEPLOY_REGION
```

A changelog, and every file it names (`include`, `includeAll`, `<property file="...">`, the `path` of a `sqlFile`, `createProcedure` or `createView`), is read only under the bridge's working directory and its resource roots (the changelog's directory, or the `--search-path` directories), or, when `--readable-root` is given, only under the directories it names, one argument per directory. pg-migration-lint passes its working directory, the directory of its config file when that is the working directory or holds it, and the configured paths that lie outside both, after it has checked those paths for symbolic links a pull request could have planted; the bridge takes the directories it is given as they are, so check them yourself when you run it by hand:

```bash
java -jar tools/liquibase-bridge.jar \
  --changelog db/changelog/changelog-master.xml \
  --readable-root .
```

Run with `--bridge-protocol` as its only argument, the bridge reads no changelog, prints `pg-migration-lint bridge protocol 3` on stdout and exits 0:

```bash
java -jar tools/liquibase-bridge.jar --bridge-protocol
```

Protocol 3 is: a `${name}` is filled in only from the changelogs and from the variables `--pass-env` names, and a file is read only under the directories `--readable-root` names. pg-migration-lint asks this once per run, before it gives the JAR a changelog. A bridge from before v3.0.0 does not know the argument and exits 2 with its usage text, so pg-migration-lint never runs it on a changelog: such a bridge fills all of its environment into the changelog, and nothing it prints while it reads one, on stdout or stderr, could prove which bridge it is.

The bridge prints only its JSON, or the protocol line, on stdout. HotSpot can print its own warnings there too, for example when another JVM starts at the same moment. So pg-migration-lint starts the bridge with the options below. Use them too if you parse the output yourself. [Java](https://robert-sjoblom.github.io/pg-migration-lint/liquibase#java) says what each one does.

```bash
java -XX:-UsePerfData -Xlog:disable -Xlog:all=warning:stderr -XX:+DisplayVMOutputToStderr \
  -jar tools/liquibase-bridge.jar --changelog db/changelog/changelog-master.xml
```

The JSON and everything on stderr is UTF-8 under every locale and default charset of the JVM. A formatted SQL changelog or a SQL file that names no encoding is read in Liquibase's `liquibase.fileEncoding`, which is UTF-8 under every locale unless `LIQUIBASE_FILE_ENCODING` or `-Dliquibase.fileEncoding` says otherwise (the linter passes the variable on only when `pass_env` lists it). Only file names follow the locale, which nothing given to a running JVM can change. Under a locale that is not UTF-8 (`LC_ALL=POSIX`), a path with a character outside ASCII is refused with exit status 3: one a changelog writes with `refused to read '<path>': its name holds characters outside ASCII, and this JVM encodes file names as <encoding>, not UTF-8, ...`, a changelog file an `includeAll` finds with `refused to read '<directory>': the name of a file under it holds ...`, and an argument with `refused to read files: the --changelog argument holds characters outside ASCII that this JVM could not decode, and ...`, which does not quote the path. No line the bridge prints quotes a path the JVM decoded under such a locale (see `FileNameEncoding`). Run the JAR under a UTF-8 locale such as `LC_ALL=C.UTF-8` for such names.

## What it does not do

The bridge reads changelogs and generates SQL. It is built to run no command and no code that a changelog names:

- `executeCommand`: the command is never started. The bridge generates SQL as `liquibase update-sql` does, with a logging executor registered for its offline database, tells changes not to execute (`Change.SHOULD_EXECUTE`), and never asks the change for its statements. Each of the three is enough alone.
- `customChange`: `CustomChangeNotLoaded` replaces Liquibase's change, which constructs the named class while the changelog is parsed. Only that replacement prevents the construction. The change is never asked for its statements.
- Both are left out with one line on stderr, `Warning: Skipped change 'executeCommand' of changeset '<id>' (<file>): the bridge does not run commands or custom code of a changelog; the change has no SQL`, and the other changes of the changeset are emitted. pg-migration-lint shows every line of the bridge's stderr after `[bridge] `, with control characters written out, since a changelog chooses much of what Liquibase prints.
- `includeAll` with `filter` (or `resourceFilter`) or `resourceComparator`: Liquibase 4 constructs the named class with `Class.forName`, which asks the class loader of Liquibase itself, so `ParsersThatLoadNoClass` takes the name out of the changelog before Liquibase loads it. They are Liquibase's XML, YAML and JSON parsers, extended and registered in place of the stock ones, and they alone prevent the construction. A comparator is removed, which leaves Liquibase's standard order, with a `Warning:` line that names the class; a filter is refused (below). The context class loader loads no class while the bridge works either.
- A value of the form `text!{some.Class}`, from which Liquibase would construct an object of that class: `RefusingChangeLogParameters` refuses it with `Error processing changelog: <file>: the value '<value>' has the form 'text!{class}', ...` before Liquibase reads the value. Data of that form on one line (a column `value` or `defaultValue`, a single-line `sql` text) is refused too; the line says the remedy, a `sql` change of two or more lines or a formatted SQL changelog, which is exempt.
- A file outside the project: `ProjectResourceAccessor` is the only resource accessor Liquibase gets, and it opens every file through `ProjectFiles`. A file is read only when its real path (symbolic links resolved) is under a readable root, has no `.git` directory anywhere in it (any letter case, also above the root), is not under `/proc`, `/sys` or `/dev`, is a regular file, and is no larger than 64 MiB (also counted on the unpacked bytes of a `.gz` file, and on bytes that are skipped; the file is never asked for more than the limit and one byte). The file is opened without following a final link, and its file key and real path are compared again after the open. Otherwise the changelog is refused: `Error processing changelog: refused to read '<path as written>': it is <real path>, which is outside the project: ...`. An `includeAll` passes over `.git` directories and refuses the changelog at a directory link that leaves the project. The file the bridge reads to find the line of a changeset is the changelog the changeset is written in, never the file a `logicalFilePath` names, so a `logicalFilePath` opens nothing. `FilesOutsideTheProjectTest` and `FilesInTheProjectTest` pin this for XML, YAML, JSON and formatted SQL changelogs.
- A refused changelog (such a value, an `includeAll` filter, a file outside the project, or a path with a `classpath:` prefix that was not found, above) ends the run with exit status 3, wherever the value sits. Every other failure exits 1, an argument error 2. pg-migration-lint reads status 3 together with the `Error processing changelog: ` line as a refusal (a JVM can exit 3 for reasons of its own), reports it as `The Liquibase bridge refused the changelog <path>: ...`, and exits 2.
- Preconditions are parsed and never checked. An `output` change prints nothing.
- `liquibase.secureParsing` is on, whatever the environment says.
- Environment variables and Java system properties are not filled into `${...}`. Liquibase's `ChangeLogParameters` copies all of them into a list it looks a name up in before the changelog's own properties; `RefusingChangeLogParameters` empties that list, checks that none of them is still answered, and answers a name the changelogs do not define only from the variables `--pass-env` names. The names of Liquibase's own tables and schema are set on the offline database, so `${database.databaseChangeLogTableName}` and its like do not echo `liquibase.*` system properties. This is about `${...}` only: a file inside the project that holds environment variables is still readable as a properties file. A system property a changelog asks for gets a `Warning:` line that names it. `EnvironmentKeptOutTest` pins this, with one test that fails when a Liquibase upgrade holds the environment elsewhere.

Not controlled: a file inside the readable roots is read whatever it holds, and whether a path exists can be told from the error. The second look after opening a file is at its path, as Java cannot ask the open file, so a file swapped in that instant is not noticed.

## Bundled libraries

The JAR is a fat JAR: it contains the bridge's own classes and the libraries `pom.xml` resolves, each under its own licence.

| Library | Licence |
|---------|---------|
| `org.liquibase:liquibase-core` 4.33.0 | Apache License 2.0 |
| `com.opencsv:opencsv`, `org.yaml:snakeyaml`, `org.apache.commons:commons-collections4`, `commons-text` and `commons-lang3`, `commons-io:commons-io` (pulled in by Liquibase) | Apache License 2.0 |
| `javax.xml.bind:jaxb-api` (pulled in by Liquibase) | CDDL 1.1 or GPL 2 with the Classpath Exception |
| `com.google.code.gson:gson`, and its `com.google.errorprone:error_prone_annotations` | Apache License 2.0 |

Liquibase is held to the 4.x line. 4.33.0 is its last release under the Apache License 2.0: from 5.0 on Liquibase is under the Functional Source License (FSL-1.1-ALv2), and the JAR does not contain it. `.github/dependabot.yml` ignores Liquibase 5 and later for that reason. The licences are the ones the libraries state: in their POMs, or for the Apache Commons libraries and `jaxb-api` in the POM they inherit from and the `META-INF/LICENSE.txt` inside their JARs; `mvn org.apache.maven.plugins:maven-dependency-plugin:tree -Dscope=runtime` lists the versions.

The JAR carries the licence texts and notices itself:

| Entry of the JAR | Holds |
|------------------|-------|
| `META-INF/LICENSE` | The Apache License 2.0, unchanged and once, for the bridge and every library under it. Below it, under the heading `LICENCES OF THE PARTS OF THIS JAR`, the index: one entry for the bridge and one for each library, with its licence and the file that holds the text. For `jaxb-api` it also says where its source code is, which the CDDL asks of whoever passes the library on. |
| `META-INF/NOTICE` | The `NOTICE` files of the libraries that have one (the four Apache Commons libraries), merged under a header that names this project. |
| `META-INF/licenses/MIT.txt` | The MIT licence of the bridge's own code, which is under MIT or Apache-2.0 like the rest of this project. |
| `META-INF/licenses/jaxb-api-LICENSE.txt` | CDDL 1.1 and GPL 2 with the Classpath Exception, the file `jaxb-api` ships. |
| `META-INF/licenses/bundled-libraries.txt` | The dependency tree with the versions, as the build resolved it. |

The licence file and the texts are in `src/main/resources/META-INF/`. The libraries' own `META-INF/LICENSE.txt` and `META-INF/NOTICE.txt` share one name each and are not copied as they are: shading would keep the first and drop the rest. Their class and resource files are unchanged.

A build of the JAR fails when a library in it has no entry in the index, when an entry names a library that is not in it, or when a file an entry names is missing or is outside `META-INF/LICENSE` and `META-INF/licenses/`. So a dependency that an upgrade adds or removes fails `mvn package` until the index says what its licence is. It also fails when the text above the index is not byte for byte the Apache License 2.0 (by its SHA-256), and when `jaxb-api-LICENSE.txt` is not byte for byte the file in the `jaxb-api` JAR the build resolved. `src/test/java/BundledLibraryLicences.java` is that check; `pom.xml` runs it on the shaded JAR in every build: CI, `Dockerfile.test`, `bridge/Dockerfile` and the release build. It is among the test sources, and so not in the JAR, for `BundledLibraryLicencesTest` to call. The Rust test `tests/bridge_licences.rs` compares `MIT.txt` with the `LICENSE-MIT` of the repository, which Maven does not see, and the Apache text with `src/test/resources/licences/Apache-2.0.txt`.

A library that only Liquibase pulls in is held to a later version in the `dependencyManagement` of `pom.xml` when the version Liquibase asks for has a published advisory. That is `commons-lang3` (3.17.0 has CVE-2025-48924).

An XML changelog that names a numbered schema Liquibase 4.33.0 does not have (`dbchangelog-5.0.xsd`) is validated against the latest schema it has, with a `Warning:` line that names the schema (`SchemasOfLaterLiquibase`). What only a later Liquibase knows is still an error.

## Advisories

CI scans the libraries the bridge bundles for published advisories. That's the `Bridge advisories` job in `.github/workflows/ci.yml`. It runs on every pull request, on every push to `main`, and every Monday at 06:00 UTC. The weekly run is there because an advisory can come out while nothing in the repository changes.

"Prepare release" has a job of the same name, and a release stops when it fails. See [The advisory checks](../RELEASING.md#the-advisory-checks). Both jobs run the steps in `.github/actions/bridge-advisories/action.yml`, as one step called `Scan the bridge's libraries for advisories`.

The job has Maven resolve the dependencies of `pom.xml`, as it does when it builds the bridge. `cyclonedx-maven-plugin` writes them to `target/bom.json` and [OSV-Scanner](https://google.github.io/osv-scanner/) looks each one up. So the libraries only Liquibase pulls in are scanned too, at the versions the bridge ships. The test libraries aren't in the bridge and aren't scanned. Before the scan, `scripts/ci/check-bridge-scanned-libraries.sh` fails the job unless that file lists the libraries of Maven's runtime dependency tree, each at the same version.

When the job fails on an advisory, the end of that step's log has a table with each advisory, the library and the version that fixes it.

| The advisory | What to do |
|--------------|------------|
| has a fixed version | Raise the library in `pom.xml`. `liquibase-core` and `gson` have a version property. A library Liquibase pulls in goes into `dependencyManagement`, like `commons-lang3`. An upgrade that adds or drops a library fails `mvn package` until `META-INF/LICENSE` lists what the bridge bundles. |
| has no fixed version you can move to | Read the advisory and check whether the bridge runs the code it's about. If it doesn't, accept it as below. If it does, open an issue. An advisory in Liquibase that's fixed only in 5.x is this case, because the bridge stays on 4.x. |
| doesn't reach the bridge | Accept it in `osv-scanner.toml`. |

The job can also fail before the scan, when Maven Central refuses a download. The log of the same step then has HTTP 429 in the output of `mvn`. That says nothing about the libraries. In CI, run the job again. In a release, start "Prepare release" again, because it refuses a re-run. The job caches what Maven downloads, so it only happens on a run that has to download something. That's a run after the cache expired, or after `pom.xml` got a new plugin or library.

An accepted advisory is an `[[IgnoredVulns]]` entry in `bridge/osv-scanner.toml`. The comment at the top of that file shows one. The `id` is the last part of the OSV URL in the table. Always give a `reason` and an `ignoreUntil` date. After that date the job reports the advisory again, so somebody has to look at it again.

Nothing posts a failed weekly run anywhere. GitHub mails it to whoever last changed the `schedule` of `ci.yml`, if they have notifications for Actions on. GitHub turns scheduled workflows off in a public repository after 60 days without activity, and the weekly run stops with them.

The job doesn't scan the Maven plugins that build the bridge, or the JDK. Dependabot proposes updates for the plugins.

## How it works

1. Initializes Liquibase with an **offline PostgreSQL connection** (no actual database required).
2. Parses the changelog using Liquibase's own parser, which resolves includes and preconditions.
3. For each changeset, calls `generateStatements()` on every change and converts them to SQL using Liquibase's SQL generator for PostgreSQL.
4. Outputs the results as a JSON array where each entry contains the changeset ID, author, generated SQL, source file path, and transaction mode.

Liquibase lists the foreign keys of a `createTable` in the order of a hash set, which changes with the machine and the Java version, so the bridge registers a `createTable` of its own (`CreateTableInColumnOrder`) that lists them in the order of their columns.

## Requirements

- Docker (for building)
- Java 17 or newer runtime (for running the JAR, which `pom.xml` compiles for Java 17; included in the Docker image)

## Project structure

```
bridge/
  pom.xml          Maven project with Liquibase + Gson dependencies and shade plugin
  osv-scanner.toml Advisories the Bridge advisories job of CI accepts, each with a reason
  Dockerfile       Multi-stage build: Maven build then slim JRE runtime
  build.sh         Build script (Docker-based, no local Java needed)
  Makefile         Alternative build via Make
  src/main/java/
    com/pgmigrationlint/
      LiquibaseBridge.java   The bridge's main class, beside the classes it uses
  src/main/resources/
    META-INF/               The licence file and texts the JAR carries
  src/test/java/
    BundledLibraryLicences.java   Build check: every bundled library has a licence entry
```
