package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeAll;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * A change whose SQL Liquibase cannot generate in the bridge is left out
 * alone: the other changes of its changeset are emitted, on their lines.
 */
class SkippedChangeTest {

    private static final String XML_HEADER =
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
        + "<databaseChangeLog xmlns=\"http://www.liquibase.org/xml/ns/dbchangelog\"\n"
        + "    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n"
        + "    xsi:schemaLocation=\"http://www.liquibase.org/xml/ns/dbchangelog\n"
        + "    http://www.liquibase.org/xml/ns/dbchangelog/dbchangelog-4.20.xsd\">\n";

    private static List<LiquibaseBridge.ChangesetEntry> fixtureEntries;
    private static String fixtureStderr;

    private static final class Run {
        final List<LiquibaseBridge.ChangesetEntry> entries;
        final String stderr;

        Run(List<LiquibaseBridge.ChangesetEntry> entries, String stderr) {
            this.entries = entries;
            this.stderr = stderr;
        }
    }

    private static Run run(Path changelog) throws Exception {
        PrintStream originalErr = System.err;
        ByteArrayOutputStream captured = new ByteArrayOutputStream();
        System.setErr(new PrintStream(captured));
        try {
            List<LiquibaseBridge.ChangesetEntry> entries =
                LiquibaseBridge.processChangelog(changelog.toString());
            return new Run(entries, captured.toString());
        } finally {
            System.setErr(originalErr);
        }
    }

    private static Run runXml(Path directory, String changeSets) throws Exception {
        Path changelog = directory.resolve("changelog.xml");
        Files.writeString(changelog, XML_HEADER + changeSets + "</databaseChangeLog>\n");
        return run(changelog);
    }

    @BeforeAll
    static void loadFixture() throws Exception {
        // Maven CWD is bridge/, so parent is the project root
        Path master = Paths.get("").toAbsolutePath().getParent()
            .resolve("tests/fixtures/repos/liquibase-skipped-change/changelog/master.yaml");
        Run fixture = run(master);
        fixtureEntries = fixture.entries;
        fixtureStderr = fixture.stderr;
    }

    private static LiquibaseBridge.ChangesetEntry entry(
            List<LiquibaseBridge.ChangesetEntry> entries, String changesetId) {
        return entries.stream()
            .filter(e -> changesetId.equals(e.changeset_id))
            .findFirst()
            .orElseThrow(() -> new AssertionError("No entry for changeset " + changesetId));
    }

    private static int fixtureLineOf(String changesetId, String statementStart) {
        return fileLineOf(entry(fixtureEntries, changesetId), statementStart);
    }

    private static List<String> linesNaming(String stderr, String text) {
        return stderr.lines().filter(line -> line.contains(text)).toList();
    }

    private static final String CREATE_TABLE_THEN_LOAD_DATA =
        "    <changeSet id=\"create-and-load\" author=\"alice\">\n"
        + "        <createTable tableName=\"countries\">\n"
        + "            <column name=\"code\" type=\"varchar(2)\"/>\n"
        + "        </createTable>\n"
        + "        <loadData tableName=\"countries\" file=\"countries.csv\"%s>\n"
        + "            <column name=\"code\" type=\"STRING\"/>\n"
        + "        </loadData>\n"
        + "    </changeSet>\n";

    private static void assertOnlyTheTableIsCreated(Run run) {
        assertEquals(1, run.entries.size(), run.stderr);
        assertEquals("CREATE TABLE countries (code VARCHAR(2));", run.entries.get(0).sql);
    }

    @Test
    void createTableBesideALoadDataWhoseCsvFileExistsIsEmitted(@TempDir Path directory)
            throws Exception {
        Files.writeString(directory.resolve("countries.csv"), "code\nSE\n");

        assertOnlyTheTableIsCreated(
            runXml(directory, String.format(CREATE_TABLE_THEN_LOAD_DATA, "")));
    }

    @Test
    void createTableBesideALoadDataWhoseCsvFileIsMissingIsEmitted(@TempDir Path directory)
            throws Exception {
        assertOnlyTheTableIsCreated(
            runXml(directory, String.format(CREATE_TABLE_THEN_LOAD_DATA, "")));
    }

