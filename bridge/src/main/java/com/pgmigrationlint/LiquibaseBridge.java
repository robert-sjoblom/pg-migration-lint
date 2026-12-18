package com.pgmigrationlint;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import liquibase.GlobalConfiguration;
import liquibase.Scope;
import liquibase.change.Change;
import liquibase.change.ChangeFactory;
import liquibase.change.DbmsTargetedChange;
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
import liquibase.database.DatabaseList;
import liquibase.database.OfflineConnection;
import liquibase.exception.ValidationErrors;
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
import java.io.FileDescriptor;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.PrintStream;
import java.io.UnsupportedEncodingException;
import java.io.Writer;
import java.nio.charset.Charset;
import java.nio.charset.IllegalCharsetNameException;
import java.nio.charset.StandardCharsets;
import java.nio.charset.UnsupportedCharsetException;
import java.nio.file.Files;
import java.nio.file.InvalidPathException;
import java.nio.file.NoSuchFileException;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.function.Function;
import java.util.function.UnaryOperator;
import java.util.logging.Handler;
import java.util.logging.Level;
import java.util.logging.Logger;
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
 * to the roots. Each entry's xml_file is the file its changeset is written
 * in, as the path Liquibase read it from, which is relative to a root, and
 * never the logicalFilePath the changeset is recorded under (see fileOf).
 * Its search_path is the --search-path directory the file was found in, as
 * it was given. Without --search-path the output has no search_path.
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
 * rows are in a CSV file the bridge does not read (fileNotReadBy), and one
 * for which Liquibase throws. The other changes of its changeset are
 * emitted, on the lines they would have had with it. A changeset left
 * without any SQL has no entry.
 *
 * A change whose SQL is in a file of its own (sqlFileNamedBy: a sqlFile, a
 * createProcedure or createView with a path) is read by Liquibase through
 * the accessor over the project's files (readingFilesThrough), and is an
 * entry of its own, a SqlFileEntry: its sql_file names the file and its sql
 * is laid out on the lines of that file. The changes of its changeset that
 * are written in the changelog are entries before and after it, in the
 * order Liquibase runs them (partsByFile).
 *
 * Exits 2 on an argument it does not know or that lacks its value, so that a
 * caller passing an option of a later release is told, not ignored. Exits 3
 * (REFUSED_EXIT_STATUS) when it refuses the changelog, and 1 on every other
 * failure.
 *
 * Output: JSON array to stdout matching the format expected by pg-migration-lint's
 * BridgeChangeset struct.
 *
 * Of what Liquibase logs, only warnings and errors are written to stderr
 * (logOnlyWarningsAndErrorsOfLiquibase). When a changelog fails to parse,
 * one line on stderr names the last file read (nameTheLastFileRead).
 *
 * Everything the bridge writes is UTF-8, whatever the locale and the
 * default charset of the JVM: stdout and stderr (writeUtf8). What it reads
 * never followed the locale: Liquibase reads a changelog or SQL file that
 * names no encoding as UTF-8 unless liquibase.fileEncoding says otherwise
 * (LIQUIBASE_FILE_ENCODING, which reaches the bridge only when the caller
 * passes it on). File names are the one thing the locale still decides,
 * see FileNameEncoding.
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

    /**
     * Makes stderr UTF-8 and returns stdout as UTF-8. The JVM's own
     * System.out and System.err encode in the charset of the locale (on
     * Java 17 in that of file.encoding), which under the POSIX locale of
     * many containers writes `?` for every character outside ASCII.
     *
     * Only the JSON may reach stdout. Liquibase writes messages of its own
     * to System.out (in duplicateFileMode WARN, for one), so everything
     * else that prints there goes to stderr from here on. Liquibase logs
     * through java.util.logging, whose console handler encodes in the
     * default charset until it is told otherwise.
     */
    private static PrintStream writeUtf8() {
        PrintStream stderr = utf8(FileDescriptor.err);
        System.setErr(stderr);
        System.setOut(stderr);
        for (Handler handler : Logger.getLogger("").getHandlers()) {
            try {
                handler.setEncoding(StandardCharsets.UTF_8.name());
            } catch (UnsupportedEncodingException | SecurityException e) {
                // The handler keeps its encoding; only log lines are affected.
            }
        }
        return utf8(FileDescriptor.out);
    }

    private static PrintStream utf8(FileDescriptor descriptor) {
        return new PrintStream(new FileOutputStream(descriptor), true, StandardCharsets.UTF_8);
    }

    /**
     * Held here because java.util.logging keeps a logger only weakly, and
     * one that is collected comes back without the level it was given.
     */
    private static Logger logOfLiquibase;

    /**
     * Liquibase logs every file an includeAll reads at INFO, hundreds of
     * lines for some projects, among which the bridge's own warnings are
     * not found. Every logger Liquibase writes to is "liquibase" or below
     * it (JavaLogService.getLogName). Liquibase gives a logger a level in
     * two places: its command line, which the bridge does not run, and
     * JavaLogService.setChannelLogLevel, which does nothing unless the
     * Scope holds logChannels, and only the command line puts it there.
     * So the level stays.
     *
     * A level that a logging configuration gives the logger is kept
     * (liquibase.level=INFO in the file java.util.logging.config.file
     * names), so the INFO lines can be had for debugging.
     */
    private static void logOnlyWarningsAndErrorsOfLiquibase() {
        logOfLiquibase = Logger.getLogger("liquibase");
        if (logOfLiquibase.getLevel() == null) {
            logOfLiquibase.setLevel(Level.WARNING);
        }
    }

    public static void main(String[] args) {
        PrintStream jsonOutput = writeUtf8();
        logOnlyWarningsAndErrorsOfLiquibase();
        run(args, jsonOutput);
    }

    /**
     * A run of the bridge that prints its JSON, or the protocol line, to
     * the given stream and everything else to System.err.
     */
    static void run(String[] args, PrintStream jsonOutput) {
        if (asksForTheProtocol(args)) {
            jsonOutput.println(PROTOCOL_LINE);
            return;
        }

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
                System.err.println(SEARCH_PATHS_LINE_START + arguments.searchPaths.stream()
                    .map(FileNameEncoding.OF_THIS_JVM::shown)
                    .collect(Collectors.joining(", ")));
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
     * the form `text!{class}`, the filter class of an includeAll, a path with
     * the `classpath:` prefix that was not found (ClasspathPrefix), or a file
     * that is not read (ProjectFiles). Null for every other failure.
     */
    static String refusalIn(Throwable failure) {
        for (Throwable cause = failure; cause != null; cause = cause.getCause()) {
            if (cause instanceof RefusingChangeLogParameters.RefusedValueException
                    || cause instanceof FilterClassNotLoadedException
                    || cause instanceof ClasspathPrefix.NotResolvedException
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
    static final class FilterClassNotLoadedException extends Exception {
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
     * - Liquibase's XML, YAML and JSON parsers are replaced by
     *   ParsersThatLoadNoClass, which take the class an includeAll names as
     *   its filter or resourceComparator out of the changelog;
     * - the thread's context class loader loads no class. Liquibase's own
     *   classes come from the loader in the Scope.
     *
     * It also lets an XML changelog name the schema of a later Liquibase
     * (SchemasOfLaterLiquibase), and replaces Liquibase's createTable by
     * CreateTableInColumnOrder, so that the order of a table's foreign
     * keys does not follow the JVM.
     *
     * These are not layers over one another. Only the command of an
     * executeCommand is stopped more than once: by the setting here, by the
     * logging executor (generateSqlAsUpdateSqlDoes) and by isNeverRun, each
     * enough alone. The class of a customChange is kept from being
     * constructed by the stand-in alone, the class of an includeAll by the
     * parsers alone (Liquibase 4 loads it with Class.forName, which does not
     * ask the context class loader), and the class of a `text!{class}` value
     * by RefusingChangeLogParameters alone.
     */
    static <T> T withNothingRun(Scope.ScopedRunnerWithReturn<T> work) throws Exception {
        Thread thread = Thread.currentThread();
        ClassLoader classLoader = thread.getContextClassLoader();
        Map<String, Object> settings = new HashMap<>();
        settings.put(GlobalConfiguration.SECURE_PARSING.getKey(), Boolean.TRUE);
        settings.put(Change.SHOULD_EXECUTE, Boolean.FALSE);
        settings.put(Scope.Attr.classLoader.name(), Scope.getCurrentScope().getClassLoader());
        settings.put(Scope.Attr.resourceAccessor.name(),
            new SchemasOfLaterLiquibase(Scope.getCurrentScope().getResourceAccessor()));
        thread.setContextClassLoader(new ResourcesOnly(classLoader));
        try {
            return Scope.child(settings, () -> {
                ChangeFactory changeFactory =
                    Scope.getCurrentScope().getSingleton(ChangeFactory.class);
                changeFactory.unregister(CustomChangeNotLoaded.NAME);
                changeFactory.register(new CustomChangeNotLoaded());
                changeFactory.unregister(CreateTableInColumnOrder.NAME);
                changeFactory.register(new CreateTableInColumnOrder());
                ParsersThatLoadNoClass.register();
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
            throw new ClassNotFoundException(
                name + " (the bridge loads no class that a changelog names)");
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
     * run under its own name. It also comes before the advice about a path
     * with the `classpath:` prefix, which is about a file that is merely
     * missing.
     */
    private static List<ChangesetEntry> entriesOf(
            String changelogPath, List<String> searchPaths, Map<String, String> passedVariables,
            List<String> readableRoots, long maxFileBytes)
            throws Exception {
        ProjectFiles.RefusedFileException refusedArgument = refusalOfAnArgument(
            changelogPath, searchPaths, readableRoots, System.getProperty("user.dir"),
            FileNameEncoding.OF_THIS_JVM);
        if (refusedArgument != null) {
            throw refusedArgument;
        }
        ProjectFiles files =
            projectFiles(changelogPath, searchPaths, readableRoots).withMaxFileBytes(maxFileBytes);
        List<ChangesetEntry> entries;
        try {
            entries = entriesOf(changelogPath, searchPaths, passedVariables, files);
        } catch (Exception e) {
            if (files.firstRefusal() != null && (refusalIn(e) == null
                    || causeOfType(e, ClasspathPrefix.NotResolvedException.class) != null)) {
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
     * The refusal of the first path given to the bridge that this JVM
     * cannot use, or null: one it could not decode, or a search path
     * outside ASCII that it decoded in another encoding than UTF-8. A
     * search path is written to the output as it was given, so one read as
     * other characters than it has would be reported under a wrong name;
     * the other paths are only opened. The message names the argument and
     * not the path, which the JVM does not have as it was given.
     */
    static ProjectFiles.RefusedFileException refusalOfAnArgument(
            String changelogPath, List<String> searchPaths, List<String> readableRoots,
            String workingDirectory, FileNameEncoding names) {
        String reason = names.refusalOfUndecodedPath(changelogPath, "the --changelog argument");
        for (String searchPath : searchPaths) {
            if (reason == null) {
                reason = names.refusalOfUndecodedPath(searchPath, "a --search-path argument");
            }
            if (reason == null) {
                reason = names.refusalOfName(searchPath, "a --search-path argument");
            }
        }
        for (String readableRoot : readableRoots) {
            if (reason == null) {
                reason = names.refusalOfUndecodedPath(readableRoot, "a --readable-root argument");
            }
        }
        if (reason == null && workingDirectory != null) {
            reason = names.refusalOfUndecodedPath(workingDirectory, "the working directory");
        }
        return reason == null
            ? null : ProjectFiles.RefusedFileException.ofAPathGivenToTheBridge(reason);
    }

    /**
     * The refusal of a changelog whose path under its resource root, which
     * is the xml_file of its entries, the JVM decoded in another encoding
     * than UTF-8, or null. Under a single-byte locale the file opens, but
     * the name the JVM has for it is not the file's. The message does not
     * quote that name.
     */
    static ProjectFiles.RefusedFileException refusalOfTheChangelogName(
            String pathUnderItsResourceRoot, FileNameEncoding names) {
        String reason = names.refusalOfName(
            pathUnderItsResourceRoot, "the name of the changelog, in the --changelog argument,");
        return reason == null
            ? null : ProjectFiles.RefusedFileException.ofAPathGivenToTheBridge(reason);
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
            throw new IllegalArgumentException("Changelog file not found: "
                + FileNameEncoding.OF_THIS_JVM.shown(changelogFile.toString()));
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

        ProjectFiles.RefusedFileException refusedName =
            refusalOfTheChangelogName(relativeChangelog, FileNameEncoding.OF_THIS_JVM);
        if (refusedName != null) {
            throw refusedName;
        }

        ResourceAccessor resourceAccessor = resourceAccessorOver(resourceRoots, files);

        Database database = offlineDatabase(resourceAccessor);

        ChangeLogParser parser = ChangeLogParserFactory.getInstance()
                .getParser(relativeChangelog, resourceAccessor);
        RefusingChangeLogParameters parameters = new RefusingChangeLogParameters(database, passedVariables);
        DatabaseChangeLog changeLog;
        try {
            changeLog = parser.parse(relativeChangelog, parameters, resourceAccessor);
        } catch (Exception e) {
            nameTheLastFileRead(files, e);
            throw e;
        }

        List<ChangesetEntry> entries = new ArrayList<>();
        Map<Path, ChangelogFile> changelogFiles = new HashMap<>();
        Map<String, List<ChangeSet>> changeSetsByFile = new HashMap<>();
        for (ChangeSet changeSet : changeLog.getChangeSets()) {
            changeSetsByFile.computeIfAbsent(fileOf(changeSet), file -> new ArrayList<>())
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
                List<Path> sqlFileOfEachChange = new ArrayList<>();
                boolean hasSql = false;
                for (Change change : changes) {
                    List<String> statementsOfChange = List.of();
                    Path sqlFile = null;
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
                            if (sqlFileNamedBy(change) == null) {
                                statementsOfChange = sqlOf(change, database);
                            } else if (isForTheDatabase(change, database)) {
                                files.takeLastOpened();
                                statementsOfChange = withoutLeadingCommentLines(readingFilesThrough(
                                    resourceAccessor, () -> sqlOf(change, database)));
                                sqlFile = files.takeLastOpened();
                            } else {
                                warnOfDbmsThatLiquibaseDoesNotKnow(change, changeSet);
                            }
                        } catch (Exception e) {
                            if (refusalIn(e) != null) {
                                throw e;
                            }
                            skippedChangeCount++;
                            warnOfSkipped(change, changeSet, sqlFileNamedBy(change) == null
                                ? reasonOnOneLine(e) : whyTheFileWasNotRead(change, e));
                        }
                    }
                    hasSql |= !statementsOfChange.isEmpty();
                    statementsOfEachChange.add(statementsOfChange);
                    sqlFileOfEachChange.add(statementsOfChange.isEmpty() ? null : sqlFile);
                }

                if (!hasSql) {
                    // Skip changesets that produce no SQL (e.g., preconditions-only).
                    continue;
                }

                String fileOfChangeSet = fileOf(changeSet);
                String xmlFile = fileOfChangeSet != null ? fileOfChangeSet : changelogPath;
                String searchPath = null;
                Path fileOnDisk = null;
                if (searchPaths.isEmpty()) {
                    fileOnDisk = resolvedOrNull(resourceRoots.get(0), xmlFile);
                } else {
                    int root = indexOfRootHolding(xmlFile, resourceAccessor, resourceRoots);
                    if (root >= 0) {
                        searchPath = searchPaths.get(root);
                        fileOnDisk = resourceRoots.get(root).resolve(xmlFile);
                    }
                }

                UnaryOperator<String> expanded =
                    text -> withPropertiesFilledIn(text, parameters, changeSet.getChangeLog());
                List<ChangeSet> changeSetsOfFile = changeSetsByFile.get(fileOfChangeSet);
                PlaceInItsFile place = placeInItsFile(
                    changeSet.getId(), xmlFile, fileOnDisk, authorOf(changeSet), expanded,
                    file -> changelogFiles.computeIfAbsent(
                        file, unread -> ChangelogFile.read(unread, files)),
                    indexOfSame(changeSetsOfFile, changeSet), changeSetsOfFile.size(),
                    countWithTheIdAndAuthorOf(changeSet, changeSetsOfFile));

                boolean isOnALineOfItsFile = true;
                int linesOfEarlierEntries = 0;
                for (ChangesWrittenInOneFile part : partsByFile(sqlFileOfEachChange)) {
                    List<List<String>> statementsOfPart =
                        part.onlyTheStatementsOf(statementsOfEachChange);
                    if (statementsOfPart.stream().allMatch(List::isEmpty)) {
                        continue;
                    }
                    ChangesetEntry entry;
                    if (part.sqlFile == null) {
                        entry = new ChangesetEntry();
                    } else {
                        SqlFileEntry inAFile = new SqlFileEntry();
                        setSqlFile(inAFile, part.sqlFile, resourceRoots, searchPaths);
                        entry = inAFile;
                    }
                    entry.changeset_id = changeSet.getId();
                    entry.author = authorOf(changeSet);
                    entry.xml_file = xmlFile;
                    entry.search_path = searchPath;
                    entry.fileOnDisk = fileOnDisk;
                    entry.run_in_transaction = changeSet.isRunInTransaction();

                    if (part.sqlFile == null) {
                        isOnALineOfItsFile &= layOutSql(entry, place, changes, statementsOfPart,
                            expanded, linesOfEarlierEntries);
                        linesOfEarlierEntries += lineCountOf(statementsOfPart);
                    } else {
                        setTheChangesetLine(entry, place);
                        entry.sql = sqlOnTheLinesOfItsOwnFile(
                            part.sqlFile, changes.get(part.firstChange),
                            statementsOfEachChange.get(part.firstChange), expanded, files);
                    }
                    entries.add(entry);
                }
                if (!isOnALineOfItsFile && ChangelogFile.isOfAFormatReadForLines(xmlFile)) {
                    notFoundCount++;
                }
            } catch (Exception e) {
                if (refusalIn(e) != null) {
                    throw e;
                }
                skippedCount++;
                System.err.println("Warning: Skipped changeset '"
                    + changeSet.getId() + "' (" + fileOf(changeSet)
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

    /** Start of the stderr line that names the last file read before parsing failed. */
    static final String LAST_FILE_READ_LINE_START = "Last file read before the failure: ";

    /**
     * Liquibase's message for a changelog that fails to parse often names
     * no file, or the file an include asks for and not the one that holds
     * the include. A refusal names its file itself.
     */
    private static void nameTheLastFileRead(ProjectFiles files, Exception parseFailure) {
        if (files.lastOpenedAs() != null && files.firstRefusal() == null
                && refusalIn(parseFailure) == null) {
            System.err.println(LAST_FILE_READ_LINE_START
                + FileNameEncoding.OF_THIS_JVM.shown(files.lastOpenedAs()));
        }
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
     * The CSV file that holds the rows of a loadData or loadUpdateData
     * change, as the changelog writes it, or null for any other change. The
     * bridge does not read such a file, and the change is skipped without
     * being asked for its SQL, so that its stderr line says what is true.
     */
    static String fileNotReadBy(Change change) {
        if (change instanceof LoadDataChange) {
            return ((LoadDataChange) change).getFile();
        }
        return null;
    }

    /**
     * The file that holds the SQL of the change, as the changelog writes
     * it: the path of a sqlFile, or of a createProcedure or createView that
     * is written with one. Null for a change whose SQL is in the changelog.
     */
    static String sqlFileNamedBy(Change change) {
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

    private static String encodingOf(Change change) {
        if (change instanceof SQLFileChange) {
            return ((SQLFileChange) change).getEncoding();
        }
        if (change instanceof CreateProcedureChange) {
            return ((CreateProcedureChange) change).getEncoding();
        }
        if (change instanceof CreateViewChange) {
            return ((CreateViewChange) change).getEncoding();
        }
        return null;
    }

    /**
     * Whether the dbms attribute of the change lets it run on the database.
     * Liquibase checks it when it runs a changeset, not when a change
     * generates its statements, so the bridge checks it before it has the
     * file of a change read.
     */
    private static boolean isForTheDatabase(Change change, Database database) {
        return !(change instanceof DbmsTargetedChange)
            || DatabaseList.definitionMatches(
                ((DbmsTargetedChange) change).getDbms(), database, true);
    }

    /**
     * Says on stderr that the dbms attribute of a change that is not for
     * the database holds a name Liquibase has no database for, such as
     * "pg" or "postgres" for "postgresql". Liquibase refuses to run such a
     * changelog. The bridge reads it, and the change gives no SQL, which
     * without this line would look like a change meant for another database.
     */
    private static void warnOfDbmsThatLiquibaseDoesNotKnow(Change change, ChangeSet changeSet) {
        String dbms = ((DbmsTargetedChange) change).getDbms();
        ValidationErrors unknownNames = new ValidationErrors();
        DatabaseList.validateDefinitions(dbms, unknownNames);
        if (unknownNames.hasErrors()) {
            System.err.println("Warning: change '" + nameOf(change) + "' of changeset '"
                + changeSet.getId() + "' (" + fileOf(changeSet) + ") gives no SQL: its dbms \""
                + onOneLine(dbms) + "\" holds a name that Liquibase knows no database by"
                + " (PostgreSQL is \"postgresql\"), so its file is not read");
        }
    }

    private static boolean isRelativeToTheChangelogFile(Change change) {
        Boolean relative = null;
        if (change instanceof SQLFileChange) {
            relative = ((SQLFileChange) change).isRelativeToChangelogFile();
        } else if (change instanceof CreateProcedureChange) {
            relative = ((CreateProcedureChange) change).isRelativeToChangelogFile();
        } else if (change instanceof CreateViewChange) {
            relative = ((CreateViewChange) change).getRelativeToChangelogFile();
        }
        return Boolean.TRUE.equals(relative);
    }

    /**
     * Runs the work with the accessor over the project's files as the one
     * of the Scope. A sqlFile, createProcedure or createView change opens
     * its file through the Scope's accessor, not through the one the
     * changelog was parsed with, and the Scope otherwise holds an accessor
     * that has only the bridge's own classpath. So Liquibase finds the file
     * by its own rules (the resource roots, relativeToChangelogFile) and
     * reads it through ProjectFiles, which refuses what it refuses for
     * every other file.
     */
    private static <T> T readingFilesThrough(
            ResourceAccessor resourceAccessor, Scope.ScopedRunnerWithReturn<T> work)
            throws Exception {
        Map<String, Object> settings = new HashMap<>();
        settings.put(Scope.Attr.resourceAccessor.name(), resourceAccessor);
        return Scope.child(settings, work);
    }

    private static String authorOf(ChangeSet changeSet) {
        return changeSet.getAuthor() != null ? changeSet.getAuthor() : "";
    }

    /**
     * Changes of one changeset that follow one another and are written in
     * one file: in the changelog (sqlFile is null), or one change whose SQL
     * is in a file of its own. Each becomes one entry, in this order, so
     * that the statements are replayed in the order Liquibase runs them.
     */
    static final class ChangesWrittenInOneFile {
        final Path sqlFile;
        final int firstChange;
        int lastChange;

        ChangesWrittenInOneFile(Path sqlFile, int firstChange) {
            this.sqlFile = sqlFile;
            this.firstChange = firstChange;
            this.lastChange = firstChange;
        }

        /** The statements of every change, those of the changes outside this part left out. */
        List<List<String>> onlyTheStatementsOf(List<List<String>> statementsOfEachChange) {
            List<List<String>> statements = new ArrayList<>();
            for (int i = 0; i < statementsOfEachChange.size(); i++) {
                statements.add(i >= firstChange && i <= lastChange
                    ? statementsOfEachChange.get(i) : List.of());
            }
            return statements;
        }
    }

    /**
     * @param sqlFileOfEachChange per change of a changeset, the file its
     *     SQL was read from, or null when it is written in the changelog
     */
    static List<ChangesWrittenInOneFile> partsByFile(List<Path> sqlFileOfEachChange) {
        List<ChangesWrittenInOneFile> parts = new ArrayList<>();
        ChangesWrittenInOneFile inTheChangelog = null;
        for (int i = 0; i < sqlFileOfEachChange.size(); i++) {
            Path sqlFile = sqlFileOfEachChange.get(i);
            if (sqlFile != null) {
                parts.add(new ChangesWrittenInOneFile(sqlFile, i));
                inTheChangelog = null;
            } else if (inTheChangelog == null) {
                inTheChangelog = new ChangesWrittenInOneFile(null, i);
                parts.add(inTheChangelog);
            } else {
                inTheChangelog.lastChange = i;
            }
        }
        return parts;
    }

    private static int lineCountOf(List<List<String>> statementsOfEachChange) {
        return statementsOfEachChange.stream()
            .flatMap(List::stream)
            .mapToInt(statement -> (int) statement.lines().count())
            .sum();
    }

    /**
     * Sets sql_file to the file's path under the resource root that holds
     * it, with forward slashes, as xml_file is a path under a root, and
     * sql_file_search_path to that root's --search-path as it was given. A
     * file under no root, which a path relative to the changelog can name,
     * is written with its absolute path and no search path.
     */
    private static void setSqlFile(
            SqlFileEntry entry, Path sqlFile, List<Path> resourceRoots, List<String> searchPaths) {
        Path file = sqlFile.toAbsolutePath().normalize();
        for (int i = 0; i < resourceRoots.size(); i++) {
            Path root = resourceRoots.get(i).toAbsolutePath().normalize();
            if (file.startsWith(root)) {
                entry.sql_file = root.relativize(file).toString().replace(File.separatorChar, '/');
                entry.sql_file_search_path = searchPaths.isEmpty() ? null : searchPaths.get(i);
                return;
            }
        }
        entry.sql_file = file.toString();
    }

    /**
     * The statements without the blank lines and `--` comment lines each
     * starts with, and without those that hold nothing but comments.
     * Liquibase keeps the comments of a SQL file unless the change says
     * stripComments, and drops blank lines between them and the statement,
     * so with them a statement cannot be put on the line it starts on. A
     * statement of comments alone is one Liquibase sends to the database,
     * where it does nothing.
     */
    static List<String> withoutLeadingCommentLines(List<String> statements) {
        List<String> stripped = new ArrayList<>();
        for (String statement : statements) {
            String sql = statement.lines()
                .dropWhile(line -> line.isBlank() || line.stripLeading().startsWith("--"))
                .collect(Collectors.joining("\n"));
            if (!holdsOnlyComments(sql)) {
                stripped.add(sql);
            }
        }
        return stripped;
    }

    /**
     * Whether the SQL is nothing but whitespace, `--` comments and block
     * comments, which PostgreSQL nests. A block comment that is not closed
     * is an error to PostgreSQL, not a comment.
     */
    static boolean holdsOnlyComments(String sql) {
        int at = 0;
        while (at < sql.length()) {
            if (Character.isWhitespace(sql.charAt(at))) {
                at++;
            } else if (sql.startsWith("--", at)) {
                int endOfLine = sql.indexOf('\n', at);
                at = endOfLine < 0 ? sql.length() : endOfLine + 1;
            } else if (sql.startsWith("/*", at) && endOfBlockComment(sql, at) > at) {
                at = endOfBlockComment(sql, at);
            } else {
                return false;
            }
        }
        return true;
    }

    /** The index after the block comment that starts at `start`, or -1 when it is not closed. */
    private static int endOfBlockComment(String sql, int start) {
        int depth = 0;
        int at = start;
        while (at < sql.length()) {
            if (sql.startsWith("/*", at)) {
                depth++;
                at += 2;
            } else if (sql.startsWith("*/", at)) {
                depth--;
                at += 2;
                if (depth == 0) {
                    return at;
                }
            } else {
                at++;
            }
        }
        return -1;
    }

    /**
     * The SQL of a change that Liquibase read from a file, each statement
     * on the line of that file it starts on, so that line N of the sql is
     * line N of the file. A statement that is not found there is on the
     * first line that holds SQL, or for a createView on the first line that
     * is not blank: Liquibase puts CREATE VIEW in front of the file's text,
     * comments included. When the lines cannot be read, every statement is
     * on line 1.
     */
    private static String sqlOnTheLinesOfItsOwnFile(
            Path sqlFile, Change change, List<String> statements, UnaryOperator<String> expanded,
            ProjectFiles files) {
        LineAlignedSql sql = new LineAlignedSql(1);
        List<String> lines = linesOf(sqlFile, encodingOf(change), files);
        if (lines.isEmpty()) {
            for (String statement : statements) {
                sql.place(onOneLine(statement), 1);
            }
            return sql.toString();
        }
        int lineOfAStatementNotFound = change instanceof CreateViewChange
            ? firstLineThatIsNotBlank(lines)
            : StatementFinder.firstCodeLine(lines, 1, lines.size(), 1);
        StatementFinder finder =
            new StatementFinder(lines, 1, lines.size(), lineOfAStatementNotFound, expanded);
        for (String statement : statements) {
            sql.place(statement, finder.lineOf(statement));
        }
        return sql.toString();
    }

    private static int firstLineThatIsNotBlank(List<String> lines) {
        for (int i = 0; i < lines.size(); i++) {
            if (!lines.get(i).isBlank()) {
                return i + 1;
            }
        }
        return 1;
    }

    /** The lines of the file in the encoding its change names, or none when it cannot be read. */
    private static List<String> linesOf(Path sqlFile, String encoding, ProjectFiles files) {
        try {
            byte[] bytes = files.readForLines(sqlFile);
            if (bytes == null) {
                return List.of();
            }
            String text = encoding == null
                ? ChangelogFile.textOf(bytes) : new String(bytes, Charset.forName(encoding));
            return text.lines().toList();
        } catch (IOException | RuntimeException e) {
            return List.of();
        }
    }

    private static void warnOfSkipped(Change change, ChangeSet changeSet, String reason) {
        System.err.println("Warning: Skipped change '" + nameOf(change)
            + "' of changeset '" + changeSet.getId() + "' ("
            + fileOf(changeSet) + "): " + reason);
    }

    /**
     * Why the file of a change was not read, for the stderr line of the
     * skipped change. Liquibase wraps the failure in exceptions whose
     * messages name only their cause's class, and the message of the first
     * cause is often no sentence: only a path for a file that is missing,
     * only the name for an encoding Java does not have. So the reason is
     * written here, from the path and the encoding as the changelog writes
     * them, and never holds anything read from a file.
     */
    private static String whyTheFileWasNotRead(Change change, Throwable failure) {
        String path = onOneLine(sqlFileNamedBy(change));
        if (causeOfType(failure, UnsupportedCharsetException.class) != null
                || causeOfType(failure, IllegalCharsetNameException.class) != null
                || causeOfType(failure, UnsupportedEncodingException.class) != null) {
            return "unknown encoding " + onOneLine(String.valueOf(encodingOf(change)));
        }
        if (causeOfType(failure, FileNotFoundException.class) != null
                || causeOfType(failure, NoSuchFileException.class) != null) {
            return "file not found: " + path + (isRelativeToTheChangelogFile(change)
                ? ", a path relative to the changelog file"
                : ", a path under the search path")
                + (ClasspathPrefix.of(path) == null
                    ? "" : "; " + ClasspathPrefix.whatToWriteInsteadOf(path));
        }
        Throwable firstCause = firstCauseOf(failure);
        return "the file " + path + " could not be read: "
            + firstCause.getClass().getSimpleName() + ": " + reasonOnOneLine(firstCause);
    }

    private static <T extends Throwable> T causeOfType(Throwable failure, Class<T> type) {
        Set<Throwable> seen = Collections.newSetFromMap(new IdentityHashMap<>());
        for (Throwable cause = failure; cause != null && seen.add(cause); cause = cause.getCause()) {
            if (type.isInstance(cause)) {
                return type.cast(cause);
            }
        }
        return null;
    }

    static Throwable firstCauseOf(Throwable failure) {
        Throwable cause = failure;
        while (cause.getCause() != null && cause.getCause() != cause) {
            cause = cause.getCause();
        }
        return cause;
    }

    private static String reasonOnOneLine(Throwable e) {
        String reason = e.getMessage() == null || e.getMessage().isBlank()
            ? e.toString() : e.getMessage();
        return reason.strip().replaceAll("\\s*\\R\\s*", " ");
    }

    /**
     * The changelog file the changeset is written in: the path Liquibase
     * read it from, relative to a resource root, normalized as Liquibase
     * normalizes the path it records (forward slashes, no `.` or `..`
     * segment) and without any leading slash: Liquibase takes one off,
     * and an include of `//db/001.sql` leaves one.
     *
     * ChangeSet.getFilePath() is the path the changeset is recorded under
     * in DATABASECHANGELOG, which is another one when a logicalFilePath
     * applies to the changeset: its own, that of its changelog, or that of
     * a changelog that includes its changelog. No file has to be at that
     * path, and one that names the changeset's own file may spell it as no
     * file is opened (`classpath:db/001.xml`), so nothing is reported
     * under it.
     */
    static String fileOf(ChangeSet changeSet) {
        DatabaseChangeLog changeLog = changeSet.getChangeLog();
        String readFrom = changeLog == null ? null : changeLog.getPhysicalFilePath();
        if (readFrom == null) {
            return changeSet.getFilePath();
        }
        String normalized = DatabaseChangeLog.normalizePath(readFrom);
        return normalized == null ? readFrom : normalized.replaceFirst("^/+", "");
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
     * Where a changeset stands in its changelog file: the file's lines and
     * the changeset's lines among them. Both are null for a changeset that
     * is not found, or whose file is not read for lines (XML).
     */
    static final class PlaceInItsFile {
        final ChangelogFile file;
        final ChangelogFile.ChangesetLines changeset;

        PlaceInItsFile(ChangelogFile file, ChangelogFile.ChangesetLines changeset) {
            this.file = file;
            this.changeset = changeset;
        }
    }

    /**
     * Looks the changeset up in its file, once: ChangelogFile.take hands
     * out each changeset of a file one time.
     *
     * @param changelogFileAt reads a changelog file for its lines
     * @param position the changeset's place among those Liquibase reports for its file
     * @param countReported how many changesets Liquibase reports for its file
     * @param countReportedWithTheSameIdAndAuthor how many of those have its id and author
     */
    static PlaceInItsFile placeInItsFile(
            String id, String xmlFile, Path fileOnDisk, String author,
            UnaryOperator<String> expanded,
            Function<Path, ChangelogFile> changelogFileAt,
            int position,
            int countReported,
            int countReportedWithTheSameIdAndAuthor) {
        try {
            ChangelogFile file = fileOnDisk == null ? null : changelogFileAt.apply(fileOnDisk);
            ChangelogFile.ChangesetLines changeset = file == null ? null
                : file.take(id, author, expanded, position, countReported,
                    countReportedWithTheSameIdAndAuthor);
            if (changeset != null) {
                return new PlaceInItsFile(file, changeset);
            }
        } catch (RuntimeException e) {
            warnThatTheLinesAreNotKnown(id, xmlFile, e);
        }
        return new PlaceInItsFile(null, null);
    }

    private static void warnThatTheLinesAreNotKnown(String id, String xmlFile, RuntimeException e) {
        System.err.println("Warning: could not work out the lines of changeset '"
            + id + "' (" + xmlFile + "): " + e);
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
        PlaceInItsFile place = placeInItsFile(
            entry.changeset_id, entry.xml_file, entry.fileOnDisk, entry.author, expanded,
            changelogFileAt, position, countReported, countReportedWithTheSameIdAndAuthor);
        return layOutSql(entry, place, changes, statementsOfEachChange, expanded, 0);
    }

    /**
     * @param statementsOfEachChange the statements of the entry, per change
     *     of the changeset; empty for a change that another entry of the
     *     changeset holds
     * @param linesOfEarlierEntries how many lines the statements take that
     *     earlier entries of the changeset hold. An XML changeset has its
     *     statements one after the other from the changeset's line, so
     *     those of a later entry start as many lines down
     */
    private static boolean layOutSql(
            ChangesetEntry entry,
            PlaceInItsFile place,
            List<Change> changes,
            List<List<String>> statementsOfEachChange,
            UnaryOperator<String> expanded,
            int linesOfEarlierEntries) {
        try {
            if (place.changeset != null) {
                entry.sql = sqlOnTheLinesOfTheFile(
                    place.file.lines(), place.changeset, changes, statementsOfEachChange, expanded);
                entry.xml_line = place.changeset.firstLine;
                entry.xmlLineIsSet = true;
                return true;
            }
        } catch (RuntimeException e) {
            warnThatTheLinesAreNotKnown(entry.changeset_id, entry.xml_file, e);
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
            entry.sql = "\n".repeat(linesOfEarlierEntries) + statements.stream()
                .map(statement -> statement + ";")
                .collect(Collectors.joining("\n"));
        }
        return false;
    }

    /**
     * Sets xml_line of an entry whose sql is in a file of its own to the
     * line its changeset opens on in the changelog, as layOutSql does for
     * an entry whose sql is in the changelog.
     */
    private static void setTheChangesetLine(ChangesetEntry entry, PlaceInItsFile place) {
        entry.xml_line = place.changeset != null ? place.changeset.firstLine : 1;
        entry.xmlLineIsSet =
            place.changeset != null || ChangelogFile.isOfAFormatReadForLines(entry.xml_file);
    }

    /**
     * The statement with its line breaks turned into spaces. One that holds
     * a `--` comment keeps its lines, as the comment would take in what
     * follows it.
     */
    static String onOneLine(String statement) {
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
                        "Search path is not a directory: " + FileNameEncoding.OF_THIS_JVM
                            .shown(directory.toAbsolutePath().toString()));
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
        FileNameEncoding names = FileNameEncoding.OF_THIS_JVM;
        throw new IllegalArgumentException("Changelog file " + names.shown(changelog.toString())
                + " is not under any search path: "
                + searchPaths.stream().map(names::shown).collect(Collectors.joining(", ")));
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
            return new ClasspathPrefix.Lookups(
                new ProjectResourceAccessor(resourceRoots.get(0), files));
        }
        List<ResourceAccessor> accessors = new ArrayList<>();
        for (Path root : resourceRoots) {
            accessors.add(new ProjectResourceAccessor(root, files));
        }
        return new ClasspathPrefix.Lookups(new CompositeResourceAccessor(accessors));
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

    /**
     * An entry whose sql Liquibase read from a file of its own: a sqlFile
     * change, or a createProcedure or createView written with a path. Its
     * xml_file and xml_line still say where its changeset is, and line N of
     * its sql is line N of sql_file. Only such an entry has the two keys,
     * so the output for a changelog without these changes is what it was.
     */
    @SuppressWarnings("unused")
    static final class SqlFileEntry extends ChangesetEntry {
        String sql_file;
        String sql_file_search_path;
    }
}
