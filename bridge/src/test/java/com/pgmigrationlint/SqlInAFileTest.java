package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeEach;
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

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * A sqlFile change, and a createProcedure or createView change written
 * with a path, has its SQL in a file of its own. The bridge emits that SQL
 * in an entry of its own, which names the file and has each statement on
 * the line of the file it starts on.
 */
class SqlInAFileTest {

    @TempDir
    Path directory;

    Path project;

    @BeforeEach
    void createTheProject() throws Exception {
        project = Files.createDirectories(directory.toRealPath().resolve("project"));
    }

    private static final class Run {
        final List<LiquibaseBridge.ChangesetEntry> entries;
        final String stderr;

        Run(List<LiquibaseBridge.ChangesetEntry> entries, String stderr) {
            this.entries = entries;
            this.stderr = stderr;
        }
    }

    private interface Bridge {
        List<LiquibaseBridge.ChangesetEntry> entries() throws Exception;
    }

    private static Run run(Bridge bridge) throws Exception {
        PrintStream stderr = System.err;
        ByteArrayOutputStream captured = new ByteArrayOutputStream();
        System.setErr(new PrintStream(captured, true, StandardCharsets.UTF_8));
        try {
            return new Run(bridge.entries(), captured.toString(StandardCharsets.UTF_8));
        } finally {
            System.setErr(stderr);
        }
    }

    private Path xml(String changeSets) throws Exception {
        Path changelog = project.resolve("changelog.xml");
        Files.writeString(changelog,
            ChangelogText.XML_HEADER + changeSets + "</databaseChangeLog>\n");
        return changelog;
    }

    private Run runXml(String changeSets) throws Exception {
        Path changelog = xml(changeSets);
        return run(() -> LiquibaseBridge.processChangelog(changelog.toString()));
    }

    private static String changeSet(String changes) {
        return "    <changeSet id=\"from-a-file\" author=\"alice\">\n"
            + changes
            + "    </changeSet>\n";
    }

    private static LiquibaseBridge.SqlFileEntry inAFile(LiquibaseBridge.ChangesetEntry entry) {
        assertTrue(entry instanceof LiquibaseBridge.SqlFileEntry,
            "the entry names no sql_file: " + entry.sql);
        return (LiquibaseBridge.SqlFileEntry) entry;
    }

    private static LiquibaseBridge.SqlFileEntry onlyEntryInAFile(Run run) {
        assertEquals(1, run.entries.size(), run.stderr);
        return inAFile(run.entries.get(0));
    }

    /** The line of the entry's own file that the statement starts on. */
    private static int lineOf(LiquibaseBridge.SqlFileEntry entry, String statementStart) {
        int at = entry.sql.indexOf(statementStart);
        assertTrue(at >= 0, "'" + statementStart + "' is not in the sql: " + entry.sql);
        return 1 + (int) entry.sql.substring(0, at).chars().filter(c -> c == '\n').count();
    }

    private static final String TWO_INDEXES =
        "-- the indexes of the countries\n"
        + "\n"
        + "CREATE INDEX countries_code_idx ON countries (code);\n"
        + "\n"
        + "CREATE INDEX countries_name_idx\n"
        + "    ON countries (name);\n";

    @Test
    void statementsOfASqlFileAreEmittedWithoutAWarning() throws Exception {
        Files.writeString(project.resolve("index.sql"),
            "CREATE INDEX countries_code_idx ON countries (code);\n");

        Run run = runXml(changeSet("        <sqlFile path=\"index.sql\"/>\n"));

        assertEquals(1, run.entries.size(), run.stderr);
        assertEquals("CREATE INDEX countries_code_idx ON countries (code);",
            run.entries.get(0).sql);
        assertEquals("", run.stderr);
    }

    @Test
    void entryOfASqlFileNamesTheFileAndStillTheChangesetAndItsLineInTheChangelog()
            throws Exception {
        Files.createDirectories(project.resolve("sql"));
        Files.writeString(project.resolve("sql/indexes.sql"), TWO_INDEXES);

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(
            runXml(changeSet("        <sqlFile path=\"sql/indexes.sql\"/>\n")));

        assertEquals("sql/indexes.sql", entry.sql_file);
        assertNull(entry.sql_file_search_path);
        assertEquals("changelog.xml", entry.xml_file);
        assertEquals(6, entry.xml_line);
        assertEquals("from-a-file", entry.changeset_id);
        assertEquals("alice", entry.author);
    }