    @Test
    void createTableBesideALoadDataRelativeToTheChangelogFileIsEmitted(@TempDir Path directory)
            throws Exception {
        Files.writeString(directory.resolve("countries.csv"), "code\nSE\n");

        assertOnlyTheTableIsCreated(runXml(directory,
            String.format(CREATE_TABLE_THEN_LOAD_DATA, " relativeToChangelogFile=\"true\"")));
    }

    @Test
    void createTableBesideALoadUpdateDataIsEmitted(@TempDir Path directory) throws Exception {
        Files.writeString(directory.resolve("countries.csv"), "code\nSE\n");

        Run run = runXml(directory,
            "    <changeSet id=\"create-and-upsert\" author=\"alice\">\n"
            + "        <createTable tableName=\"countries\">\n"
            + "            <column name=\"code\" type=\"varchar(2)\"/>\n"
            + "        </createTable>\n"
            + "        <loadUpdateData tableName=\"countries\" file=\"countries.csv\""
            + " primaryKey=\"code\"/>\n"
            + "    </changeSet>\n");

        assertOnlyTheTableIsCreated(run);
        assertEquals(1,
            linesNaming(run.stderr,
                "Skipped change 'loadUpdateData' of changeset 'create-and-upsert'").size(),
            run.stderr);
    }

    @Test
    void createTableBesideAStopIsEmitted(@TempDir Path directory) throws Exception {
        Run run = runXml(directory,
            "    <changeSet id=\"create-and-stop\" author=\"alice\">\n"
            + "        <createTable tableName=\"countries\">\n"
            + "            <column name=\"code\" type=\"varchar(2)\"/>\n"
            + "        </createTable>\n"
            + "        <stop>halt here</stop>\n"
            + "    </changeSet>\n");

        assertOnlyTheTableIsCreated(run);
        assertEquals(1,
            linesNaming(run.stderr, "Skipped change 'stop' of changeset 'create-and-stop'").size(),
            run.stderr);
    }

    @Test
    void skippedChangeIsNamedWithItsChangesetAndFileOnOneWarningLine() {
        List<String> lines = linesNaming(fixtureStderr, "'create-and-load-countries'");

        assertEquals(
            List.of("Warning: Skipped change 'loadData' of changeset 'create-and-load-countries'"
                + " (000-countries.xml): the bridge does not read the file data/countries.csv,"
                + " so the SQL of the change is not known"),
            lines, fixtureStderr);
    }

    @Test
    void sqlFileThatDoesNotExistIsSkippedWithLiquibasesReasonAndTheOneThatExistsIsEmitted(
            @TempDir Path directory) throws Exception {
        Files.writeString(directory.resolve("here.sql"), "CREATE INDEX i ON countries (code);\n");

        Run run = runXml(directory,
            "    <changeSet id=\"create-and-run-files\" author=\"alice\">\n"
            + "        <createTable tableName=\"countries\">\n"
            + "            <column name=\"code\" type=\"varchar(2)\"/>\n"
            + "        </createTable>\n"
            + "        <sqlFile path=\"here.sql\"/>\n"
            + "        <sqlFile path=\"not-here.sql\"/>\n"
            + "    </changeSet>\n");

        assertEquals(
            List.of("CREATE TABLE countries (code VARCHAR(2));",
                "CREATE INDEX i ON countries (code);"),
            run.entries.stream().map(entry -> entry.sql).toList());
        List<String> lines = run.stderr.lines().toList();
        assertEquals(2, lines.size(), run.stderr);
        assertEquals(
            "Warning: Skipped change 'sqlFile' of changeset 'create-and-run-files'"
                + " (changelog.xml): file not found: not-here.sql, a path under the search path",
            lines.get(0));
        assertEquals(
            "Warning: 1 change(s) were skipped; their SQL is neither linted nor replayed."
                + " The other changes of their changesets are read as usual",
            lines.get(1));
    }

