package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeAll;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * The line of the changelog file that each statement of an entry stands on:
 * line N of an entry's sql is line xml_line + N - 1 of its file.
 */
class ChangelogLineNumbersTest {

    private static List<LiquibaseBridge.ChangesetEntry> fixtureEntries;

    @BeforeAll
    static void loadFixture() throws Exception {
        // Maven CWD is bridge/, so parent is the project root
        Path master = Paths.get("").toAbsolutePath().getParent()
            .resolve("tests/fixtures/repos/liquibase-line-numbers/changelog/master.yaml");
        fixtureEntries = LiquibaseBridge.processChangelog(master.toString());
    }

    private static LiquibaseBridge.ChangesetEntry entry(
            List<LiquibaseBridge.ChangesetEntry> entries, String changesetId) {
        return entries.stream()
            .filter(e -> changesetId.equals(e.changeset_id))
            .findFirst()
            .orElseThrow(() -> new AssertionError("No entry for changeset " + changesetId));
    }

    private static int fileLineOf(LiquibaseBridge.ChangesetEntry entry, String statementStart) {
        int at = entry.sql.indexOf(statementStart);
        assertTrue(at >= 0, "'" + statementStart + "' is not in the sql: " + entry.sql);
        int newlinesBefore = (int) entry.sql.substring(0, at).chars().filter(c -> c == '\n').count();
        return entry.xml_line + newlinesBefore;
    }

    private static int fixtureLineOf(String changesetId, String statementStart) {
        return fileLineOf(entry(fixtureEntries, changesetId), statementStart);
    }

    private static List<LiquibaseBridge.ChangesetEntry> entriesOf(
            Path directory, String fileName, String content) throws Exception {
        Path changelog = directory.resolve(fileName);
        Files.writeString(changelog, content);
        return LiquibaseBridge.processChangelog(changelog.toString());
    }

    @Test
    void formattedSqlChangesetIsOnItsChangesetLine() {
        assertEquals(3, entry(fixtureEntries, "create-accounts").xml_line);
        assertEquals(11, entry(fixtureEntries, "index-accounts-name").xml_line);
        assertEquals(23, entry(fixtureEntries, "create-touch-function").xml_line);
        assertEquals(33, entry(fixtureEntries, "reindex-with-a-delimiter").xml_line);
        assertEquals(40, entry(fixtureEntries, "two-statements-on-one-line").xml_line);
    }

    @Test
    void formattedSqlStatementAfterACommentLineIsOnItsOwnLine() {
        assertEquals(5, fixtureLineOf("create-accounts", "CREATE TABLE accounts"));
    }

    @Test
    void formattedSqlStatementsAfterPreconditionsCommentsAndBlankLinesAreOnTheirOwnLines() {
        assertEquals(16, fixtureLineOf("index-accounts-name", "CREATE INDEX accounts_name_idx"));
        assertEquals(18,
            fixtureLineOf("index-accounts-name", "CREATE INDEX accounts_name_lower_idx"));
    }

    @Test
    void formattedSqlChangesetThatIsNotSplitKeepsTheLinesOfItsStatements() {
        assertEquals(24, fixtureLineOf("create-touch-function", "CREATE FUNCTION touch()"));
        assertEquals(31,
            fixtureLineOf("create-touch-function", "CREATE INDEX accounts_id_name_idx"));
    }

    @Test
    void formattedSqlStatementsSplitAtACustomDelimiterAreOnTheirOwnLines() {
        assertEquals(34,
            fixtureLineOf("reindex-with-a-delimiter", "DROP INDEX accounts_id_name_idx"));
        assertEquals(36,
            fixtureLineOf("reindex-with-a-delimiter", "CREATE INDEX accounts_name_id_idx"));
    }

    @Test
    void formattedSqlStatementsWrittenOnOneLineAreBothOnThatLine() {
        assertEquals(41,
            fixtureLineOf("two-statements-on-one-line", "DROP INDEX accounts_name_id_idx"));
        assertEquals(41,
            fixtureLineOf("two-statements-on-one-line", "CREATE INDEX accounts_id_idx"));
    }

    @Test
    void yamlChangesetIsOnItsChangeSetLine() {
        assertEquals(2, entry(fixtureEntries, "create-orders").xml_line);
        assertEquals(19, entry(fixtureEntries, "index-and-constrain-orders").xml_line);
    }