    @Test
    void statementsOfASqlFileAreOnTheLinesOfThatFileTheyStartOn() throws Exception {
        Files.writeString(project.resolve("indexes.sql"), TWO_INDEXES);

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(
            runXml(changeSet("        <sqlFile path=\"indexes.sql\"/>\n")));

        assertEquals(3, lineOf(entry, "CREATE INDEX countries_code_idx"));
        assertEquals(5, lineOf(entry, "CREATE INDEX countries_name_idx"));
        assertEquals(
            "\n\nCREATE INDEX countries_code_idx ON countries (code);\n\n"
                + "CREATE INDEX countries_name_idx\n    ON countries (name);",
            entry.sql);
    }

    @Test
    void sqlFileRelativeToTheChangelogFileIsReadFromBesideTheChangelog() throws Exception {
        Path changes = Files.createDirectories(project.resolve("changes"));
        Files.writeString(changes.resolve("index.sql"), "CREATE INDEX i ON countries (code);\n");
        Files.writeString(changes.resolve("001.xml"), ChangelogText.XML_HEADER
            + changeSet("        <sqlFile path=\"index.sql\" relativeToChangelogFile=\"true\"/>\n")
            + "</databaseChangeLog>\n");

        Run run = runXml(
            "    <include file=\"changes/001.xml\"/>\n");

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(run);
        assertEquals("changes/index.sql", entry.sql_file);
        assertEquals("changes/001.xml", entry.xml_file);
        assertEquals("CREATE INDEX i ON countries (code);", entry.sql);
    }

    @Test
    void sqlFileBesideTheChangelogButUnderNoResourceRootIsNamedByItsAbsolutePath()
            throws Exception {
        Path resources = Files.createDirectories(project.resolve("resources"));
        Path shared = Files.createDirectories(project.resolve("shared"));
        Files.writeString(shared.resolve("index.sql"), "CREATE INDEX i ON countries (code);\n");
        Path changelog = resources.resolve("changelog.xml");
        Files.writeString(changelog, ChangelogText.XML_HEADER
            + changeSet("        <sqlFile path=\"../shared/index.sql\""
                + " relativeToChangelogFile=\"true\"/>\n")
            + "</databaseChangeLog>\n");

        Run run = run(() -> LiquibaseBridge.processChangelog(
            changelog.toString(), List.of(resources.toString()), java.util.Map.of(),
            List.of(project.toString())));

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(run);
        assertEquals(shared.resolve("index.sql").toString(), entry.sql_file);
        assertNull(entry.sql_file_search_path);
        assertEquals(resources.toString(), entry.search_path);
    }

    @Test
    void sqlFileIsNamedWithTheSearchPathItWasFoundInWhichMayNotBeTheChangelogs()
            throws Exception {
        Path changelogs = Files.createDirectories(project.resolve("changelogs"));
        Path scripts = Files.createDirectories(project.resolve("scripts"));
        Files.createDirectories(scripts.resolve("sql"));
        Files.writeString(scripts.resolve("sql/index.sql"), "CREATE INDEX i ON countries (code);\n");
        Path changelog = changelogs.resolve("changelog.xml");
        Files.writeString(changelog, ChangelogText.XML_HEADER
            + changeSet("        <sqlFile path=\"sql/index.sql\"/>\n")
            + "</databaseChangeLog>\n");

        Run run = run(() -> LiquibaseBridge.processChangelog(
            changelog.toString(), List.of(changelogs.toString(), scripts.toString())));

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(run);
        assertEquals("sql/index.sql", entry.sql_file);
        assertEquals(scripts.toString(), entry.sql_file_search_path);
        assertEquals("changelog.xml", entry.xml_file);
        assertEquals(changelogs.toString(), entry.search_path);
    }

    @Test
    void sqlFileThatIsNotSplitIsOneStatementWithItsDelimitersLeftIn() throws Exception {
        Files.writeString(project.resolve("two.sql"), "SELECT 1;\nSELECT 2;\n");

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(
            runXml(changeSet("        <sqlFile path=\"two.sql\" splitStatements=\"false\"/>\n")));

        assertEquals("SELECT 1;\nSELECT 2;;", entry.sql);
    }