    @Test
    void createViewAndCreateProcedureWhoseFileDoesNotExistAreSkippedAndTheOthersAreEmitted(
            @TempDir Path directory) throws Exception {
        Files.writeString(directory.resolve("view.sql"), "SELECT code FROM countries\n");

        Run run = runXml(directory,
            "    <changeSet id=\"views-and-functions\" author=\"alice\">\n"
            + "        <createView viewName=\"from_file\" path=\"view.sql\"/>\n"
            + "        <createProcedure path=\"function.sql\"/>\n"
            + "        <createView viewName=\"no_file\" path=\"no-view.sql\"/>\n"
            + "        <createView viewName=\"inline\">SELECT code FROM countries</createView>\n"
            + "    </changeSet>\n");

        assertEquals(
            List.of("CREATE VIEW from_file AS SELECT code FROM countries;",
                "CREATE VIEW inline AS SELECT code FROM countries;"),
            run.entries.stream().map(entry -> entry.sql.strip()).toList());
        assertEquals(1, linesNaming(run.stderr, "Skipped change 'createView' of changeset"
            + " 'views-and-functions' (changelog.xml): file not found: no-view.sql,").size(),
            run.stderr);
        assertEquals(1, linesNaming(run.stderr, "Skipped change 'createProcedure' of changeset"
            + " 'views-and-functions' (changelog.xml): file not found: function.sql,").size(),
            run.stderr);
        assertEquals(1, linesNaming(run.stderr, "2 change(s) were skipped").size(), run.stderr);
    }

    @Test
    void reasonThatLiquibaseWritesOnSeveralLinesIsPrintedOnOne(@TempDir Path directory)
            throws Exception {
        Run run = runXml(directory,
            "    <changeSet id=\"create-and-stop\" author=\"alice\">\n"
            + "        <createTable tableName=\"countries\">\n"
            + "            <column name=\"code\" type=\"varchar(2)\"/>\n"
            + "        </createTable>\n"
            + "        <stop>halt\n            on two lines</stop>\n"
            + "    </changeSet>\n");

        assertOnlyTheTableIsCreated(run);
        assertEquals(
            "Warning: Skipped change 'stop' of changeset 'create-and-stop' (changelog.xml):"
                + " halt on two lines",
            run.stderr.lines().findFirst().orElse(""));
        assertEquals(2, run.stderr.lines().count(), run.stderr);
    }

    @Test
    void changesAndChangesetsAfterAStopAreEmitted(@TempDir Path directory) throws Exception {
        Run run = runXml(directory,
            "    <changeSet id=\"stop-then-create\" author=\"alice\">\n"
            + "        <stop>halt</stop>\n"
            + "        <createTable tableName=\"countries\">\n"
            + "            <column name=\"code\" type=\"varchar(2)\"/>\n"
            + "        </createTable>\n"
            + "    </changeSet>\n"
            + "    <changeSet id=\"index\" author=\"alice\">\n"
            + "        <createIndex tableName=\"countries\" indexName=\"countries_code_idx\">\n"
            + "            <column name=\"code\"/>\n"
            + "        </createIndex>\n"
            + "    </changeSet>\n");

        assertEquals(
            List.of("CREATE TABLE countries (code VARCHAR(2));",
                "CREATE INDEX countries_code_idx ON countries(code);"),
            run.entries.stream().map(entry -> entry.sql).toList());
    }

    @Test
    void changeWithoutSqlBesideASkippedChangeGetsNoWarningAndIsNotCounted(@TempDir Path directory)
            throws Exception {
        Run run = runXml(directory,
            "    <changeSet id=\"create-announce-load\" author=\"alice\">\n"
            + "        <createTable tableName=\"countries\">\n"
            + "            <column name=\"code\" type=\"varchar(2)\"/>\n"
            + "        </createTable>\n"
            + "        <output target=\"STDERR\">countries-are-here</output>\n"
            + "        <empty/>\n"
            + "        <loadData tableName=\"countries\" file=\"countries.csv\"/>\n"
            + "    </changeSet>\n");

        assertOnlyTheTableIsCreated(run);
        List<String> lines = run.stderr.lines().toList();
        assertEquals(2, lines.size(), run.stderr);
        assertTrue(lines.get(0).startsWith("Warning: Skipped change 'loadData'"), run.stderr);
        assertTrue(lines.get(1).startsWith("Warning: 1 change(s) were skipped"), run.stderr);
    }

