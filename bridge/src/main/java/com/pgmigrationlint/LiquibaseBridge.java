package com.pgmigrationlint;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import liquibase.GlobalConfiguration;
import liquibase.Scope;
import liquibase.change.Change;
import liquibase.change.ChangeFactory;
import liquibase.change.core.CreateProcedureChange;
import liquibase.change.core.CreateViewChange;
import liquibase.change.core.ExecuteShellCommandChange;
import liquibase.change.core.LoadDataChange;
import liquibase.change.core.RawSQLChange;
import liquibase.change.core.SQLFileChange;
import liquibase.change.custom.CustomChangeWrapper;
import liquibase.changelog.ChangeLogParameters;
import liquibase.changelog.ChangeSet;
import liquibase.changelog.DatabaseChangeLog;
import liquibase.database.Database;
import liquibase.database.DatabaseFactory;
import liquibase.database.OfflineConnection;
import liquibase.executor.ExecutorService;
import liquibase.executor.LoggingExecutor;
import liquibase.parser.ChangeLogParser;
import liquibase.parser.ChangeLogParserFactory;
import liquibase.resource.CompositeResourceAccessor;
import liquibase.resource.Resource;
import liquibase.resource.ResourceAccessor;
import liquibase.sql.Sql;
import liquibase.sqlgenerator.SqlGeneratorFactory;
import liquibase.statement.SqlStatement;

import java.io.File;
import java.io.IOException;
import java.io.PrintStream;
import java.io.Writer;
import java.nio.file.Files;
import java.nio.file.InvalidPathException;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.function.Function;
import java.util.function.UnaryOperator;
import java.util.stream.Collectors;

/**
 * Minimal CLI that embeds Liquibase and produces JSON output mapping changesets
 * to their SQL statements with line numbers.
 *
 * Usage: java -jar liquibase-bridge.jar --changelog <path> [--search-path <dir>]...
 *        [--pass-env <NAME>]... [--readable-root <dir>]...
 *
 * A file that a changelog names is read only when it is a regular file
 * under a --readable-root directory, or without that argument under the
 * working directory or a resource root (see ProjectFiles and
 * ProjectResourceAccessor). A file that is refused fails the run.
 *
 * A `${name}` in a changelog is filled in from the properties of the
 * changelogs and from the environment variables named with --pass-env,
 * and from nothing else: no other environment variable and no Java system
 * property (see RefusingChangeLogParameters).
 *
 * Run with --bridge-protocol as its only argument, the bridge reads no
 * changelog and prints the protocol it speaks (see PROTOCOL_LINE).
 *
 * Without --search-path the directory of the changelog is the only resource
 * root, so includes resolve relative to it. With one or more --search-path
 * directories those are the resource roots, as the classpath is when
 * Liquibase runs inside an application: the changelog is opened by its path
 * relative to the first root that contains it, and includes resolve relative
 * to the roots. Each entry's xml_file is the path Liquibase reports, which is
 * relative to a root, and its search_path is the --search-path directory the
 * file was found in, as it was given, or null when none has it (a
 * logicalFilePath). Without --search-path the output has no search_path.
 *
 * Each entry's xml_line is the line its changeset opens on in xml_file, for
 * every changelog format, and line N of its sql stands for line
 * xml_line + N - 1 of that file. For XML that is the line holding id="..."
 * and one statement per line after it. For formatted SQL, YAML and JSON the
 * sql is laid out on the lines of the file, see sqlOnTheLinesOfTheFile. A
 * changeset that is not found in its file has xml_line 1; unless it is an
 * XML one, all its statements are then on that line, see layOutSql.
 *
 * The bridge only reads changelogs and generates SQL. It runs nothing a
 * changelog names: see withNothingRun, generateSqlAsUpdateSqlDoes,
 * isNeverRun and RefusingChangeLogParameters. Preconditions are parsed and
 * never checked.
 *
 * A change whose SQL the bridge does not have is left out with one line on
 * stderr that names it and its changeset: one that is never run, one whose
 * SQL is in a file the bridge does not read (fileNotReadBy), and one for
 * which Liquibase throws. The other changes of its changeset are emitted,
 * on the lines they would have had with it. A changeset left without any
 * SQL has no entry.
 *
 * Exits 2 on an argument it does not know or that lacks its value, so that a
 * caller passing an option of a later release is told, not ignored. Exits 3
 * (REFUSED_EXIT_STATUS) when it refuses the changelog, and 1 on every other
 * failure.
 *
 * Output: JSON array to stdout matching the format expected by pg-migration-lint's
 * BridgeChangeset struct.
 */
public class LiquibaseBridge {

    /**
     * Start of the stderr line a failed run prints when it was given search
     * paths. The caller reads it as proof that this bridge knows them.
     */
    static final String SEARCH_PATHS_LINE_START = "Search paths: ";

    /** Why an executeCommand or customChange change is skipped, on its stderr line. */
    static final String NEVER_RUN =
        "the bridge does not run commands or custom code of a changelog; the change has no SQL";