    @Test
    void sqlFileIsSplitAtItsEndDelimiter() throws Exception {
        Files.writeString(project.resolve("two.sql"),
            "CREATE FUNCTION one() RETURNS integer AS 'SELECT 1; SELECT 2' LANGUAGE sql\n"
            + "/\n"
            + "SELECT one()\n"
            + "/\n");

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(
            runXml(changeSet("        <sqlFile path=\"two.sql\" endDelimiter=\"\\n/\"/>\n")));

        assertEquals(
            "CREATE FUNCTION one() RETURNS integer AS 'SELECT 1; SELECT 2' LANGUAGE sql;\n\n"
                + "SELECT one();",
            entry.sql);
    }

    @Test
    void commentsOfASqlFileAreKeptUnlessTheChangeStripsThem() throws Exception {
        Files.writeString(project.resolve("commented.sql"),
            "/* why */ CREATE INDEX i ON countries (code);\n");

        String kept = onlyEntryInAFile(
            runXml(changeSet("        <sqlFile path=\"commented.sql\"/>\n"))).sql;
        String stripped = onlyEntryInAFile(runXml(
            changeSet("        <sqlFile path=\"commented.sql\" stripComments=\"true\"/>\n"))).sql;

        assertEquals("CREATE INDEX i ON countries (code);", stripped);
        assertEquals("/* why */ CREATE INDEX i ON countries (code);", kept);
    }

    @Test
    void sqlFileIsReadInTheEncodingTheChangeNames() throws Exception {
        Files.write(project.resolve("latin.sql"),
            "COMMENT ON TABLE countries IS 'länder';\n".getBytes(StandardCharsets.ISO_8859_1));

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(
            runXml(changeSet("        <sqlFile path=\"latin.sql\" encoding=\"ISO-8859-1\"/>\n")));

        assertEquals("COMMENT ON TABLE countries IS 'länder';", entry.sql);
    }

    @Test
    void sqlFileForAnotherDatabaseEmitsNothingAndIsNotRead() throws Exception {
        Run run = runXml(
            changeSet("        <sqlFile path=\"no-such-file.sql\" dbms=\"oracle\"/>\n"));

        assertEquals(List.of(), run.entries);
        assertEquals("", run.stderr);
    }

    @Test
    void sqlFileThatRulesPostgresOutEmitsNothing() throws Exception {
        Files.writeString(project.resolve("index.sql"), "CREATE INDEX i ON countries (code);\n");

        Run run = runXml(changeSet("        <sqlFile path=\"index.sql\" dbms=\"!postgresql\"/>\n"));

        assertEquals(List.of(), run.entries);
        assertEquals("", run.stderr);
    }

    @ParameterizedTest
    @ValueSource(strings = {
        "<sqlFile path=\"index.sql\" dbms=\"pg\"/>",
        "<sqlFile path=\"index.sql\" dbms=\"oracle, postgres\"/>",
        "<createProcedure path=\"index.sql\" dbms=\"postgres\"/>",
    })
    void dbmsThatIsNoNameOfADatabaseEmitsNothingAndSaysSo(String change) throws Exception {
        Files.writeString(project.resolve("index.sql"), "SELECT code FROM countries\n");
        String dbms = change.replaceAll(".*dbms=\"([^\"]*)\".*", "$1");

        Run run = runXml(changeSet("        " + change + "\n"));

        assertEquals(List.of(), run.entries);
        List<String> lines = run.stderr.lines().toList();
        assertEquals(1, lines.size(), run.stderr);
        assertTrue(lines.get(0).startsWith("Warning: change '"), run.stderr);
        assertTrue(lines.get(0).endsWith("' of changeset 'from-a-file' (changelog.xml) gives no"
            + " SQL: its dbms \"" + dbms + "\" holds a name that Liquibase knows no database by"
            + " (PostgreSQL is \"postgresql\"), so its file is not read"), run.stderr);
    }

    @Test
    void sqlFileForPostgresAmongOtherDatabasesIsEmitted() throws Exception {
        Files.writeString(project.resolve("index.sql"), "CREATE INDEX i ON countries (code);\n");

        Run run = runXml(
            changeSet("        <sqlFile path=\"index.sql\" dbms=\"oracle, postgresql\"/>\n"));

        assertEquals("CREATE INDEX i ON countries (code);", onlyEntryInAFile(run).sql);
    }