    private static final String YAML_CREATE_SKIP_SKIP_INDEX_SKIP =
        "databaseChangeLog:\n"
        + "  - changeSet:\n"
        + "      id: load-twice-in-a-row-and-last\n"
        + "      author: alice\n"
        + "      changes:\n"
        + "        - createTable:\n"
        + "            tableName: countries\n"
        + "            columns:\n"
        + "              - column:\n"
        + "                  name: code\n"
        + "                  type: varchar(2)\n"
        + "        - loadData:\n"
        + "            tableName: countries\n"
        + "            file: countries.csv\n"
        + "        - sqlFile:\n"
        + "            path: more.sql\n"
        + "        - createIndex:\n"
        + "            indexName: countries_code_idx\n"
        + "            tableName: countries\n"
        + "            columns:\n"
        + "              - column:\n"
        + "                  name: code\n"
        + "        - loadUpdateData:\n"
        + "            tableName: countries\n"
        + "            file: countries.csv\n"
        + "            primaryKey: code\n";

    private static final String JSON_CREATE_SKIP_SKIP_INDEX_SKIP =
        "{\n"
        + "  \"databaseChangeLog\": [\n"
        + "    {\n"
        + "      \"changeSet\": {\n"
        + "        \"id\": \"load-twice-in-a-row-and-last\",\n"
        + "        \"author\": \"alice\",\n"
        + "        \"changes\": [\n"
        + "          {\n"
        + "            \"createTable\": {\n"
        + "              \"tableName\": \"countries\",\n"
        + "              \"columns\": [{ \"column\": { \"name\": \"code\", \"type\": \"varchar(2)\" } }]\n"
        + "            }\n"
        + "          },\n"
        + "          { \"loadData\": { \"tableName\": \"countries\", \"file\": \"countries.csv\" } },\n"
        + "          { \"sqlFile\": { \"path\": \"more.sql\" } },\n"
        + "          {\n"
        + "            \"createIndex\": {\n"
        + "              \"indexName\": \"countries_code_idx\",\n"
        + "              \"tableName\": \"countries\",\n"
        + "              \"columns\": [{ \"column\": { \"name\": \"code\" } }]\n"
        + "            }\n"
        + "          },\n"
        + "          {\n"
        + "            \"loadUpdateData\": {\n"
        + "              \"tableName\": \"countries\",\n"
        + "              \"file\": \"countries.csv\",\n"
        + "              \"primaryKey\": \"code\"\n"
        + "            }\n"
        + "          }\n"
        + "        ]\n"
        + "      }\n"
        + "    }\n"
        + "  ]\n"
        + "}\n";

    private static int fileLineOf(LiquibaseBridge.ChangesetEntry entry, String statementStart) {
        int at = entry.sql.indexOf(statementStart);
        assertTrue(at >= 0, "'" + statementStart + "' is not in the sql: " + entry.sql);
        int newlinesBefore = (int) entry.sql.substring(0, at).chars().filter(c -> c == '\n').count();
        return entry.xml_line + newlinesBefore;
    }

    @Test
    void yamlStatementsAroundTwoSkippedChangesInARowAndASkippedLastChangeAreOnTheirLines(
            @TempDir Path directory) throws Exception {
        Path changelog = directory.resolve("changelog.yaml");
        Files.writeString(changelog, YAML_CREATE_SKIP_SKIP_INDEX_SKIP);

        Run run = run(changelog);

        assertEquals(1, run.entries.size(), run.stderr);
        LiquibaseBridge.ChangesetEntry entry = run.entries.get(0);
        assertEquals(2, entry.xml_line);
        assertEquals(6, fileLineOf(entry, "CREATE TABLE countries"));
        assertEquals(17, fileLineOf(entry, "CREATE INDEX countries_code_idx"));
        assertEquals(2, entry.sql.strip().lines().filter(line -> !line.isBlank()).count());
        assertEquals(1, linesNaming(run.stderr, "3 change(s) were skipped").size(), run.stderr);
    }