    /**
     * The exit status of a run that refused its changelog: it holds something
     * the bridge will not do (see refusalIn). The caller reads the status as
     * "do not hand this changelog to another loader"; every other failure
     * exits 1. Bridges from before the refusals existed never exit with it.
     */
    static final int REFUSED_EXIT_STATUS = 3;

    /** Liquibase's defaults for the names of its own tables and their schema in PostgreSQL. */
    static final String CHANGELOG_TABLE = "DATABASECHANGELOG";
    static final String CHANGELOG_LOCK_TABLE = "DATABASECHANGELOGLOCK";
    static final String LIQUIBASE_SCHEMA = "public";

    static final String USAGE =
        "Usage: java -jar liquibase-bridge.jar --changelog <path> [--search-path <dir>]..."
        + " [--pass-env <NAME>]... [--readable-root <dir>]... | --bridge-protocol";

    static final String PROTOCOL_ARGUMENT = "--bridge-protocol";

    /**
     * The answer to --bridge-protocol, alone on a line of stdout, with exit
     * status 0. Protocol 3 is: a `${name}` is filled in only from the
     * changelogs and from the variables --pass-env names (protocol 2, which
     * no release had), and a file is read only under the directories
     * --readable-root names.
     *
     * The caller asks before it lets the bridge read a changelog. A bridge
     * from before the protocol does not know the argument and exits with its
     * usage, so the caller never runs it on a changelog, and nothing such a
     * bridge prints while it reads one has to be told from this answer.
     */
    static final String PROTOCOL_LINE = "pg-migration-lint bridge protocol 3";

    static boolean asksForTheProtocol(String[] args) {
        return args.length == 1 && PROTOCOL_ARGUMENT.equals(args[0]);
    }

    public static void main(String[] args) {
        if (asksForTheProtocol(args)) {
            System.out.println(PROTOCOL_LINE);
            return;
        }

        // Only the JSON may reach stdout. Liquibase writes messages of its own
        // to System.out (in duplicateFileMode WARN, for one), so everything
        // else that prints there goes to stderr from here on.
        PrintStream jsonOutput = System.out;
        System.setOut(System.err);

        Arguments arguments;
        try {
            arguments = Arguments.parse(args);
        } catch (IllegalArgumentException e) {
            System.err.println("Error: " + e.getMessage());
            System.err.println(USAGE);
            System.exit(2);
            return;
        }

        try {
            jsonOutput.println(outputFor(arguments));
        } catch (Throwable e) {
            // An Error (no memory, a missing class) is reported like an
            // exception, so that every failure of a run with search paths
            // names them.
            if (!arguments.searchPaths.isEmpty()) {
                System.err.println(SEARCH_PATHS_LINE_START
                    + String.join(", ", arguments.searchPaths));
            }
            String refusal = refusalIn(e);
            if (refusal != null) {
                System.err.println("Error processing changelog: " + refusal);
                System.exit(REFUSED_EXIT_STATUS);
                return;
            }
            System.err.println("Error processing changelog: " + e.getMessage());
            e.printStackTrace(System.err);
            System.exit(1);
        }
    }

    /**
     * Why the bridge refused the changelog, on one line, when the failure is
     * such a refusal, also one that Liquibase's exceptions wrap: a value of
     * the form `text!{class}`, the filter class of an includeAll, or a file
     * that is not read (ProjectFiles). Null for every other failure.
     */
    static String refusalIn(Throwable failure) {
        for (Throwable cause = failure; cause != null; cause = cause.getCause()) {
            if (cause instanceof RefusingChangeLogParameters.RefusedValueException
                    || cause instanceof FilterClassNotLoadedException
                    || cause instanceof ProjectFiles.RefusedFileException) {
                return cause.getMessage();
            }
            if (cause.getCause() == cause) {
                break;
            }
        }
        return null;
    }

    /** Thrown for the class an includeAll names as its filter; its message is one line. */
    static final class FilterClassNotLoadedException extends ClassNotFoundException {
        FilterClassNotLoadedException(String className) {
            super("the bridge does not load the class '" + className + "' that an includeAll"
                + " names as its filter; the bridge does not read a changelog that names one");
        }
    }

    static class Arguments {
        final String changelogPath;
        final List<String> searchPaths;
        final List<String> passedVariables;
        final List<String> readableRoots;

        private Arguments(
                String changelogPath, List<String> searchPaths, List<String> passedVariables,
                List<String> readableRoots) {
            this.changelogPath = changelogPath;
            this.searchPaths = searchPaths;
            this.passedVariables = passedVariables;
            this.readableRoots = readableRoots;
        }