    @Test
    void createProcedureForAnotherDatabaseEmitsNothing() throws Exception {
        Files.writeString(project.resolve("function.sql"), "CREATE PROCEDURE p() AS BEGIN END;\n");

        Run run = runXml(
            changeSet("        <createProcedure path=\"function.sql\" dbms=\"mssql\"/>\n"));

        assertEquals(List.of(), run.entries);
    }

    @Test
    void sqlFileOfAChangesetThatRunsOutsideATransactionSaysSo() throws Exception {
        Files.writeString(project.resolve("index.sql"),
            "CREATE INDEX CONCURRENTLY i ON countries (code);\n");

        Run run = runXml(
            "    <changeSet id=\"concurrently\" author=\"alice\" runInTransaction=\"false\">\n"
            + "        <sqlFile path=\"index.sql\"/>\n"
            + "    </changeSet>\n"
            + "    <changeSet id=\"in-a-transaction\" author=\"alice\">\n"
            + "        <sqlFile path=\"index.sql\"/>\n"
            + "    </changeSet>\n");

        assertEquals(2, run.entries.size(), run.stderr);
        assertFalse(run.entries.get(0).run_in_transaction);
        assertTrue(run.entries.get(1).run_in_transaction);
    }

    @Test
    void propertiesOfTheChangelogAreFilledIntoASqlFileAsLiquibaseDoes() throws Exception {
        Files.writeString(project.resolve("index.sql"),
            "\nCREATE INDEX ${index.name} ON countries (code);\n");

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(runXml(
            "    <property name=\"index.name\" value=\"countries_code_idx\"/>\n"
            + changeSet("        <sqlFile path=\"index.sql\"/>\n")));

        assertEquals("\nCREATE INDEX countries_code_idx ON countries (code);", entry.sql);
    }

    @Test
    void environmentVariableThatIsNotPassedIsNotFilledIntoASqlFile() throws Exception {
        Files.writeString(project.resolve("index.sql"), "SELECT '${PATH}';\n");

        LiquibaseBridge.SqlFileEntry entry =
            onlyEntryInAFile(runXml(changeSet("        <sqlFile path=\"index.sql\"/>\n")));

        assertEquals("SELECT '${PATH}';", entry.sql);
    }

    private static final String FUNCTION =
        "-- counts the countries\n"
        + "CREATE OR REPLACE FUNCTION count_countries() RETURNS bigint AS $$\n"
        + "BEGIN\n"
        + "    RETURN (SELECT count(*) FROM countries);\n"
        + "END;\n"
        + "$$ LANGUAGE plpgsql;\n";

    @Test
    void createProcedureWrittenWithAPathIsTheWholeFileAsOneStatementOnItsLines()
            throws Exception {
        Files.writeString(project.resolve("function.sql"), FUNCTION);

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(
            runXml(changeSet("        <createProcedure path=\"function.sql\"/>\n")));

        assertEquals("function.sql", entry.sql_file);
        assertEquals(FUNCTION.strip().replace("-- counts the countries", ""), entry.sql);
        assertEquals(2, lineOf(entry, "CREATE OR REPLACE FUNCTION"));
        assertEquals(6, lineOf(entry, "$$ LANGUAGE plpgsql"));
    }

    @Test
    void createViewWrittenWithAPathIsTheQueryOfTheFileOnItsLines() throws Exception {
        Files.writeString(project.resolve("view.sql"),
            "-- the countries of Europe\nSELECT code\nFROM countries\nWHERE continent = 'EU'\n");

        LiquibaseBridge.SqlFileEntry entry = onlyEntryInAFile(runXml(
            changeSet("        <createView viewName=\"european\" path=\"view.sql\"/>\n")));

        assertEquals("view.sql", entry.sql_file);
        assertEquals(1, lineOf(entry, "CREATE VIEW european AS"));
        assertEquals(2, lineOf(entry, "SELECT code"));
        assertEquals(3, lineOf(entry, "FROM countries"));
    }

    @Test
    void createViewWrittenWithAPathRelativeToTheChangelogFileIsRead() throws Exception {
        Path changes = Files.createDirectories(project.resolve("changes"));
        Files.writeString(changes.resolve("view.sql"), "SELECT code FROM countries\n");
        Files.writeString(changes.resolve("001.xml"), ChangelogText.XML_HEADER
            + changeSet("        <createView viewName=\"codes\" path=\"view.sql\""
                + " relativeToChangelogFile=\"true\" replaceIfExists=\"true\"/>\n")
            + "</databaseChangeLog>\n");

        LiquibaseBridge.SqlFileEntry entry =
            onlyEntryInAFile(runXml("    <include file=\"changes/001.xml\"/>\n"));

        assertEquals("changes/view.sql", entry.sql_file);
        assertEquals("CREATE OR REPLACE VIEW codes AS SELECT code FROM countries;", entry.sql);
    }

