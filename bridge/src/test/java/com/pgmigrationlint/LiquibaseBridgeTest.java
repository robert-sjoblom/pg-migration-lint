package com.pgmigrationlint;

import org.junit.jupiter.api.Test;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.net.URISyntaxException;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.List;
import java.util.Map;
import java.util.stream.Collectors;

import static org.junit.jupiter.api.Assertions.*;

class LiquibaseBridgeTest {

    private String fixturePath(String name) throws URISyntaxException {
        var url = getClass().getClassLoader().getResource("fixtures/" + name);
        assertNotNull(url, "Fixture not found: " + name);
        return Paths.get(url.toURI()).toString();
    }

    @Test
    void basicCreateTableProducesCorrectEntries() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("basic-create-table.xml"));

        assertEquals(1, entries.size());

        LiquibaseBridge.ChangesetEntry entry = entries.get(0);
        assertEquals("1", entry.changeset_id);
        assertEquals("testauthor", entry.author);
        assertTrue(entry.run_in_transaction);
        assertTrue(entry.sql.toUpperCase().contains("CREATE TABLE"),
            "Expected CREATE TABLE in SQL: " + entry.sql);
        assertTrue(entry.sql.toLowerCase().contains("widgets"),
            "Expected 'widgets' in SQL: " + entry.sql);
    }

    @Test
    void unsupportedChangesetIsSkippedOthersSucceed() throws Exception {
        PrintStream originalErr = System.err;
        ByteArrayOutputStream errCapture = new ByteArrayOutputStream();
        System.setErr(new PrintStream(errCapture));

        List<LiquibaseBridge.ChangesetEntry> entries;
        try {
            entries = LiquibaseBridge.processChangelog(fixturePath("skip-unsupported.xml"));
        } finally {
            System.setErr(originalErr);
        }

        List<String> ids = entries.stream().map(e -> e.changeset_id).toList();
        assertTrue(ids.contains("skip-1"), "skip-1 should be present");
        assertTrue(ids.contains("skip-3"), "skip-3 should be present");
        assertFalse(ids.contains("skip-2"), "loadData changeset should be skipped");

        String stderr = errCapture.toString();
        assertTrue(stderr.contains("skip-2"), "Warning should mention skipped changeset id");
        for (String expected : List.of(
                "Skipped change 'loadData' of changeset 'skip-2'", "1 change(s) were skipped")) {
            String line = stderr.lines()
                .filter(l -> l.contains(expected))
                .findFirst()
                .orElseThrow(() -> new AssertionError("No warning with: " + expected + ". stderr: " + stderr));
            assertTrue(line.startsWith("Warning: "), "stderr: " + stderr);
        }
    }

    @Test
    void changesetWithNoSqlProducesEmptyResult() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("empty-no-sql.xml"));

        assertTrue(entries.isEmpty(),
            "Expected empty result for no-SQL changesets, got " + entries.size());
    }

    @Test
    void metadataFieldsAreCorrectlyPopulated() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("basic-create-table.xml"));

        assertEquals(1, entries.size());
        LiquibaseBridge.ChangesetEntry entry = entries.get(0);

        assertEquals("1", entry.changeset_id);
        assertEquals("testauthor", entry.author);
        assertTrue(entry.xml_file.contains("basic-create-table.xml"),
            "xml_file should reference the changelog file, got: " + entry.xml_file);
        assertEquals(7, entry.xml_line, "Should resolve to the <changeSet> line in the XML");
        assertTrue(entry.run_in_transaction);
    }

    @Test
    void multiChangeChangesetProducesCombinedSql() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("multi-change-changeset.xml"));

        assertEquals(1, entries.size());

        String sql = entries.get(0).sql.toUpperCase();
        assertTrue(sql.contains("CREATE TABLE"), "Should contain CREATE TABLE");
        assertTrue(sql.contains("CREATE INDEX"), "Should contain CREATE INDEX");
        assertTrue(sql.contains("IDX_ORDERS_CUSTOMER"), "Should reference the index name");
    }

    @Test
    void rawSqlTagsProduceCorrectOutput() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("raw-sql.xml"));

        assertEquals(2, entries.size());

        assertEquals("raw-1", entries.get(0).changeset_id);
        assertTrue(entries.get(0).sql.contains("CONCURRENTLY"),
            "First raw SQL should contain CONCURRENTLY");

        assertEquals("raw-2", entries.get(1).changeset_id);
        assertTrue(entries.get(1).sql.contains("CHECK"),
            "Second raw SQL should contain CHECK");
    }

    @Test
    void missingChangelogThrowsException() {
        assertThrows(IllegalArgumentException.class, () ->
            LiquibaseBridge.processChangelog("/nonexistent/path/changelog.xml"));
    }

    @Test
    void runInTransactionCapturedCorrectly() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("run-in-transaction.xml"));

        assertEquals(2, entries.size());

        LiquibaseBridge.ChangesetEntry defaultTxn = entries.stream()
            .filter(e -> "txn-default".equals(e.changeset_id))
            .findFirst().orElseThrow();
        assertTrue(defaultTxn.run_in_transaction, "Default should be true");

        LiquibaseBridge.ChangesetEntry falseTxn = entries.stream()
            .filter(e -> "txn-false".equals(e.changeset_id))
            .findFirst().orElseThrow();
        assertFalse(falseTxn.run_in_transaction, "Explicit false should be false");
    }

    @Test
    void includeDirectiveResolvesChildFile() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("include-directive.xml"));

        assertEquals(2, entries.size());

        LiquibaseBridge.ChangesetEntry master = entries.stream()
            .filter(e -> "master-1".equals(e.changeset_id))
            .findFirst().orElseThrow();
        assertTrue(master.xml_file.contains("include-directive.xml"),
            "Master changeset should reference master file, got: " + master.xml_file);

        LiquibaseBridge.ChangesetEntry child = entries.stream()
            .filter(e -> "child-1".equals(e.changeset_id))
            .findFirst().orElseThrow();
        assertTrue(child.xml_file.contains("include-child.xml"),
            "Child changeset should reference child file, got: " + child.xml_file);
    }

    @Test
    void xmlLineNumbersResolvedForMultiChangesetFile() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("mixed-ddl.xml"));

        Map<String, Integer> lineById = entries.stream()
            .collect(Collectors.toMap(e -> e.changeset_id, e -> e.xml_line));

        // Each changeset should point to its own <changeSet> line, not default 1
        assertEquals(7, lineById.get("mix-1"), "mix-1 starts at line 7");
        assertEquals(18, lineById.get("mix-2"), "mix-2 starts at line 18");
        assertEquals(32, lineById.get("mix-3"), "mix-3 starts at line 32");
        assertEquals(38, lineById.get("mix-4"), "mix-4 starts at line 38");
        assertEquals(49, lineById.get("mix-5"), "mix-5 starts at line 49");
    }

    @Test
    void xmlLineNumbersResolvedForIncludedChildFile() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("include-directive.xml"));

        LiquibaseBridge.ChangesetEntry master = entries.stream()
            .filter(e -> "master-1".equals(e.changeset_id))
            .findFirst().orElseThrow();
        assertEquals(7, master.xml_line,
            "Master changeset should resolve to its own file's line");

        LiquibaseBridge.ChangesetEntry child = entries.stream()
            .filter(e -> "child-1".equals(e.changeset_id))
            .findFirst().orElseThrow();
        assertEquals(7, child.xml_line,
            "Child changeset should resolve to the child file's line");
    }

    @Test
    void xmlLineNumbersResolvedForSkippedChangesets() throws Exception {
        PrintStream originalErr = System.err;
        System.setErr(new PrintStream(new ByteArrayOutputStream()));
        List<LiquibaseBridge.ChangesetEntry> entries;
        try {
            entries = LiquibaseBridge.processChangelog(fixturePath("skip-unsupported.xml"));
        } finally {
            System.setErr(originalErr);
        }

        Map<String, Integer> lineById = entries.stream()
            .collect(Collectors.toMap(e -> e.changeset_id, e -> e.xml_line));

        // skip-2 is skipped, but skip-1 and skip-3 should have correct lines
        assertEquals(7, lineById.get("skip-1"), "skip-1 starts at line 7");
        assertEquals(22, lineById.get("skip-3"), "skip-3 starts at line 22");
    }

    private static Path springBootLayoutResourceRoot() {
        // Maven CWD is bridge/, so parent is the project root
        return Paths.get("").toAbsolutePath().getParent()
            .resolve("tests/fixtures/repos/liquibase-search-path/src/main/resources");
    }

    private static String springBootLayoutMaster() {
        return springBootLayoutResourceRoot()
            .resolve("db/changelog/db.changelog-master.yaml").toString();
    }

    @Test
    void includesRelativeToTheSearchPathResolveAndAreReportedRelativeToIt() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = LiquibaseBridge.processChangelog(
            springBootLayoutMaster(), List.of(springBootLayoutResourceRoot().toString()));

        Map<String, String> fileById = entries.stream()
            .collect(Collectors.toMap(e -> e.changeset_id, e -> e.xml_file));

        assertEquals(Map.of(
            "001-create-accounts", "db/changelog/001-create-accounts.sql",
            "002-create-invoices", "db/migration/002-create-invoices.sql",
            "003-index-invoices-account", "db/migration/003-index-invoices-account.sql"
        ), fileById);
    }

    @Test
    void changelogIsFoundUnderTheSecondOfTwoSearchPaths() throws Exception {
        String rootWithoutTheChangelog = Paths.get(fixturePath("include-directive.xml"))
            .getParent().toString();

        List<LiquibaseBridge.ChangesetEntry> entries = LiquibaseBridge.processChangelog(
            springBootLayoutMaster(),
            List.of(rootWithoutTheChangelog, springBootLayoutResourceRoot().toString()));

        assertEquals(3, entries.size());
    }

    @Test
    void includesRelativeToTheResourceRootFailWithoutASearchPath() {
        assertThrows(Exception.class, () ->
            LiquibaseBridge.processChangelog(springBootLayoutMaster()));
    }

    @Test
    void changelogOutsideEverySearchPathThrowsNamingTheSearchPaths() throws Exception {
        String searchPath = springBootLayoutResourceRoot().toString();

        IllegalArgumentException thrown = assertThrows(IllegalArgumentException.class, () ->
            LiquibaseBridge.processChangelog(
                fixturePath("basic-create-table.xml"), List.of(searchPath)));

        assertTrue(thrown.getMessage().contains("is not under any search path: " + searchPath),
            thrown.getMessage());
    }

    @Test
    void searchPathThatIsNotADirectoryThrows() {
        IllegalArgumentException thrown = assertThrows(IllegalArgumentException.class, () ->
            LiquibaseBridge.processChangelog(
                springBootLayoutMaster(), List.of("/nonexistent/resources")));

        assertTrue(thrown.getMessage().contains("Search path is not a directory"),
            thrown.getMessage());
    }

    @Test
    void eachEntryNamesTheSearchPathItsFileWasFoundInAsGiven() throws Exception {
        String rootWithoutChangelogs = Paths.get(fixturePath("include-directive.xml"))
            .getParent().toString();
        String resourceRoot = springBootLayoutResourceRoot().toString();

        List<LiquibaseBridge.ChangesetEntry> entries = LiquibaseBridge.processChangelog(
            springBootLayoutMaster(), List.of(rootWithoutChangelogs, resourceRoot));

        assertEquals(3, entries.size());
        for (LiquibaseBridge.ChangesetEntry entry : entries) {
            assertEquals(resourceRoot, entry.search_path, entry.xml_file);
        }
    }

    @Test
    void outputWithoutSearchPathsHasNoSearchPathKey() throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(fixturePath("basic-create-table.xml"));

        assertFalse(LiquibaseBridge.toJson(entries, false).contains("search_path"));
    }

    @Test
    void entryWhoseFileNoSearchPathHasIsWrittenWithANullSearchPath() {
        LiquibaseBridge.ChangesetEntry entry = new LiquibaseBridge.ChangesetEntry();
        entry.changeset_id = "1";
        entry.xml_file = "changes/001.xml";

        String json = LiquibaseBridge.toJson(List.of(entry), true);

        assertTrue(json.contains("\"search_path\": null"), json);
    }

    @Test
    void unknownArgumentIsRejected() {
        IllegalArgumentException thrown = assertThrows(IllegalArgumentException.class, () ->
            LiquibaseBridge.Arguments.parse(
                new String[] {"--changelog", "master.xml", "--resource-root", "src"}));

        assertEquals("unknown argument '--resource-root'", thrown.getMessage());
    }

    @Test
    void optionWithoutItsValueIsRejected() {
        IllegalArgumentException thrown = assertThrows(IllegalArgumentException.class, () ->
            LiquibaseBridge.Arguments.parse(
                new String[] {"--changelog", "master.xml", "--search-path"}));

        assertEquals("--search-path needs a value", thrown.getMessage());
    }

    @Test
    void missingChangelogArgumentIsRejected() {
        assertThrows(IllegalArgumentException.class, () ->
            LiquibaseBridge.Arguments.parse(new String[] {"--search-path", "src"}));
    }

    @Test
    void changelogAndEverySearchPathAreParsedInOrder() {
        LiquibaseBridge.Arguments arguments = LiquibaseBridge.Arguments.parse(new String[] {
            "--search-path", "first", "--changelog", "master.xml", "--search-path", "second"});

        assertEquals("master.xml", arguments.changelogPath);
        assertEquals(List.of("first", "second"), arguments.searchPaths);
    }

    @Test
    void entriesFromTwoSearchPathsEachNameTheirOwn() throws Exception {
        String mainRoot = springBootLayoutResourceRoot().toString();
        String sharedRoot = springBootLayoutResourceRoot()
            .resolve("../../../shared-changelogs").normalize().toString();

        List<LiquibaseBridge.ChangesetEntry> entries = LiquibaseBridge.processChangelog(
            springBootLayoutMaster(), List.of(mainRoot, sharedRoot));

        Map<String, String> searchPathById = entries.stream()
            .collect(Collectors.toMap(e -> e.changeset_id, e -> e.search_path));

        assertEquals(Map.of(
            "001-create-accounts", mainRoot,
            "002-create-invoices", mainRoot,
            "002b-create-payments", sharedRoot,
            "003-index-invoices-account", mainRoot
        ), searchPathById);
    }

    @Test
    void changesetRecordedUnderALogicalFilePathNamesItsFileAndTheSearchPathThatHasIt()
            throws Exception {
        String changelog = fixturePath("logical-file-path.xml");
        String searchPath = Paths.get(changelog).getParent().toString();

        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(changelog, List.of(searchPath));

        assertEquals(1, entries.size());
        assertEquals("logical-file-path.xml", entries.get(0).xml_file);
        assertEquals(searchPath, entries.get(0).search_path);
        assertEquals(9, entries.get(0).xml_line);
    }
}