        static Arguments parse(String[] args) {
            String changelogPath = null;
            List<String> searchPaths = new ArrayList<>();
            List<String> passedVariables = new ArrayList<>();
            List<String> readableRoots = new ArrayList<>();

            for (int i = 0; i < args.length; i += 2) {
                String option = args[i];
                if (!List.of("--changelog", "--search-path", "--pass-env", "--readable-root")
                        .contains(option)) {
                    throw new IllegalArgumentException("unknown argument '" + option + "'");
                }
                if (i + 1 >= args.length) {
                    throw new IllegalArgumentException(option + " needs a value");
                }
                if ("--changelog".equals(option)) {
                    changelogPath = args[i + 1];
                } else if ("--search-path".equals(option)) {
                    searchPaths.add(args[i + 1]);
                } else if ("--readable-root".equals(option)) {
                    readableRoots.add(args[i + 1]);
                } else {
                    passedVariables.add(args[i + 1]);
                }
            }

            if (changelogPath == null) {
                throw new IllegalArgumentException("--changelog is required");
            }
            return new Arguments(changelogPath, searchPaths, passedVariables, readableRoots);
        }
    }

    /** The JSON of a run with the given arguments: what main prints on stdout. */
    static String outputFor(Arguments arguments) throws Exception {
        List<ChangesetEntry> entries = processChangelog(
            arguments.changelogPath, arguments.searchPaths,
            RefusingChangeLogParameters.setVariablesOf(arguments.passedVariables),
            arguments.readableRoots);
        return toJson(entries, !arguments.searchPaths.isEmpty());
    }

    /**
     * With search paths, an entry whose file no search path has is written
     * with "search_path": null, which tells it from the output of a bridge
     * that does not know search paths and writes no such key.
     */
    static String toJson(List<ChangesetEntry> entries, boolean withSearchPaths) {
        return gson(withSearchPaths).toJson(entries);
    }

    private static Gson gson(boolean withSearchPaths) {
        GsonBuilder builder = new GsonBuilder().setPrettyPrinting();
        if (withSearchPaths) {
            builder.serializeNulls();
        }
        return builder.create();
    }

    static List<ChangesetEntry> processChangelog(String changelogPath) throws Exception {
        return processChangelog(changelogPath, List.of());
    }

    static List<ChangesetEntry> processChangelog(String changelogPath, List<String> searchPaths)
            throws Exception {
        return processChangelog(changelogPath, searchPaths, Map.of());
    }

    /**
     * @param passedVariables the environment variables the changelog may
     *     read, with their values
     */
    static List<ChangesetEntry> processChangelog(
            String changelogPath, List<String> searchPaths, Map<String, String> passedVariables)
            throws Exception {
        return processChangelog(changelogPath, searchPaths, passedVariables, List.of());
    }

    /**
     * @param passedVariables the environment variables the changelog may
     *     read, with their values
     * @param readableRoots the directories files are read under; when
     *     empty, the working directory and the resource roots
     */
    static List<ChangesetEntry> processChangelog(
            String changelogPath, List<String> searchPaths, Map<String, String> passedVariables,
            List<String> readableRoots)
            throws Exception {
        return processChangelog(changelogPath, searchPaths, passedVariables, readableRoots,
            ProjectFiles.MAX_FILE_BYTES);
    }

    static List<ChangesetEntry> processChangelog(
            String changelogPath, List<String> searchPaths, Map<String, String> passedVariables,
            List<String> readableRoots, long maxFileBytes)
            throws Exception {
        return withNothingRun(() -> entriesOf(
            changelogPath, searchPaths, passedVariables, readableRoots, maxFileBytes));
    }

    /**
     * Runs the bridge's work so that nothing a changelog names is run, under
     * settings that neither the environment (LIQUIBASE_* variables), system
     * properties nor a changelog can loosen, as a value in the Scope outranks
     * every other source Liquibase reads:
     *
     * - XML is parsed securely (no remote lookups for entities and schemas);
     * - no change is told to execute;
     * - Liquibase's customChange, which constructs the class the changelog
     *   names while it is parsed, is replaced by CustomChangeNotLoaded;
     * - the thread's context class loader, by which Liquibase loads the
     *   class an includeAll names as its filter or resourceComparator, loads
     *   no class. Liquibase's own classes come from the loader in the Scope.
     *
     * These are not layers over one another. Only the command of an
     * executeCommand is stopped more than once: by the setting here, by the
     * logging executor (generateSqlAsUpdateSqlDoes) and by isNeverRun, each
     * enough alone. The class of a customChange is kept from being
     * constructed by the stand-in alone, the class of an includeAll by the
     * class loader alone, and the class of a `text!{class}` value by
     * RefusingChangeLogParameters alone.
     */
    static <T> T withNothingRun(Scope.ScopedRunnerWithReturn<T> work) throws Exception {
        Thread thread = Thread.currentThread();
        ClassLoader classLoader = thread.getContextClassLoader();
        Map<String, Object> settings = new HashMap<>();
        settings.put(GlobalConfiguration.SECURE_PARSING.getKey(), Boolean.TRUE);
        settings.put(Change.SHOULD_EXECUTE, Boolean.FALSE);
        settings.put(Scope.Attr.classLoader.name(), Scope.getCurrentScope().getClassLoader());
        thread.setContextClassLoader(new ResourcesOnly(classLoader));
        try {
            return Scope.child(settings, () -> {
                ChangeFactory changeFactory =
                    Scope.getCurrentScope().getSingleton(ChangeFactory.class);
                changeFactory.unregister(CustomChangeNotLoaded.NAME);
                changeFactory.register(new CustomChangeNotLoaded());
                return work.run();
            });
        } finally {
            thread.setContextClassLoader(classLoader);
        }
    }