    @Test
    void yamlStatementIsOnTheLineOfTheChangeThatGeneratesIt() {
        assertEquals(6, fixtureLineOf("create-orders", "CREATE TABLE orders"));
        assertEquals(23,
            fixtureLineOf("index-and-constrain-orders", "CREATE INDEX orders_account_idx"));
        assertEquals(29,
            fixtureLineOf("index-and-constrain-orders", "ALTER TABLE orders ADD CONSTRAINT"));
    }

    @Test
    void yamlSqlChangeWrittenAsABlockHasEachStatementOnItsOwnLine() {
        assertEquals(37,
            fixtureLineOf("index-and-constrain-orders", "CREATE INDEX orders_id_account_idx"));
        assertEquals(38,
            fixtureLineOf("index-and-constrain-orders", "DROP INDEX orders_id_account_idx"));
    }

    @Test
    void jsonChangesetIsOnItsChangeSetLine() {
        assertEquals(4, entry(fixtureEntries, "create-shipments").xml_line);
        assertEquals(27, entry(fixtureEntries, "index-shipments-order").xml_line);
    }

    @Test
    void jsonStatementIsOnTheLineOfTheChangeThatGeneratesIt() {
        assertEquals(9, fixtureLineOf("create-shipments", "CREATE TABLE shipments"));
        assertEquals(32, fixtureLineOf("index-shipments-order", "ALTER TABLE shipments"));
        assertEquals(38,
            fixtureLineOf("index-shipments-order", "CREATE INDEX shipments_order_idx"));
    }

