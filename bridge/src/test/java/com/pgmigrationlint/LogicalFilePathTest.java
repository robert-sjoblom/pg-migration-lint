package com.pgmigrationlint;

import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.ValueSource;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.stream.Collectors;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * A logicalFilePath changes the path Liquibase records a changeset under,
 * and nothing the bridge reports: every entry names the file its changeset
 * is written in, and the lines of that file.
 */
class LogicalFilePathTest {

    @TempDir
    Path project;

    private static final String XML_HEADER_WITH_A_LOGICAL_FILE_PATH =
        ChangelogText.XML_HEADER.replace(
            "<databaseChangeLog ", "<databaseChangeLog logicalFilePath=\"legacy/moved.xml\" ");

    private Path write(String file, String content) throws Exception {
        Path path = project.resolve(file);
        Files.createDirectories(path.getParent());
        Files.writeString(path, content);
        return path;
    }

    private List<LiquibaseBridge.ChangesetEntry> entriesOf(String file, String content)
            throws Exception {
        return LiquibaseBridge.processChangelog(write(file, content).toString());
    }

    private static LiquibaseBridge.ChangesetEntry entry(
            List<LiquibaseBridge.ChangesetEntry> entries, String changesetId) {
        return entries.stream()
            .filter(e -> changesetId.equals(e.changeset_id))
            .findFirst()
            .orElseThrow(() -> new AssertionError("No entry for changeset " + changesetId));
    }

    private static List<String> filesOf(List<LiquibaseBridge.ChangesetEntry> entries) {
        return entries.stream().map(e -> e.xml_file).collect(Collectors.toList());
    }

    private static int fileLineOf(LiquibaseBridge.ChangesetEntry entry, String statementStart) {
        int at = entry.sql.indexOf(statementStart);
        assertTrue(at >= 0, "'" + statementStart + "' is not in the sql: " + entry.sql);
        int newlinesBefore = (int) entry.sql.substring(0, at).chars().filter(c -> c == '\n').count();
        return entry.xml_line + newlinesBefore;
    }

    @Test
    void xmlChangesetsOfAChangelogWithALogicalFilePathAreReportedUnderTheirFileAndLines()
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf("changes.xml",
            XML_HEADER_WITH_A_LOGICAL_FILE_PATH
            + "    <changeSet id=\"create-notes\" author=\"dev\">\n"
            + "        <sql>CREATE TABLE notes (id bigint)</sql>\n"
            + "    </changeSet>\n"
            + "    <changeSet id=\"index-notes\" author=\"dev\">\n"
            + "        <sql>CREATE INDEX notes_idx ON notes (id)</sql>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");