    /**
     * Serves the resources of the class loader it stands in for and loads no
     * class. The JDK asks it too, for its XML parser, and goes on without.
     */
    private static final class ResourcesOnly extends ClassLoader {
        ResourcesOnly(ClassLoader resources) {
            super(resources);
        }

        @Override
        protected Class<?> loadClass(String name, boolean resolve) throws ClassNotFoundException {
            if (isAskedBy("determineResourceComparator")) {
                System.err.println("Warning: the bridge does not load the class '" + name
                    + "' that an includeAll names as its resourceComparator; the files are"
                    + " read in Liquibase's standard order");
            } else if (isAskedBy("handleIncludeAll")) {
                throw new FilterClassNotLoadedException(name);
            }
            throw new ClassNotFoundException(
                name + " (the bridge loads no class that a changelog names)");
        }

        /**
         * Whether the named method of DatabaseChangeLog is what asks for the
         * class: the innermost of its methods on the stack, as the files of
         * an includeAll are parsed under handleIncludeAll too.
         */
        private static boolean isAskedBy(String methodOfDatabaseChangeLog) {
            return StackWalker.getInstance().walk(frames -> frames
                .filter(frame -> DatabaseChangeLog.class.getName().equals(frame.getClassName()))
                .findFirst()
                .map(frame -> methodOfDatabaseChangeLog.equals(frame.getMethodName()))
                .orElse(false));
        }
    }

    /**
     * Registers a logging executor for the database, which is what
     * `liquibase update-sql` generates SQL under. A change that acts when it
     * is run against a database (executeCommand starts its command, output
     * prints its message) only describes itself when the executor is a
     * logging one. Nothing is written: the SQL is read from the generators.
     */
    private static void generateSqlAsUpdateSqlDoes(Database database) {
        ExecutorService executors = Scope.getCurrentScope().getSingleton(ExecutorService.class);
        LoggingExecutor logging = new LoggingExecutor(
            executors.getExecutor("jdbc", database), Writer.nullWriter(), database);
        executors.setExecutor("jdbc", database, logging);
        executors.setExecutor("logging", database, logging);
    }

    /**
     * An offline PostgreSQL database, so that Liquibase generates SQL without
     * a database to connect to, with a logging executor registered for it.
     *
     * The names of Liquibase's own tables and schema are fixed here. Left
     * unset, the database answers them from Liquibase's configuration,
     * which reads system properties (-Dliquibase.databaseChangeLogTableName)
     * and LIQUIBASE_* variables, and a changelog reads them back as
     * `${database.databaseChangeLogTableName}` and its like.
     */
    static Database offlineDatabase(ResourceAccessor resourceAccessor) throws Exception {
        OfflineConnection connection = new OfflineConnection(
                "offline:postgresql?outputLiquibaseSql=none",
                resourceAccessor
        );
        Database database = DatabaseFactory.getInstance().findCorrectDatabaseImplementation(connection);
        database.setDatabaseChangeLogTableName(CHANGELOG_TABLE);
        database.setDatabaseChangeLogLockTableName(CHANGELOG_LOCK_TABLE);
        database.setLiquibaseSchemaName(LIQUIBASE_SCHEMA);
        generateSqlAsUpdateSqlDoes(database);
        return database;
    }

    /**
     * Whether the change is one that runs a command or code of the
     * changelog's choosing. generateStatements is never called for it,
     * whatever executor is registered.
     */
    static boolean isNeverRun(Change change) {
        return change instanceof ExecuteShellCommandChange
            || change instanceof CustomChangeWrapper
            || change instanceof CustomChangeNotLoaded;
    }

    /** The name a changelog writes the change under, such as loadData. */
    private static String nameOf(Change change) {
        try {
            return Scope.getCurrentScope().getSingleton(ChangeFactory.class)
                .getChangeMetaData(change).getName();
        } catch (RuntimeException e) {
            return change.getClass().getSimpleName();
        }
    }

    /**
     * The entries of the changelog, or the first refusal of a file when
     * there was one: Liquibase turns a failed read into "file not found"
     * or "no parser" in places, and a file that was refused must fail the
     * run under its own name.
     */
    private static List<ChangesetEntry> entriesOf(
            String changelogPath, List<String> searchPaths, Map<String, String> passedVariables,
            List<String> readableRoots, long maxFileBytes)
            throws Exception {
        ProjectFiles files =
            projectFiles(changelogPath, searchPaths, readableRoots).withMaxFileBytes(maxFileBytes);
        List<ChangesetEntry> entries;
        try {
            entries = entriesOf(changelogPath, searchPaths, passedVariables, files);
        } catch (Exception e) {
            if (files.firstRefusal() != null && refusalIn(e) == null) {
                files.firstRefusal().addSuppressed(e);
                throw files.firstRefusal();
            }
            throw e;
        }
        if (files.firstRefusal() != null) {
            throw files.firstRefusal();
        }
        return entries;
    }