    private static final String TABLE_THEN_FILE_THEN_INDEX =
        "        <createTable tableName=\"countries\">\n"
        + "            <column name=\"code\" type=\"varchar(2)\"/>\n"
        + "        </createTable>\n"
        + "        <sqlFile path=\"function.sql\" splitStatements=\"false\"/>\n"
        + "        <createIndex tableName=\"countries\" indexName=\"countries_code_idx\">\n"
        + "            <column name=\"code\"/>\n"
        + "        </createIndex>\n"
        + "        <addColumn tableName=\"countries\">\n"
        + "            <column name=\"name\" type=\"text\"/>\n"
        + "        </addColumn>\n";

    @Test
    void changesAroundASqlFileAreEntriesOfTheirOwnInTheOrderLiquibaseRunsThem() throws Exception {
        Files.writeString(project.resolve("function.sql"), FUNCTION);

        Run run = runXml(changeSet(TABLE_THEN_FILE_THEN_INDEX));

        assertEquals(3, run.entries.size(), run.stderr);
        assertFalse(run.entries.get(0) instanceof LiquibaseBridge.SqlFileEntry);
        assertEquals("CREATE TABLE countries (code VARCHAR(2));", run.entries.get(0).sql);
        assertEquals("function.sql", inAFile(run.entries.get(1)).sql_file);
        assertFalse(run.entries.get(2) instanceof LiquibaseBridge.SqlFileEntry);
        for (LiquibaseBridge.ChangesetEntry entry : run.entries) {
            assertEquals("from-a-file", entry.changeset_id);
            assertEquals("changelog.xml", entry.xml_file);
            assertEquals(6, entry.xml_line);
        }
    }

    @Test
    void xmlStatementsAfterASqlFileFollowThoseBeforeItOneLineEach() throws Exception {
        Files.writeString(project.resolve("function.sql"), FUNCTION);

        Run run = runXml(changeSet(TABLE_THEN_FILE_THEN_INDEX));

        assertEquals(
            "\nCREATE INDEX countries_code_idx ON countries(code);\n"
                + "ALTER TABLE countries ADD name TEXT;",
            run.entries.get(2).sql);
    }

    @Test
    void yamlStatementsAroundASqlFileAreOnTheLinesOfTheirChanges() throws Exception {
        Files.writeString(project.resolve("function.sql"), FUNCTION);
        Path changelog = project.resolve("changelog.yaml");
        Files.writeString(changelog,
            "databaseChangeLog:\n"
            + "  - changeSet:\n"
            + "      id: from-a-file\n"
            + "      author: alice\n"
            + "      changes:\n"
            + "        - createTable:\n"
            + "            tableName: countries\n"
            + "            columns:\n"
            + "              - column:\n"
            + "                  name: code\n"
            + "                  type: varchar(2)\n"
            + "        - sqlFile:\n"
            + "            path: function.sql\n"
            + "            splitStatements: false\n"
            + "        - createIndex:\n"
            + "            indexName: countries_code_idx\n"
            + "            tableName: countries\n"
            + "            columns:\n"
            + "              - column:\n"
            + "                  name: code\n");

        Run run = run(() -> LiquibaseBridge.processChangelog(changelog.toString()));

        assertEquals(3, run.entries.size(), run.stderr);
        assertEquals("", run.stderr);
        for (LiquibaseBridge.ChangesetEntry entry : run.entries) {
            assertEquals(2, entry.xml_line);
        }
        assertEquals("\n\n\n\nCREATE TABLE countries (code VARCHAR(2));", run.entries.get(0).sql);
        assertEquals(2, lineOf(inAFile(run.entries.get(1)), "CREATE OR REPLACE FUNCTION"));
        assertEquals("\n".repeat(13) + "CREATE INDEX countries_code_idx ON countries(code);",
            run.entries.get(2).sql);
    }