    @Test
    void jsonStatementsAroundTwoSkippedChangesInARowAndASkippedLastChangeAreOnTheirLines(
            @TempDir Path directory) throws Exception {
        Path changelog = directory.resolve("changelog.json");
        Files.writeString(changelog, JSON_CREATE_SKIP_SKIP_INDEX_SKIP);

        Run run = run(changelog);

        assertEquals(1, run.entries.size(), run.stderr);
        LiquibaseBridge.ChangesetEntry entry = run.entries.get(0);
        assertEquals(4, entry.xml_line);
        assertEquals(9, fileLineOf(entry, "CREATE TABLE countries"));
        assertEquals(17, fileLineOf(entry, "CREATE INDEX countries_code_idx"));
        assertEquals(2, entry.sql.strip().lines().filter(line -> !line.isBlank()).count());
        assertEquals(1, linesNaming(run.stderr, "3 change(s) were skipped").size(), run.stderr);
    }

    @Test
    void skippedChangesAreCountedOnALastWarningLine() {
        List<String> lines = fixtureStderr.lines().toList();

        assertEquals(7, lines.size(), fixtureStderr);
        assertEquals(
            "Warning: 6 change(s) were skipped; their SQL is neither linted nor replayed."
                + " The other changes of their changesets are read as usual",
            lines.get(6), fixtureStderr);
        assertFalse(fixtureStderr.contains("changeset(s) skipped"), fixtureStderr);
    }

    @Test
    void changesetWhoseOnlyChangeIsSkippedHasNoEntry() {
        assertTrue(
            fixtureEntries.stream().noneMatch(e -> "load-more-countries".equals(e.changeset_id)));
        assertEquals(1,
            linesNaming(fixtureStderr,
                "Skipped change 'loadData' of changeset 'load-more-countries'").size(),
            fixtureStderr);
    }

    @Test
    void skippedChangeContributesNoStatement() {
        for (LiquibaseBridge.ChangesetEntry entry : fixtureEntries) {
            assertFalse(entry.sql.contains("INSERT"), entry.sql);
        }
    }

    @Test
    void xmlStatementsAroundASkippedChangeFollowTheChangesetLineOneAfterTheOther() {
        assertEquals(7, entry(fixtureEntries, "create-and-load-countries").xml_line);
        assertEquals(7, fixtureLineOf("create-and-load-countries", "CREATE TABLE countries"));
        assertEquals(8,
            fixtureLineOf("create-and-load-countries", "CREATE INDEX countries_name_idx"));
    }

    @Test
    void xmlStatementAfterASkippedChangeIsOnTheLineAfterTheStatementBeforeIt() {
        assertEquals(7, entry(fixtureEntries, "index-reload-and-index-regions").xml_line);
        assertEquals(7,
            fixtureLineOf("index-reload-and-index-regions", "CREATE INDEX regions_name_idx"));
        assertEquals(8,
            fixtureLineOf("index-reload-and-index-regions", "CREATE INDEX regions_name_code_idx"));
    }

    @Test
    void yamlStatementsAroundASkippedChangeAreOnTheLinesOfTheirChanges() {
        assertEquals(2, entry(fixtureEntries, "create-and-load-regions").xml_line);
        assertEquals(6, fixtureLineOf("create-and-load-regions", "CREATE TABLE regions"));
        assertEquals(34,
            fixtureLineOf("create-and-load-regions", "CREATE INDEX regions_country_idx"));
    }

    @Test
    void yamlStatementAfterASkippedFirstChangeIsOnTheLineOfItsChange() {
        assertEquals(41, entry(fixtureEntries, "reload-and-index-countries").xml_line);
        assertEquals(49,
            fixtureLineOf("reload-and-index-countries", "CREATE INDEX countries_code_name_idx"));
    }

    @Test
    void jsonStatementsAroundASkippedChangeAreOnTheLinesOfTheirChanges() {
        assertEquals(4, entry(fixtureEntries, "index-load-and-index-countries").xml_line);
        assertEquals(9,
            fixtureLineOf("index-load-and-index-countries", "CREATE INDEX countries_name_code_idx"));
        assertEquals(26,
            fixtureLineOf("index-load-and-index-countries",
                "CREATE INDEX countries_lower_name_idx"));
    }
}