    /**
     * The files a run may read: those under the given directories, or
     * without any under the working directory and the resource roots.
     */
    private static ProjectFiles projectFiles(
            String changelogPath, List<String> searchPaths, List<String> readableRoots) {
        List<Path> directories = new ArrayList<>();
        if (readableRoots.isEmpty()) {
            directories.add(Path.of(""));
            Path changelogDirectory = Path.of(changelogPath).toAbsolutePath().getParent();
            if (searchPaths.isEmpty() && changelogDirectory != null) {
                directories.add(changelogDirectory);
            }
            searchPaths.forEach(searchPath -> directories.add(Path.of(searchPath)));
        } else {
            readableRoots.forEach(root -> directories.add(Path.of(root)));
        }
        return ProjectFiles.under(directories);
    }

    private static List<ChangesetEntry> entriesOf(
            String changelogPath, List<String> searchPaths, Map<String, String> passedVariables,
            ProjectFiles files)
            throws Exception {
        File changelogFile = new File(changelogPath).getAbsoluteFile();
        if (!changelogFile.exists()) {
            throw new IllegalArgumentException("Changelog file not found: " + changelogFile);
        }

        List<Path> resourceRoots;
        String relativeChangelog;
        if (searchPaths.isEmpty()) {
            // Use the directory containing the changelog as the resource root,
            // so that relative <include> paths resolve correctly.
            Path changelogDirectory = changelogFile.getParentFile().toPath();
            resourceRoots = List.of(changelogDirectory);
            relativeChangelog = changelogDirectory.relativize(changelogFile.toPath()).toString();
        } else {
            resourceRoots = realDirectories(searchPaths);
            relativeChangelog = pathRelativeToFirstRootContaining(
                    changelogFile.toPath().toRealPath(), resourceRoots, searchPaths);
        }

        ResourceAccessor resourceAccessor = resourceAccessorOver(resourceRoots, files);

        Database database = offlineDatabase(resourceAccessor);

        ChangeLogParser parser = ChangeLogParserFactory.getInstance()
                .getParser(relativeChangelog, resourceAccessor);
        RefusingChangeLogParameters parameters = new RefusingChangeLogParameters(database, passedVariables);
        DatabaseChangeLog changeLog = parser.parse(relativeChangelog, parameters, resourceAccessor);

        List<ChangesetEntry> entries = new ArrayList<>();
        Map<Path, ChangelogFile> changelogFiles = new HashMap<>();
        Map<String, List<ChangeSet>> changeSetsByFile = new HashMap<>();
        for (ChangeSet changeSet : changeLog.getChangeSets()) {
            changeSetsByFile.computeIfAbsent(changeSet.getFilePath(), file -> new ArrayList<>())
                .add(changeSet);
        }
        int skippedCount = 0;
        int skippedChangeCount = 0;
        int notFoundCount = 0;

        for (ChangeSet changeSet : changeLog.getChangeSets()) {
            try {
                // Forward changes only, the SQL `update` runs. Liquibase keeps
                // <rollback> contents in changeSet.getRollback() and derives
                // automatic rollbacks only when rolling back, so neither is
                // emitted.
                List<Change> changes = changeSet.getChanges();
                List<List<String>> statementsOfEachChange = new ArrayList<>();
                boolean hasSql = false;
                for (Change change : changes) {
                    List<String> statementsOfChange = List.of();
                    String fileNotRead = fileNotReadBy(change);
                    if (isNeverRun(change)) {
                        warnOfSkipped(change, changeSet, NEVER_RUN);
                    } else if (fileNotRead != null) {
                        skippedChangeCount++;
                        warnOfSkipped(change, changeSet,
                            "the bridge does not read the file " + fileNotRead
                            + ", so the SQL of the change is not known");
                    } else {
                        try {
                            statementsOfChange = sqlOf(change, database);
                        } catch (Exception e) {
                            if (refusalIn(e) != null) {
                                throw e;
                            }
                            skippedChangeCount++;
                            warnOfSkipped(change, changeSet, reasonOnOneLine(e));
                        }
                    }
                    hasSql |= !statementsOfChange.isEmpty();
                    statementsOfEachChange.add(statementsOfChange);
                }

                if (!hasSql) {
                    // Skip changesets that produce no SQL (e.g., preconditions-only).
                    continue;
                }

                ChangesetEntry entry = new ChangesetEntry();
                entry.changeset_id = changeSet.getId();
                entry.author = changeSet.getAuthor() != null ? changeSet.getAuthor() : "";

                // Resolve the XML file path relative to the original changelog location,
                // preserving the path the user provided.
                String filePath = changeSet.getFilePath();
                if (filePath != null) {
                    entry.xml_file = filePath;
                } else {
                    entry.xml_file = changelogPath;
                }

                if (searchPaths.isEmpty()) {
                    entry.fileOnDisk = resolvedOrNull(resourceRoots.get(0), entry.xml_file);
                } else {
                    int root = indexOfRootHolding(entry.xml_file, resourceAccessor, resourceRoots);
                    if (root >= 0) {
                        entry.search_path = searchPaths.get(root);
                        entry.fileOnDisk = resourceRoots.get(root).resolve(entry.xml_file);
                    }
                }

                List<ChangeSet> changeSetsOfFile = changeSetsByFile.get(changeSet.getFilePath());
                boolean isOnALineOfItsFile = layOutSql(
                    entry, changes, statementsOfEachChange,
                    text -> withPropertiesFilledIn(text, parameters, changeSet.getChangeLog()),
                    file -> changelogFiles.computeIfAbsent(
                        file, unread -> ChangelogFile.read(unread, files)),
                    indexOfSame(changeSetsOfFile, changeSet), changeSetsOfFile.size(),
                    countWithTheIdAndAuthorOf(changeSet, changeSetsOfFile));
                if (!isOnALineOfItsFile && ChangelogFile.isOfAFormatReadForLines(entry.xml_file)) {
                    notFoundCount++;
                }

                entry.run_in_transaction = changeSet.isRunInTransaction();

                entries.add(entry);
            } catch (Exception e) {
                if (refusalIn(e) != null) {
                    throw e;
                }
                skippedCount++;
                System.err.println("Warning: Skipped changeset '"
                    + changeSet.getId() + "' (" + changeSet.getFilePath()
                    + "): " + reasonOnOneLine(e));
            }
        }

        if (skippedChangeCount > 0) {
            System.err.println("Warning: " + skippedChangeCount
                + " change(s) were skipped; their SQL is neither linted nor replayed."
                + " The other changes of their changesets are read as usual");
        }

        if (skippedCount > 0) {
            System.err.println("Warning: " + skippedCount
                + " changeset(s) skipped due to SQL generation errors");
        }

        if (notFoundCount > 0) {
            System.err.println("Warning: " + notFoundCount
                + " changeset(s) of formatted SQL, YAML or JSON changelogs were not found in"
                + " their files; their findings are reported on line 1 of the file");
        }

        for (String property : parameters.systemPropertiesNotFilledIn()) {
            System.err.println("Warning: the changelog reads ${" + property + "}, which was not"
                + " filled in: the bridge fills in no Java system property. Define '" + property
                + "' as a property of the changelog");
        }

        resolveXmlLineNumbers(entries, files);

        return entries;
    }