    @Test
    void sqlFileThatDoesNotExistIsSkippedAsAFileNotFoundAndItsChangesetIsStillRead()
            throws Exception {
        Run run = runXml(changeSet(TABLE_THEN_FILE_THEN_INDEX));

        assertEquals(1, run.entries.size(), run.stderr);
        assertEquals(
            "CREATE TABLE countries (code VARCHAR(2));\n"
                + "CREATE INDEX countries_code_idx ON countries(code);\n"
                + "ALTER TABLE countries ADD name TEXT;",
            run.entries.get(0).sql);
        List<String> lines = run.stderr.lines().toList();
        assertEquals(2, lines.size(), run.stderr);
        assertEquals("Warning: Skipped change 'sqlFile' of changeset 'from-a-file'"
            + " (changelog.xml): file not found: function.sql, a path under the search path",
            lines.get(0));
        assertTrue(lines.get(1).startsWith("Warning: 1 change(s) were skipped"), run.stderr);
    }

    @ParameterizedTest
    @ValueSource(strings = {
        "<sqlFile path=\"sql/missing.sql\" relativeToChangelogFile=\"true\"/>",
        "<createProcedure path=\"sql/missing.sql\" relativeToChangelogFile=\"true\"/>",
        "<createView viewName=\"v\" path=\"sql/missing.sql\" relativeToChangelogFile=\"true\"/>",
    })
    void missingFileRelativeToTheChangelogFileIsSkippedAsAFileNotFound(String change)
            throws Exception {
        Run run = runXml(changeSet("        " + change + "\n"));

        assertEquals(List.of(), run.entries);
        List<String> lines = run.stderr.lines().toList();
        assertEquals(2, lines.size(), run.stderr);
        assertTrue(lines.get(0).endsWith(" of changeset 'from-a-file' (changelog.xml): file not"
            + " found: sql/missing.sql, a path relative to the changelog file"), run.stderr);
    }

    @ParameterizedTest
    @ValueSource(strings = {
        "<sqlFile path=\"index.sql\" encoding=\"klingon-8\"/>",
        "<sqlFile path=\"index.sql\" encoding=\"../not a charset name\"/>",
        "<createProcedure path=\"index.sql\" encoding=\"klingon-8\"/>",
        "<createView viewName=\"v\" path=\"index.sql\" encoding=\"klingon-8\"/>",
    })
    void fileInAnEncodingJavaDoesNotHaveIsSkippedAsAnUnknownEncoding(String change)
            throws Exception {
        Files.writeString(project.resolve("index.sql"), "SELECT code FROM countries\n");
        String encoding = change.replaceAll(".*encoding=\"([^\"]*)\".*", "$1");

        Run run = runXml(changeSet("        " + change + "\n"));

        assertEquals(List.of(), run.entries);
        List<String> lines = run.stderr.lines().toList();
        assertEquals(2, lines.size(), run.stderr);
        assertTrue(lines.get(0).endsWith(" of changeset 'from-a-file' (changelog.xml): unknown"
            + " encoding " + encoding), run.stderr);
    }

    @Test
    void statementOfASqlFileIsOnItsOwnLineNotOnThatOfTheCommentsAboveIt() throws Exception {
        Files.writeString(project.resolve("commented.sql"),
            "-- first\n\n  -- second\n\n\nCREATE INDEX i ON countries (code);\n"
            + "-- about the next\nCREATE INDEX j ON countries (name);\n-- the end\n");

        LiquibaseBridge.SqlFileEntry entry =
            onlyEntryInAFile(runXml(changeSet("        <sqlFile path=\"commented.sql\"/>\n")));

        assertEquals(6, lineOf(entry, "CREATE INDEX i"));
        assertEquals(8, lineOf(entry, "CREATE INDEX j"));
        assertFalse(entry.sql.contains("--"), entry.sql);
    }

    @Test
    void sqlFileWithoutAnyStatementHasNoEntry() throws Exception {
        Files.writeString(project.resolve("empty.sql"), "-- nothing yet\n");

        Run run = runXml(changeSet("        <sqlFile path=\"empty.sql\"/>\n"));

        assertEquals(List.of(), run.entries);
        assertEquals("", run.stderr);
    }

    @ParameterizedTest
    @ValueSource(strings = {
        "/* nothing yet */\n",
        "\n/* comments */\n-- here;\n",
        "/* outer /* nested */ still a comment */\n",
    })
    void sqlFileOfCommentsAloneHasNoEntry(String comments) throws Exception {
        Files.writeString(project.resolve("comments.sql"), comments);

        Run run = runXml(changeSet("        <sqlFile path=\"comments.sql\"/>\n"));

        assertEquals(List.of(), run.entries);
        assertEquals("", run.stderr);
    }