        assertEquals(List.of("changes.xml", "changes.xml"), filesOf(entries));
        assertEquals(6, entry(entries, "create-notes").xml_line);
        assertEquals(9, entry(entries, "index-notes").xml_line);
    }

    @Test
    void xmlChangesetWithALogicalFilePathOfItsOwnIsReportedUnderItsFileAndLine()
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf("changes.xml",
            ChangelogText.XML_HEADER
            + "    <changeSet id=\"create-notes\" author=\"dev\">\n"
            + "        <sql>CREATE TABLE notes (id bigint)</sql>\n"
            + "    </changeSet>\n"
            + "    <changeSet id=\"index-notes\" author=\"dev\" logicalFilePath=\"legacy/moved.xml\">\n"
            + "        <sql>CREATE INDEX notes_idx ON notes (id)</sql>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");

        assertEquals(List.of("changes.xml", "changes.xml"), filesOf(entries));
        assertEquals(9, entry(entries, "index-notes").xml_line);
    }

    @Test
    void yamlChangesetsOfAChangelogWithALogicalFilePathAreReportedUnderTheirFileAndLines()
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf("changes.yaml", """
            databaseChangeLog:
              - logicalFilePath: legacy/moved.yaml
              - changeSet:
                  id: create-notes
                  author: dev
                  changes:
                    - sql:
                        sql: CREATE TABLE notes (id bigint)
              - changeSet:
                  id: index-notes
                  author: dev
                  logicalFilePath: legacy/older.yaml
                  changes:
                    - createIndex:
                        tableName: notes
                        indexName: notes_idx
                        columns:
                          - column:
                              name: id
            """);

        assertEquals(List.of("changes.yaml", "changes.yaml"), filesOf(entries));
        assertEquals(8, fileLineOf(entry(entries, "create-notes"), "CREATE TABLE notes"));
        assertEquals(14, fileLineOf(entry(entries, "index-notes"), "CREATE INDEX notes_idx"));
    }

    @Test
    void jsonChangesetOfAChangelogWithALogicalFilePathIsReportedUnderItsFileAndLine()
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf("changes.json", """
            {"databaseChangeLog": [
              {"logicalFilePath": "legacy/moved.json"},
              {"changeSet": {"id": "create-notes", "author": "dev", "changes": [
                {"sql": {"sql": "CREATE TABLE notes (id bigint)"}}]}}
            ]}
            """);

        assertEquals(List.of("changes.json"), filesOf(entries));
        assertEquals(3, entry(entries, "create-notes").xml_line);
    }

    @Test
    void formattedSqlChangesetsUnderALogicalFilePathOfTheHeaderLineAreReportedUnderTheirFileAndLines()
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf("notes.sql", """
            --liquibase formatted sql logicalFilePath:legacy/moved.sql

            --changeset dev:create-notes
            CREATE TABLE notes (
                id bigint
            );

            --changeset dev:index-notes
            CREATE INDEX notes_idx
                ON notes (id);
            """);

        assertEquals(List.of("notes.sql", "notes.sql"), filesOf(entries));
        assertEquals(4, fileLineOf(entry(entries, "create-notes"), "CREATE TABLE notes"));
        assertEquals(9, fileLineOf(entry(entries, "index-notes"), "CREATE INDEX notes_idx"));
    }

    @Test
    void formattedSqlChangesetWithALogicalFilePathOnItsChangesetLineIsReportedUnderItsFileAndLines()
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf("notes.sql", """
            --liquibase formatted sql

            --changeset dev:create-notes logicalFilePath:legacy/moved.sql
            CREATE TABLE notes (
                id bigint
            );
            CREATE INDEX notes_idx ON notes (id);

            --changeset dev:analyze-notes
            ANALYZE notes;
            """);

        assertEquals(List.of("notes.sql", "notes.sql"), filesOf(entries));
        LiquibaseBridge.ChangesetEntry notes = entry(entries, "create-notes");
        assertEquals(3, notes.xml_line);
        assertEquals(4, fileLineOf(notes, "CREATE TABLE notes"));
        assertEquals(7, fileLineOf(notes, "CREATE INDEX notes_idx"));
        assertEquals(10, fileLineOf(entry(entries, "analyze-notes"), "ANALYZE notes"));
    }

    @Test
    void changesetsOfIncludedChangelogsAreReportedUnderTheirOwnFilesWhenTheMasterHasALogicalFilePath()
            throws Exception {
        write("changes/001-notes.xml", ChangelogText.XML_HEADER
            + "    <changeSet id=\"create-notes\" author=\"dev\">\n"
            + "        <sql>CREATE TABLE notes (id bigint)</sql>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");
        write("changes/002-index.sql", """
            --liquibase formatted sql

            --changeset dev:index-notes
            CREATE INDEX notes_idx ON notes (id);
            """);
        write("changes/all/003-drafts.yaml", """
            databaseChangeLog:
              - changeSet:
                  id: create-drafts
                  author: dev
                  changes:
                    - sql:
                        sql: CREATE TABLE drafts (id bigint)
            """);

        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf("master.xml",
            XML_HEADER_WITH_A_LOGICAL_FILE_PATH
            + "    <include file=\"changes/001-notes.xml\"/>\n"
            + "    <include file=\"changes/002-index.sql\" relativeToChangelogFile=\"true\"/>\n"
            + "    <includeAll path=\"changes/all\"/>\n"
            + "</databaseChangeLog>\n");

        assertEquals(
            List.of("changes/001-notes.xml", "changes/002-index.sql", "changes/all/003-drafts.yaml"),
            filesOf(entries));
        assertEquals(6, entry(entries, "create-notes").xml_line);
        assertEquals(4, fileLineOf(entry(entries, "index-notes"), "CREATE INDEX notes_idx"));
        assertEquals(7, fileLineOf(entry(entries, "create-drafts"), "CREATE TABLE drafts"));
    }

    @Test
    void sqlFileOfAChangesetRecordedUnderALogicalFilePathKeepsItsLinesAndTheChangesetItsFile()
            throws Exception {
        write("sql/index-notes.sql", "\nCREATE INDEX notes_idx\n    ON notes (id);\n");

        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf("changes.xml",
            XML_HEADER_WITH_A_LOGICAL_FILE_PATH
            + "    <changeSet id=\"index-notes\" author=\"dev\">\n"
            + "        <sqlFile path=\"sql/index-notes.sql\"/>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");

        assertEquals(1, entries.size());
        LiquibaseBridge.SqlFileEntry index = (LiquibaseBridge.SqlFileEntry) entries.get(0);
        assertEquals("changes.xml", index.xml_file);
        assertEquals(6, index.xml_line);
        assertEquals("sql/index-notes.sql", index.sql_file);
        assertEquals("\nCREATE INDEX notes_idx\n    ON notes (id);", index.sql);
    }

    @Test
    void changesetUnderASearchPathIsReportedUnderItsFileInThatSearchPath() throws Exception {
        Path changelog = write("resources/db/notes.sql", """
            --liquibase formatted sql logicalFilePath:legacy/moved.sql

            --changeset dev:create-notes
            CREATE TABLE notes (id bigint);
            """);
        String searchPath = project.resolve("resources").toString();

        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(changelog.toString(), List.of(searchPath));

        assertEquals(List.of("db/notes.sql"), filesOf(entries));
        assertEquals(searchPath, entries.get(0).search_path);
        assertEquals(3, entries.get(0).xml_line);
    }

    private void writeChangelogsRecordedUnderTheirOwnPathSpelled(String prefix) throws Exception {
        write("db/changelog/notes.xml", ChangelogText.XML_HEADER.replace(
                "<databaseChangeLog ",
                "<databaseChangeLog logicalFilePath=\"" + prefix + "notes.xml\" ")
            + "    <changeSet id=\"create-notes\" author=\"dev\">\n"
            + "        <sql>CREATE TABLE notes (id bigint)</sql>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");
        write("db/changelog/index.sql",
            "--liquibase formatted sql logicalFilePath:" + prefix + "index.sql\n\n"
            + "--changeset dev:index-notes\n"
            + "CREATE INDEX notes_idx ON notes (id);\n");
        write("master.xml", ChangelogText.XML_HEADER
            + "    <include file=\"db/changelog/notes.xml\"/>\n"
            + "    <include file=\"db/changelog/index.sql\"/>\n"
            + "</databaseChangeLog>\n");
    }

    private static void assertReportedUnderTheirFilesAndLines(
            List<LiquibaseBridge.ChangesetEntry> entries) {
        assertEquals(List.of("db/changelog/notes.xml", "db/changelog/index.sql"), filesOf(entries));
        assertEquals(6, entry(entries, "create-notes").xml_line);
        assertEquals(4, fileLineOf(entry(entries, "index-notes"), "CREATE INDEX notes_idx"));
    }

    @ParameterizedTest
    @ValueSource(strings = {
        "classpath:db/changelog/",
        "classpath:/db/changelog/",
        "/db/changelog/",
        "db/elsewhere/../changelog/",
    })
    void changesetRecordedUnderItsOwnPathInAnotherSpellingIsReportedUnderThePathOfItsFile(
            String prefix) throws Exception {
        writeChangelogsRecordedUnderTheirOwnPathSpelled(prefix);

        assertReportedUnderTheirFilesAndLines(
            LiquibaseBridge.processChangelog(project.resolve("master.xml").toString()));
    }

    @ParameterizedTest
    @ValueSource(strings = {
        "classpath:db/changelog/",
        "classpath:/db/changelog/",
        "/db/changelog/",
        "db/elsewhere/../changelog/",
    })
    void changesetRecordedUnderItsOwnPathInAnotherSpellingNamesTheSearchPathThatHasItsFile(
            String prefix) throws Exception {
        writeChangelogsRecordedUnderTheirOwnPathSpelled(prefix);
        String searchPath = project.toString();

        List<LiquibaseBridge.ChangesetEntry> entries = LiquibaseBridge.processChangelog(
            project.resolve("master.xml").toString(), List.of(searchPath));

        assertReportedUnderTheirFilesAndLines(entries);
        assertEquals(List.of(searchPath, searchPath),
            entries.stream().map(e -> e.search_path).collect(Collectors.toList()));
    }

    @ParameterizedTest
    @ValueSource(strings = {
        "//db/changelog/",
        "///db/changelog/",
        "./db/changelog/",
        "db/elsewhere/../changelog/",
    })
    void changelogIncludedByAPathThatIsNotNormalizedIsReportedUnderItsNormalizedPath(
            String directoryAsIncluded) throws Exception {
        writeChangelogsRecordedUnderTheirOwnPathSpelled("db/changelog/");
        write("master.xml", ChangelogText.XML_HEADER
            + "    <include file=\"" + directoryAsIncluded + "notes.xml\"/>\n"
            + "    <include file=\"" + directoryAsIncluded + "index.sql\"/>\n"
            + "</databaseChangeLog>\n");

        assertReportedUnderTheirFilesAndLines(
            LiquibaseBridge.processChangelog(project.resolve("master.xml").toString()));
    }

    @Test
    void warningOfASkippedChangeNamesTheFileOfItsChangesetAndNotTheLogicalFilePath()
            throws Exception {
        Path changelog = write("changes.xml", XML_HEADER_WITH_A_LOGICAL_FILE_PATH
            + "    <changeSet id=\"index-notes\" author=\"dev\">\n"
            + "        <sql>CREATE TABLE notes (id bigint)</sql>\n"
            + "        <sqlFile path=\"sql/not-here.sql\"/>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");

        PrintStream stderr = System.err;
        ByteArrayOutputStream captured = new ByteArrayOutputStream();
        System.setErr(new PrintStream(captured, true, StandardCharsets.UTF_8));
        try {
            LiquibaseBridge.processChangelog(changelog.toString());
        } finally {
            System.setErr(stderr);
        }

        String warnings = captured.toString(StandardCharsets.UTF_8);
        assertTrue(warnings.contains("'index-notes' (changes.xml): file not found"), warnings);
    }
}