    /**
     * The SQL of one change, all of it or an exception: a change that fails
     * part way contributes nothing. A change or statement without SQL, for
     * which Liquibase answers null (an output change), has none here.
     */
    private static List<String> sqlOf(Change change, Database database) {
        List<String> sqlOfChange = new ArrayList<>();
        SqlStatement[] statements = change.generateStatements(database);
        if (statements == null) {
            return sqlOfChange;
        }
        for (SqlStatement statement : statements) {
            Sql[] sqls = SqlGeneratorFactory.getInstance().generateSql(statement, database);
            if (sqls == null) {
                continue;
            }
            for (Sql sql : sqls) {
                sqlOfChange.add(sql.toSql());
            }
        }
        return sqlOfChange;
    }

    /**
     * The file that holds the SQL or the rows of the change, as the
     * changelog writes it, or null when the change has none. The bridge does
     * not read such a file. Liquibase would look for it through an accessor
     * the bridge does not provide, which has only what is on the bridge's
     * own classpath, so a file of the changelog is not found there whether
     * it exists or not. The change is skipped without being asked, so that
     * its stderr line says what is true and a path can never be answered
     * from inside the JAR.
     */
    static String fileNotReadBy(Change change) {
        if (change instanceof LoadDataChange) {
            return ((LoadDataChange) change).getFile();
        }
        if (change instanceof SQLFileChange) {
            return ((SQLFileChange) change).getPath();
        }
        if (change instanceof CreateProcedureChange) {
            return ((CreateProcedureChange) change).getPath();
        }
        if (change instanceof CreateViewChange) {
            return ((CreateViewChange) change).getPath();
        }
        return null;
    }

    private static void warnOfSkipped(Change change, ChangeSet changeSet, String reason) {
        System.err.println("Warning: Skipped change '" + nameOf(change)
            + "' of changeset '" + changeSet.getId() + "' ("
            + changeSet.getFilePath() + "): " + reason);
    }

    private static String reasonOnOneLine(Exception e) {
        String reason = e.getMessage() == null || e.getMessage().isBlank()
            ? e.toString() : e.getMessage();
        return reason.strip().replaceAll("\\s*\\R\\s*", " ");
    }

    private static int countWithTheIdAndAuthorOf(ChangeSet changeSet, List<ChangeSet> changeSets) {
        return (int) changeSets.stream()
            .filter(other -> Objects.equals(other.getId(), changeSet.getId())
                && Objects.equals(other.getAuthor(), changeSet.getAuthor()))
            .count();
    }

    private static int indexOfSame(List<ChangeSet> changeSets, ChangeSet changeSet) {
        for (int i = 0; i < changeSets.size(); i++) {
            if (changeSets.get(i) == changeSet) {
                return i;
            }
        }
        return -1;
    }