    @Test
    void blockCommentThatIsNotClosedIsEmittedForTheLinterToReport() throws Exception {
        Files.writeString(project.resolve("comments.sql"), "/* not closed\nSELECT 1\n");

        Run run = runXml(changeSet("        <sqlFile path=\"comments.sql\"/>\n"));

        String sql = onlyEntryInAFile(run).sql;
        assertTrue(sql.contains("not closed\nSELECT 1"), sql);
    }

    @Test
    void statementAfterABlockCommentIsStillEmitted() throws Exception {
        Files.writeString(project.resolve("index.sql"),
            "/* the index */ CREATE INDEX i ON countries (code);\n/* done */\n");

        Run run = runXml(changeSet("        <sqlFile path=\"index.sql\"/>\n"));

        assertEquals("/* the index */ CREATE INDEX i ON countries (code);",
            onlyEntryInAFile(run).sql);
    }

    @Test
    void sqlFileReadTwiceIsEmittedTwice() throws Exception {
        Files.writeString(project.resolve("index.sql"), "CREATE INDEX i ON countries (code);\n");

        Run run = runXml(changeSet(
            "        <sqlFile path=\"index.sql\"/>\n        <sqlFile path=\"index.sql\"/>\n"));

        assertEquals(2, run.entries.size(), run.stderr);
        assertEquals("index.sql", inAFile(run.entries.get(0)).sql_file);
        assertEquals("index.sql", inAFile(run.entries.get(1)).sql_file);
    }

    @Test
    void sqlFileNamedThroughALinkInsideTheProjectIsNamedAsTheChangelogWritesIt()
            throws Exception {
        Files.writeString(project.resolve("real.sql"), "CREATE INDEX i ON countries (code);\n");
        Files.createSymbolicLink(project.resolve("linked.sql"), project.resolve("real.sql"));

        LiquibaseBridge.SqlFileEntry entry =
            onlyEntryInAFile(runXml(changeSet("        <sqlFile path=\"linked.sql\"/>\n")));

        assertEquals("linked.sql", entry.sql_file);
    }

    @Test
    void jsonOfAnEntryInAFileHasTheTwoKeysAndThatOfAnyOtherEntryDoesNot() throws Exception {
        Files.writeString(project.resolve("index.sql"), "CREATE INDEX i ON countries (code);\n");
        Path changelog = xml(
            "    <changeSet id=\"inline\" author=\"alice\"><sql>SELECT 1</sql></changeSet>\n"
            + changeSet("        <sqlFile path=\"index.sql\"/>\n"));

        Run withoutSearchPaths = run(() -> LiquibaseBridge.processChangelog(changelog.toString()));
        Run withSearchPaths = run(() -> LiquibaseBridge.processChangelog(
            changelog.toString(), List.of(project.toString())));

        assertFalse(LiquibaseBridge.toJson(withoutSearchPaths.entries.subList(0, 1), false)
            .contains("sql_file"));
        assertFalse(LiquibaseBridge.toJson(withSearchPaths.entries.subList(0, 1), true)
            .contains("sql_file"));
        String inAFile = LiquibaseBridge.toJson(withoutSearchPaths.entries.subList(1, 2), false);
        assertTrue(inAFile.contains("\"sql_file\": \"index.sql\""), inAFile);
        assertFalse(inAFile.contains("sql_file_search_path"), inAFile);
        String inAFileOfASearchPath =
            LiquibaseBridge.toJson(withSearchPaths.entries.subList(1, 2), true);
        assertTrue(inAFileOfASearchPath.contains(
            "\"sql_file_search_path\": \"" + project + "\""), inAFileOfASearchPath);
    }

    @Test
    void loadDataIsStillSkippedWithoutBeingRead() throws Exception {
        Files.writeString(project.resolve("countries.csv"), "code\nSE\n");

        Run run = runXml(changeSet(
            "        <loadData tableName=\"countries\" file=\"countries.csv\"/>\n"));

        assertEquals(List.of(), run.entries);
        assertTrue(run.stderr.contains("the bridge does not read the file countries.csv,"
            + " so the SQL of the change is not known"), run.stderr);
    }
}