    @Test
    void yamlChangeThatGeneratesSeveralStatementsHasAllOfThemOnItsLine(@TempDir Path directory)
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "changes.yaml", """
            databaseChangeLog:
              - changeSet:
                  id: tighten-notes
                  author: dev
                  changes:
                    - addNotNullConstraint:
                        tableName: notes
                        columnName: body
                        defaultNullValue: none
                    - dropColumn:
                        tableName: notes
                        columnName: draft
            """);

        LiquibaseBridge.ChangesetEntry tighten = entry(entries, "tighten-notes");
        assertEquals(6, fileLineOf(tighten, "UPDATE notes"));
        assertEquals(6, fileLineOf(tighten, "ALTER TABLE notes ALTER COLUMN"));
        assertEquals(10, fileLineOf(tighten, "ALTER TABLE notes DROP COLUMN"));
    }

    @Test
    void formattedSqlStatementWrittenWithAPropertyIsOnItsOwnLine(@TempDir Path directory)
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql", """
            --liquibase formatted sql
            --property name:notes_table value:notes

            --changeset dev:create-notes
            CREATE TABLE ${notes_table} (id bigint PRIMARY KEY);

            CREATE INDEX notes_idx ON ${notes_table} (id);
            """);

        LiquibaseBridge.ChangesetEntry notes = entry(entries, "create-notes");
        assertEquals(4, notes.xml_line);
        assertEquals(5, fileLineOf(notes, "CREATE TABLE notes"));
        assertEquals(7, fileLineOf(notes, "CREATE INDEX notes_idx ON notes"));
    }

    @Test
    void formattedSqlStatementWithACommentInsideItIsOnItsOwnLine(@TempDir Path directory)
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql", """
            --liquibase formatted sql

            --changeset dev:create-notes
            -- CREATE INDEX notes_idx ON notes (id); is added below
            CREATE TABLE notes ( -- one row per note
                -- the key
                id bigint PRIMARY KEY
            );
            /* looked up by id */
            CREATE INDEX notes_idx ON notes (id);
            """);

        LiquibaseBridge.ChangesetEntry notes = entry(entries, "create-notes");
        assertEquals(5, fileLineOf(notes, "CREATE TABLE notes"));
        assertEquals(10, fileLineOf(notes, "CREATE INDEX notes_idx"));
    }

    @Test
    void formattedSqlChangesetsWithTheSameStatementAreEachOnTheirOwnLines(@TempDir Path directory)
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql", """
            --liquibase formatted sql

            --changeset dev:analyze-1 runInTransaction:false
            ANALYZE notes;
            ANALYZE notes;

            --changeset "dev two":"analyze 2"
            ANALYZE notes;
            """);

        LiquibaseBridge.ChangesetEntry first = entry(entries, "analyze-1");
        assertEquals("\nANALYZE notes;\nANALYZE notes;", first.sql);
        LiquibaseBridge.ChangesetEntry second = entry(entries, "analyze 2");
        assertEquals(7, second.xml_line);
        assertEquals(8, fileLineOf(second, "ANALYZE notes"));
    }

    @Test
    void formattedSqlStatementAfterABlockCommentAndWithOneInsideItIsOnItsOwnLine(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql", """
            --liquibase formatted sql

            --changeset dev:index-notes
            /* looked up
               by id */
            CREATE /* not unique */ INDEX notes_idx ON notes (id);
            """);

        assertEquals(6, fileLineOf(entry(entries, "index-notes"), "INDEX notes_idx"));
    }

    @Test
    void formattedSqlFileWithWindowsLineEndingsHasEachStatementOnItsOwnLine(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql",
            "--liquibase formatted sql\r\n\r\n--changeset dev:create-notes\r\n"
                + "CREATE TABLE notes (\r\n    id bigint\r\n);\r\n\r\n"
                + "CREATE INDEX notes_idx ON notes (id);\r\n");

        LiquibaseBridge.ChangesetEntry notes = entry(entries, "create-notes");
        assertEquals(3, notes.xml_line);
        assertEquals(4, fileLineOf(notes, "CREATE TABLE notes"));
        assertEquals(8, fileLineOf(notes, "CREATE INDEX notes_idx"));
    }

    @Test
    void yamlSqlChangeWrittenOnOneLineOrFoldedHasEachStatementOnTheLineItStartsOn(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "changes.yaml", """
            databaseChangeLog:
              - changeSet:
                  id: create-notes
                  author: dev
                  changes:
                    - sql: CREATE TABLE notes (id bigint); CREATE INDEX notes_idx ON notes (id);
                    - sql:
                        sql: >
                          CREATE INDEX notes_id_idx
                          ON notes (id);
                    - dropIndex:
                        indexName: notes_idx
            """);

        LiquibaseBridge.ChangesetEntry notes = entry(entries, "create-notes");
        assertEquals(6, fileLineOf(notes, "CREATE TABLE notes"));
        assertEquals(6, fileLineOf(notes, "CREATE INDEX notes_idx"));
        assertEquals(9, fileLineOf(notes, "CREATE INDEX notes_id_idx"));
        assertEquals(11, fileLineOf(notes, "DROP INDEX"));
    }

    @Test
    void yamlChangesetWhoseIdIsANumberAndWhoseAuthorIsAPropertyIsOnItsChangeSetLine(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "changes.yaml", """
            databaseChangeLog:
              - property:
                  name: team
                  value: dev
              - changeSet:
                  id: 1
                  author: ${team}
                  changes:
                    - dropTable:
                        tableName: notes
            """);

        LiquibaseBridge.ChangesetEntry drop = entry(entries, "1");
        assertEquals(5, drop.xml_line);
        assertEquals(9, fileLineOf(drop, "DROP TABLE notes"));
    }

    @Test
    void yamlChangeWrittenDirectlyUnderItsChangeSetIsOnTheChangeSetLine(@TempDir Path directory)
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "changes.yaml", """
            databaseChangeLog:
              - changeSet:
                  id: drop-notes
                  author: dev
                  dropTable:
                    tableName: notes
            """);

        LiquibaseBridge.ChangesetEntry drop = entry(entries, "drop-notes");
        assertEquals(2, drop.xml_line);
        assertEquals(2, fileLineOf(drop, "DROP TABLE notes"));
    }

    @Test
    void yamlChangeThatGeneratesSqlOfSeveralLinesIsFollowedByTheNextChangeOnItsOwnLine(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "changes.yaml", """
            databaseChangeLog:
              - changeSet:
                  id: view-notes
                  author: dev
                  changes:
                    - createView:
                        viewName: note_ids
                        selectQuery: |
                          SELECT id
                          FROM notes
                    - dropTable:
                        tableName: drafts
            """);

        LiquibaseBridge.ChangesetEntry view = entry(entries, "view-notes");
        assertEquals(6, fileLineOf(view, "CREATE VIEW note_ids"));
        assertEquals(11, fileLineOf(view, "DROP TABLE drafts"));
    }

    @Test
    void yamlChangesetWhoseIdOrAuthorYamlReadsAsANumberABooleanOrADateIsOnItsChangeSetLine(
            @TempDir Path directory) throws Exception {
        StringBuilder changelog = new StringBuilder("databaseChangeLog:\n");
        List<String> ids = List.of("002", "1.10", "1_000", "0x10", "yes", "2024-01-15");
        for (String id : ids) {
            changelog.append("  - changeSet:\n")
                .append("      id: ").append(id).append("\n")
                .append("      author: 42\n")
                .append("      changes:\n")
                .append("        - dropTable:\n")
                .append("            tableName: notes_").append(ids.indexOf(id)).append("\n");
        }

        List<LiquibaseBridge.ChangesetEntry> entries =
            entriesOf(directory, "changes.yaml", changelog.toString());

        assertEquals(ids.size(), entries.size());
        for (int i = 0; i < entries.size(); i++) {
            assertEquals(2 + 6 * i, entries.get(i).xml_line, "id " + ids.get(i));
            assertEquals(6 + 6 * i, fileLineOf(entries.get(i), "DROP TABLE"), "id " + ids.get(i));
        }
    }

    @Test
    void formattedSqlStatementBelowACopyOfItInABlockCommentIsOnItsOwnLine(@TempDir Path directory)
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql", """
            --liquibase formatted sql

            --changeset dev:index-notes
            /* was:
            CREATE INDEX notes_idx ON notes (id);
            until the table grew */

            CREATE INDEX notes_idx ON notes (id);
            """);

        assertEquals(8, fileLineOf(entry(entries, "index-notes"), "CREATE INDEX notes_idx"));
    }

    @Test
    void yamlSqlStatementBelowACopyOfItInABlockCommentIsOnItsOwnLine(@TempDir Path directory)
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "changes.yaml", """
            databaseChangeLog:
              - changeSet:
                  id: index-notes
                  author: dev
                  changes:
                    - sql:
                        stripComments: true
                        sql: |
                          /* was:
                          CREATE INDEX notes_idx ON notes (id);
                          */
                          CREATE INDEX notes_idx ON notes (id);
            """);

        assertEquals(12, fileLineOf(entry(entries, "index-notes"), "CREATE INDEX notes_idx"));
    }

    @Test
    void formattedSqlStatementWithACommentInItsFirstLineDoesNotTakeTheLineOfALaterOne(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql", """
            --liquibase formatted sql

            --changeset dev:reindex-notes
            CREATE /* not unique */ INDEX notes_idx ON notes (id);
            DROP INDEX notes_idx;
            CREATE INDEX notes_idx ON notes (id);
            """);

        LiquibaseBridge.ChangesetEntry reindex = entry(entries, "reindex-notes");
        assertEquals("\nCREATE  INDEX notes_idx ON notes (id);\nDROP INDEX notes_idx;\n"
            + "CREATE INDEX notes_idx ON notes (id);", reindex.sql);
    }

    @Test
    void formattedSqlFileThatIsNotUtf8HasEachStatementOnItsOwnLine(@TempDir Path directory)
            throws Exception {
        Path changelog = directory.resolve("notes.sql");
        Files.write(changelog, ("--liquibase formatted sql\n\n--changeset dev:create-notes\n"
            + "-- caf\u00e9 orders\nCREATE TABLE notes (id bigint);\n")
            .getBytes(java.nio.charset.StandardCharsets.ISO_8859_1));

        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(changelog.toString());

        LiquibaseBridge.ChangesetEntry notes = entry(entries, "create-notes");
        assertEquals(3, notes.xml_line);
        assertEquals(5, fileLineOf(notes, "CREATE TABLE notes"));
    }

    @Test
    void formattedSqlChangesetThatIsNotFoundInItsFileHasEveryStatementOnLineOne(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql", """
            --liquibase formatted sql

            --changeset dev:create-notes logicalFilePath:recorded/elsewhere.sql
            CREATE TABLE notes (
                id bigint
            );
            CREATE INDEX notes_idx ON notes (id);
            """);

        LiquibaseBridge.ChangesetEntry notes = entry(entries, "create-notes");
        assertEquals(1, notes.xml_line);
        assertEquals("CREATE TABLE notes ( id bigint ); CREATE INDEX notes_idx ON notes (id);",
            notes.sql);
    }

    @Test
    void formattedSqlChangesetsAreReportedUnderTheLogicalFilePathOfTheHeaderLineAndNotTheirFile(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql", """
            --liquibase formatted sql logicalFilePath:recorded/elsewhere.sql

            --changeset dev:create-notes
            CREATE TABLE notes (
                id bigint
            );
            """);

        LiquibaseBridge.ChangesetEntry notes = entry(entries, "create-notes");
        assertEquals("recorded/elsewhere.sql", notes.xml_file);
        assertEquals(1, notes.xml_line);
        assertEquals("CREATE TABLE notes ( id bigint );", notes.sql);
    }

    @Test
    void plainSqlFileIncludedInAChangelogKeepsTheLinesOfItsStatements(@TempDir Path directory)
            throws Exception {
        Files.writeString(directory.resolve("notes.sql"), """
            CREATE TABLE notes (id bigint);

            CREATE INDEX notes_idx
                ON notes (id);
            """);
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "master.yaml", """
            databaseChangeLog:
              - include:
                  file: notes.sql
                  relativeToChangelogFile: true
            """);

        LiquibaseBridge.ChangesetEntry notes = entry(entries, "raw");
        assertEquals(1, notes.xml_line);
        assertEquals(1, fileLineOf(notes, "CREATE TABLE notes"));
        assertEquals(3, fileLineOf(notes, "CREATE INDEX notes_idx"));
        assertEquals(4, fileLineOf(notes, "ON notes (id)"));
    }

    private static LiquibaseBridge.ChangesetEntry entryWithSql(
            List<LiquibaseBridge.ChangesetEntry> entries, String statementStart) {
        return entries.stream()
            .filter(e -> e.sql.contains(statementStart))
            .findFirst()
            .orElseThrow(() -> new AssertionError("No entry with " + statementStart));
    }

    @Test
    void yamlChangesetWrittenOncePerDatabaseIsOnTheLineOfTheOneForPostgres(@TempDir Path directory)
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "changes.yaml", """
            databaseChangeLog:
              - changeSet:
                  id: 5
                  author: dev
                  dbms: oracle
                  changes:
                    - dropTable:
                        tableName: notes_on_oracle
              - changeSet:
                  id: 5
                  author: dev
                  dbms: postgresql
                  changes:
                    - dropTable:
                        tableName: notes
            """);

        LiquibaseBridge.ChangesetEntry drop = entryWithSql(entries, "DROP TABLE notes");
        assertEquals(9, drop.xml_line);
        assertEquals(14, fileLineOf(drop, "DROP TABLE notes"));
    }

    @Test
    void yamlChangesetWrittenForEveryDatabaseButPostgresIsNotTakenForTheOneForPostgres(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "changes.yaml", """
            databaseChangeLog:
              - changeSet:
                  id: 5
                  author: dev
                  dbms: "!postgresql"
                  changes:
                    - dropTable:
                        tableName: notes_elsewhere
              - changeSet:
                  id: 5
                  author: dev
                  dbms: oracle, postgresql
                  changes:
                    - dropTable:
                        tableName: notes
            """);

        LiquibaseBridge.ChangesetEntry drop = entryWithSql(entries, "DROP TABLE notes");
        assertEquals(9, drop.xml_line);
        assertEquals(14, fileLineOf(drop, "DROP TABLE notes"));
    }

    @Test
    void formattedSqlChangesetWrittenOncePerDatabaseIsOnTheLineOfTheOneForPostgres(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "notes.sql", """
            --liquibase formatted sql

            --changeset dev:5 dbms:oracle
            DROP TABLE notes_on_oracle;

            --changeset dev:5 dbms:postgresql
            DROP TABLE notes;
            """);

        LiquibaseBridge.ChangesetEntry drop = entryWithSql(entries, "DROP TABLE notes;");
        assertEquals(6, drop.xml_line);
        assertEquals(7, fileLineOf(drop, "DROP TABLE notes;"));
    }

    @Test
    void yamlChangesetWhoseDbmsIsWrittenWithCapitalsAndSpacesIsOnItsChangeSetLine(
            @TempDir Path directory) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = entriesOf(directory, "changes.yaml", """
            databaseChangeLog:
              - changeSet:
                  id: drop-notes
                  author: dev
                  dbms: PostgreSQL
                  changes:
                    - dropTable:
                        tableName: notes
              - changeSet:
                  id: drop-drafts
                  author: dev
                  dbms: " Oracle ,  POSTGRESQL "
                  changes:
                    - dropTable:
                        tableName: drafts
            """);

        assertEquals(2, entry(entries, "drop-notes").xml_line);
        assertEquals(9, entry(entries, "drop-drafts").xml_line);
        assertEquals(14, fileLineOf(entry(entries, "drop-drafts"), "DROP TABLE drafts"));
    }
}