    /**
     * Sets the entry's sql and xml_line, and returns whether the changeset
     * was found in its file, so that the two name lines of that file.
     *
     * A changeset that is not found, or whose lines cannot be worked out,
     * is still reported: an XML one with a statement per line, for
     * resolveXmlLineNumbers to place, and one of another format with every
     * statement on line 1 of its file, which says that the place is not
     * known and is never taken for a line counted from the changeset.
     *
     * @param changelogFileAt reads a changelog file for its lines
     * @param position the changeset's place among those Liquibase reports for its file
     * @param countReported how many changesets Liquibase reports for its file
     * @param countReportedWithTheSameIdAndAuthor how many of those have its id and author
     */
    static boolean layOutSql(
            ChangesetEntry entry,
            List<Change> changes,
            List<List<String>> statementsOfEachChange,
            UnaryOperator<String> expanded,
            Function<Path, ChangelogFile> changelogFileAt,
            int position,
            int countReported,
            int countReportedWithTheSameIdAndAuthor) {
        try {
            ChangelogFile file = entry.fileOnDisk == null ? null
                : changelogFileAt.apply(entry.fileOnDisk);
            ChangelogFile.ChangesetLines changeset = file == null ? null
                : file.take(entry.changeset_id, entry.author, expanded, position, countReported,
                    countReportedWithTheSameIdAndAuthor);
            if (changeset != null) {
                entry.sql = sqlOnTheLinesOfTheFile(
                    file.lines(), changeset, changes, statementsOfEachChange, expanded);
                entry.xml_line = changeset.firstLine;
                entry.xmlLineIsSet = true;
                return true;
            }
        } catch (RuntimeException e) {
            System.err.println("Warning: could not work out the lines of changeset '"
                + entry.changeset_id + "' (" + entry.xml_file + "): " + e);
        }

        List<String> statements = statementsOfEachChange.stream()
            .flatMap(List::stream)
            .collect(Collectors.toList());
        entry.xml_line = 1;
        if (ChangelogFile.isOfAFormatReadForLines(entry.xml_file)) {
            LineAlignedSql onLineOne = new LineAlignedSql(1);
            for (String statement : statements) {
                onLineOne.place(onOneLine(statement), 1);
            }
            entry.sql = onLineOne.toString();
            entry.xmlLineIsSet = true;
        } else {
            entry.sql = statements.stream()
                .map(statement -> statement + ";")
                .collect(Collectors.joining("\n"));
        }
        return false;
    }

    /**
     * The statement with its line breaks turned into spaces. One that holds
     * a `--` comment keeps its lines, as the comment would take in what
     * follows it.
     */
    private static String onOneLine(String statement) {
        return statement.contains("--") ? statement : statement.replaceAll("\\s*\\R\\s*", " ");
    }

    /**
     * The sql of a formatted SQL, YAML or JSON changeset, each statement on
     * the line of the file it is best known to stand on:
     *
     * - a statement written as SQL (a formatted SQL changeset, a `sql`
     *   change) on its own line, when the text of its first line is found;
     * - a statement Liquibase generates from a YAML or JSON change on the
     *   line that names the change;
     * - on the changeset's line when the changes written in the file are not
     *   the changes Liquibase reports, one for one.
     */
    private static String sqlOnTheLinesOfTheFile(
            List<String> lines,
            ChangelogFile.ChangesetLines changeset,
            List<Change> changes,
            List<List<String>> statementsOfEachChange,
            UnaryOperator<String> expanded) {
        LineAlignedSql sql = new LineAlignedSql(changeset.firstLine);

        if (changeset.isFormattedSql) {
            int firstLine = changeset.firstLineOfStatements();
            StatementFinder finder = new StatementFinder(lines, firstLine, changeset.lastLine,
                StatementFinder.firstCodeLine(
                    lines, firstLine, changeset.lastLine, changeset.firstLine),
                expanded);
            for (List<String> statements : statementsOfEachChange) {
                for (String statement : statements) {
                    sql.place(statement, finder.lineOf(statement));
                }
            }
            return sql.toString();
        }

        boolean changesAreTheOnesWritten = areTheChangesWritten(changes, changeset.changes);
        for (int i = 0; i < changes.size(); i++) {
            if (!changesAreTheOnesWritten) {
                for (String statement : statementsOfEachChange.get(i)) {
                    sql.place(statement, changeset.firstLine);
                }
                continue;
            }
            ChangelogFile.ChangeLines change = changeset.changes.get(i);
            StatementFinder finder = changes.get(i) instanceof RawSQLChange
                ? new StatementFinder(
                    lines, change.firstLine, change.lastLine, change.firstLine, expanded)
                : null;
            for (String statement : statementsOfEachChange.get(i)) {
                sql.place(statement, finder == null ? change.firstLine : finder.lineOf(statement));
            }
        }
        return sql.toString();
    }

