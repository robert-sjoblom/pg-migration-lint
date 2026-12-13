package com.pgmigrationlint;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import liquibase.changelog.ChangeLogParameters;
import liquibase.changelog.ChangeSet;
import liquibase.changelog.DatabaseChangeLog;
import liquibase.database.Database;
import liquibase.database.DatabaseFactory;
import liquibase.database.OfflineConnection;
import liquibase.parser.ChangeLogParser;
import liquibase.parser.ChangeLogParserFactory;
import liquibase.resource.CompositeResourceAccessor;
import liquibase.resource.DirectoryResourceAccessor;
import liquibase.resource.Resource;
import liquibase.resource.ResourceAccessor;
import liquibase.sql.Sql;
import liquibase.sqlgenerator.SqlGeneratorFactory;
import liquibase.statement.SqlStatement;

import java.io.File;
import java.io.IOException;
import java.io.PrintStream;
import java.nio.file.Files;
import java.nio.file.InvalidPathException;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Minimal CLI that embeds Liquibase and produces JSON output mapping changesets
 * to their SQL statements with line numbers.
 *
 * Usage: java -jar liquibase-bridge.jar --changelog <path> [--search-path <dir>]...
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
 * Exits 2 on an argument it does not know or that lacks its value, so that a
 * caller passing an option of a later release is told, not ignored.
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

    static final String USAGE =
        "Usage: java -jar liquibase-bridge.jar --changelog <path> [--search-path <dir>]...";

    public static void main(String[] args) {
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
            List<ChangesetEntry> entries =
                processChangelog(arguments.changelogPath, arguments.searchPaths);
            jsonOutput.println(toJson(entries, !arguments.searchPaths.isEmpty()));
        } catch (Throwable e) {
            // An Error (no memory, a missing class) is reported like an
            // exception, so that every failure of a run with search paths
            // names them.
            if (!arguments.searchPaths.isEmpty()) {
                System.err.println(SEARCH_PATHS_LINE_START
                    + String.join(", ", arguments.searchPaths));
            }
            System.err.println("Error processing changelog: " + e.getMessage());
            e.printStackTrace(System.err);
            System.exit(1);
        }
    }

    static class Arguments {
        final String changelogPath;
        final List<String> searchPaths;

        private Arguments(String changelogPath, List<String> searchPaths) {
            this.changelogPath = changelogPath;
            this.searchPaths = searchPaths;
        }

        static Arguments parse(String[] args) {
            String changelogPath = null;
            List<String> searchPaths = new ArrayList<>();

            for (int i = 0; i < args.length; i += 2) {
                String option = args[i];
                if (!"--changelog".equals(option) && !"--search-path".equals(option)) {
                    throw new IllegalArgumentException("unknown argument '" + option + "'");
                }
                if (i + 1 >= args.length) {
                    throw new IllegalArgumentException(option + " needs a value");
                }
                if ("--changelog".equals(option)) {
                    changelogPath = args[i + 1];
                } else {
                    searchPaths.add(args[i + 1]);
                }
            }

            if (changelogPath == null) {
                throw new IllegalArgumentException("--changelog is required");
            }
            return new Arguments(changelogPath, searchPaths);
        }
    }

    /**
     * With search paths, an entry whose file no search path has is written
     * with "search_path": null, which tells it from the output of a bridge
     * that does not know search paths and writes no such key.
     */
    static String toJson(List<ChangesetEntry> entries, boolean withSearchPaths) {
        GsonBuilder builder = new GsonBuilder().setPrettyPrinting();
        if (withSearchPaths) {
            builder.serializeNulls();
        }
        return builder.create().toJson(entries);
    }

    static List<ChangesetEntry> processChangelog(String changelogPath) throws Exception {
        return processChangelog(changelogPath, List.of());
    }

    static List<ChangesetEntry> processChangelog(String changelogPath, List<String> searchPaths)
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

        ResourceAccessor resourceAccessor = resourceAccessorOver(resourceRoots);

        // Use an offline PostgreSQL connection so Liquibase can generate SQL
        // without requiring an actual database.
        OfflineConnection connection = new OfflineConnection(
                "offline:postgresql?outputLiquibaseSql=none",
                resourceAccessor
        );
        Database database = DatabaseFactory.getInstance().findCorrectDatabaseImplementation(connection);

        ChangeLogParser parser = ChangeLogParserFactory.getInstance()
                .getParser(relativeChangelog, resourceAccessor);
        DatabaseChangeLog changeLog = parser.parse(relativeChangelog,
                new ChangeLogParameters(database), resourceAccessor);

        List<ChangesetEntry> entries = new ArrayList<>();
        int skippedCount = 0;

        for (ChangeSet changeSet : changeLog.getChangeSets()) {
            try {
                StringBuilder sqlBuilder = new StringBuilder();

                // Forward changes only, the SQL `update` runs. Liquibase keeps
                // <rollback> contents in changeSet.getRollback() and derives
                // automatic rollbacks only when rolling back, so neither is
                // emitted.
                for (var change : changeSet.getChanges()) {
                    SqlStatement[] statements = change.generateStatements(database);
                    for (SqlStatement statement : statements) {
                        Sql[] sqls = SqlGeneratorFactory.getInstance()
                                .generateSql(statement, database);
                        for (Sql sql : sqls) {
                            if (sqlBuilder.length() > 0) {
                                sqlBuilder.append("\n");
                            }
                            sqlBuilder.append(sql.toSql()).append(";");
                        }
                    }
                }

                String generatedSql = sqlBuilder.toString();
                if (generatedSql.isEmpty()) {
                    // Skip changesets that produce no SQL (e.g., preconditions-only).
                    continue;
                }

                ChangesetEntry entry = new ChangesetEntry();
                entry.changeset_id = changeSet.getId();
                entry.author = changeSet.getAuthor() != null ? changeSet.getAuthor() : "";
                entry.sql = generatedSql;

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

                // Liquibase does not expose the XML line number directly in all versions,
                // so we default to 1 if unavailable. The Rust side handles this gracefully.
                entry.xml_line = 1;

                entry.run_in_transaction = changeSet.isRunInTransaction();

                entries.add(entry);
            } catch (Exception e) {
                skippedCount++;
                System.err.println("Warning: Skipped changeset '"
                    + changeSet.getId() + "' (" + changeSet.getFilePath()
                    + "): " + e.getMessage());
            }
        }

        if (skippedCount > 0) {
            System.err.println("Warning: " + skippedCount
                + " changeset(s) skipped due to SQL generation errors");
        }

        resolveXmlLineNumbers(entries);

        return entries;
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

    private static ResourceAccessor resourceAccessorOver(List<Path> resourceRoots)
            throws IOException {
        if (resourceRoots.size() == 1) {
            return new DirectoryResourceAccessor(resourceRoots.get(0));
        }
        List<ResourceAccessor> accessors = new ArrayList<>();
        for (Path root : resourceRoots) {
            accessors.add(new DirectoryResourceAccessor(root));
        }
        return new CompositeResourceAccessor(accessors);
    }

    /**
     * Post-process entries to resolve XML line numbers by scanning the source files
     * for changeset ID attributes. Falls back to line 1 if the file cannot be read
     * or the changeset ID is not found.
     */
    static void resolveXmlLineNumbers(List<ChangesetEntry> entries) {
        // Group entries by xml_file to avoid re-reading the same file
        Map<String, List<ChangesetEntry>> byFile = new HashMap<>();
        for (ChangesetEntry entry : entries) {
            byFile.computeIfAbsent(entry.xml_file, k -> new ArrayList<>()).add(entry);
        }

        for (Map.Entry<String, List<ChangesetEntry>> group : byFile.entrySet()) {
            Path filePath = group.getValue().get(0).fileOnDisk;
            if (filePath == null) {
                continue;
            }
            List<String> lines;
            try {
                lines = Files.readAllLines(filePath);
            } catch (IOException e) {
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
        int xml_line;
        boolean run_in_transaction;
    }
}