    private static boolean areTheChangesWritten(
            List<Change> changes, List<ChangelogFile.ChangeLines> written) {
        if (changes.size() != written.size()) {
            return false;
        }
        ChangeFactory changeFactory = Scope.getCurrentScope().getSingleton(ChangeFactory.class);
        for (int i = 0; i < changes.size(); i++) {
            String name = changeFactory.getChangeMetaData(changes.get(i)).getName();
            if (!written.get(i).name.equals(name)) {
                return false;
            }
        }
        return true;
    }

    /**
     * Text of the changelog file as Liquibase reads it, with `${property}`
     * replaced, or the text itself when Liquibase refuses to expand it.
     */
    private static String withPropertiesFilledIn(
            String text, RefusingChangeLogParameters parameters, DatabaseChangeLog changeLog) {
        if (!text.contains("${")) {
            return text;
        }
        try {
            return parameters.filledIn(text, changeLog);
        } catch (Exception e) {
            return text;
        }
    }

    private static List<Path> realDirectories(List<String> searchPaths) throws IOException {
        List<Path> directories = new ArrayList<>();
        for (String searchPath : searchPaths) {
            Path directory = Path.of(searchPath);
            if (!Files.isDirectory(directory)) {
                throw new IllegalArgumentException(
                        "Search path is not a directory: " + directory.toAbsolutePath());
            }
            directories.add(directory.toRealPath());
        }
        return directories;
    }

    /**
     * Liquibase resource paths use forward slashes on every platform.
     */
    private static String pathRelativeToFirstRootContaining(
            Path changelog, List<Path> resourceRoots, List<String> searchPaths) {
        for (Path root : resourceRoots) {
            if (changelog.startsWith(root)) {
                return root.relativize(changelog).toString().replace(File.separatorChar, '/');
            }
        }
        throw new IllegalArgumentException("Changelog file " + changelog
                + " is not under any search path: " + String.join(", ", searchPaths));
    }

    private static Path resolvedOrNull(Path root, String file) {
        try {
            return root.resolve(file);
        } catch (InvalidPathException e) {
            return null;
        }
    }

    /**
     * The root Liquibase's own lookup finds the file in, so the answer is the
     * file Liquibase read, or -1 when the lookup finds nothing.
     */
    private static int indexOfRootHolding(
            String file, ResourceAccessor resourceAccessor, List<Path> resourceRoots) {
        try {
            List<Resource> found = resourceAccessor.getAll(file);
            if (found == null || found.isEmpty()) {
                return -1;
            }
            Path onDisk = Path.of(found.get(0).getUri()).normalize();
            for (int i = 0; i < resourceRoots.size(); i++) {
                if (resourceRoots.get(i).resolve(file).normalize().equals(onDisk)) {
                    return i;
                }
            }
            return -1;
        } catch (IOException | RuntimeException e) {
            return -1;
        }
    }

    private static ResourceAccessor resourceAccessorOver(
            List<Path> resourceRoots, ProjectFiles files) throws IOException {
        if (resourceRoots.size() == 1) {
            return new ProjectResourceAccessor(resourceRoots.get(0), files);
        }
        List<ResourceAccessor> accessors = new ArrayList<>();
        for (Path root : resourceRoots) {
            accessors.add(new ProjectResourceAccessor(root, files));
        }
        return new CompositeResourceAccessor(accessors);
    }

    /**
     * Post-process entries to resolve XML line numbers by scanning the source files
     * for changeset ID attributes. Falls back to line 1 if the file cannot be read,
     * is refused by the rules for which files are read, or the changeset ID is
     * not found.
     */
    static void resolveXmlLineNumbers(List<ChangesetEntry> entries, ProjectFiles files) {
        // Group entries by xml_file to avoid re-reading the same file
        Map<String, List<ChangesetEntry>> byFile = new HashMap<>();
        for (ChangesetEntry entry : entries) {
            if (!entry.xmlLineIsSet) {
                byFile.computeIfAbsent(entry.xml_file, k -> new ArrayList<>()).add(entry);
            }
        }

        for (Map.Entry<String, List<ChangesetEntry>> group : byFile.entrySet()) {
            Path filePath = group.getValue().get(0).fileOnDisk;
            if (filePath == null) {
                continue;
            }
            List<String> lines;
            try {
                byte[] bytes = files.readForLines(filePath);
                if (bytes == null) {
                    continue;
                }
                lines = ChangelogFile.textOf(bytes).lines().toList();
            } catch (IOException | RuntimeException e) {
                // Can't read the file; leave all entries at default (1)
                continue;
            }

            for (ChangesetEntry entry : group.getValue()) {
                String needle = "id=\"" + entry.changeset_id + "\"";
                for (int i = 0; i < lines.size(); i++) {
                    if (lines.get(i).contains(needle)) {
                        entry.xml_line = i + 1; // 1-based
                        break;
                    }
                }
            }
        }
    }

    /**
     * JSON output structure matching the BridgeChangeset Rust struct.
     */
    @SuppressWarnings("unused")
    static class ChangesetEntry {
        String changeset_id;
        String author;
        String sql;
        String xml_file;
        String search_path;
        transient Path fileOnDisk;
        transient boolean xmlLineIsSet;
        int xml_line;
        boolean run_in_transaction;
    }
}
