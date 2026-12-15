package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * The bridge reads changelogs and generates SQL. It runs no command and no
 * code that a changelog names.
 */
class NothingIsRunTest {

    private static final String CREATE_ORDERS = "CREATE TABLE orders (id BIGINT);";
    private static final String INDEX_ORDERS = "CREATE INDEX orders_id_idx ON orders(id);";

    private static final String RECORDER = ConstructionRecorder.class.getName();

    private static BridgeRun runXml(Path directory, String changeSets) throws Exception {
        Path changelog = directory.resolve("changelog.xml");
        Files.writeString(changelog,
            ChangelogText.XML_HEADER + changeSets + "</databaseChangeLog>\n");
        return BridgeRun.of(changelog);
    }

    private static BridgeRun runYaml(Path directory, String changeSets) throws Exception {
        Path changelog = directory.resolve("changelog.yaml");
        Files.writeString(changelog, "databaseChangeLog:\n" + changeSets);
        return BridgeRun.of(changelog);
    }

    private static String xmlTouch(Path marker) {
        return "        <executeCommand executable=\"touch\">\n"
            + "            <arg value=\"" + marker + "\"/>\n"
            + "        </executeCommand>\n";
    }

    private static String yamlTouch(Path marker) {
        return "        - executeCommand:\n"
            + "            executable: touch\n"
            + "            args:\n"
            + "              - arg:\n"
            + "                  value: " + marker + "\n";
    }

    private static final String XML_CREATE_ORDERS =
        "        <createTable tableName=\"orders\">\n"
        + "            <column name=\"id\" type=\"bigint\"/>\n"
        + "        </createTable>\n";

    private static final String XML_INDEX_ORDERS =
        "        <createIndex tableName=\"orders\" indexName=\"orders_id_idx\">\n"
        + "            <column name=\"id\"/>\n"
        + "        </createIndex>\n";

    private static final String YAML_CREATE_ORDERS =
        "        - createTable:\n"
        + "            tableName: orders\n"
        + "            columns:\n"
        + "              - column:\n"
        + "                  name: id\n"
        + "                  type: bigint\n";

    private static final String YAML_INDEX_ORDERS =
        "        - createIndex:\n"
        + "            tableName: orders\n"
        + "            indexName: orders_id_idx\n"
        + "            columns:\n"
        + "              - column:\n"
        + "                  name: id\n";

    private static String xmlChangeSet(String id, String changes) {
        return "    <changeSet id=\"" + id + "\" author=\"alice\">\n" + changes + "    </changeSet>\n";
    }

    private static String yamlChangeSet(String id, String changes) {
        return "  - changeSet:\n"
            + "      id: " + id + "\n"
            + "      author: alice\n"
            + "      changes:\n"
            + changes;
    }

    private static void assertSaysTheChangeIsNotRun(
            BridgeRun run, String change, String changesetId) {
        List<String> lines = run.stderr.lines()
            .filter(line -> line.contains("'" + changesetId + "'"))
            .toList();
        assertEquals(1, lines.size(), run.stderr);
        assertTrue(lines.get(0).startsWith(
            "Warning: Skipped change '" + change + "' of changeset '" + changesetId + "' ("),
            run.stderr);
        assertTrue(lines.get(0).endsWith(
            "the bridge does not run commands or custom code of a changelog;"
            + " the change has no SQL"),
            run.stderr);
    }

    @BeforeEach
    void forgetConstructions() {
        ConstructionRecorder.CONSTRUCTED.set(0);
    }

    @Test
    void xmlExecuteCommandAloneInItsChangesetIsNotRun(@TempDir Path directory) throws Exception {
        Path marker = directory.resolve("ran");

        BridgeRun run = runXml(directory, xmlChangeSet("touch-alone", xmlTouch(marker)));

        assertFalse(Files.exists(marker), "the command ran");
        assertEquals(List.of(), run.entries);
        assertSaysTheChangeIsNotRun(run, "executeCommand", "touch-alone");
    }

    @Test
    void xmlExecuteCommandBesideOtherChangesIsNotRunAndTheirSqlIsEmitted(@TempDir Path directory)
            throws Exception {
        Path marker = directory.resolve("ran");

        BridgeRun run = runXml(directory, xmlChangeSet("create-touch-index",
            XML_CREATE_ORDERS + xmlTouch(marker) + XML_INDEX_ORDERS));

        assertFalse(Files.exists(marker), "the command ran");
        assertEquals(List.of(CREATE_ORDERS, INDEX_ORDERS), run.sqlLines());
        assertSaysTheChangeIsNotRun(run, "executeCommand", "create-touch-index");
    }

    @Test
    void yamlExecuteCommandAloneInItsChangesetIsNotRun(@TempDir Path directory) throws Exception {
        Path marker = directory.resolve("ran");

        BridgeRun run = runYaml(directory, yamlChangeSet("touch-alone", yamlTouch(marker)));

        assertFalse(Files.exists(marker), "the command ran");
        assertEquals(List.of(), run.entries);
        assertSaysTheChangeIsNotRun(run, "executeCommand", "touch-alone");
    }

    @Test
    void yamlExecuteCommandBesideOtherChangesIsNotRunAndTheirSqlIsEmitted(@TempDir Path directory)
            throws Exception {
        Path marker = directory.resolve("ran");

        BridgeRun run = runYaml(directory, yamlChangeSet("create-touch-index",
            YAML_CREATE_ORDERS + yamlTouch(marker) + YAML_INDEX_ORDERS));

        assertFalse(Files.exists(marker), "the command ran");
        assertEquals(List.of(CREATE_ORDERS, INDEX_ORDERS), run.sqlLines());
        assertSaysTheChangeIsNotRun(run, "executeCommand", "create-touch-index");
    }

    @Test
    void executeCommandInALaterChangesetIsNotRunEither(@TempDir Path directory) throws Exception {
        Path marker = directory.resolve("ran");

        BridgeRun run = runXml(directory,
            xmlChangeSet("create", XML_CREATE_ORDERS)
            + xmlChangeSet("touch", xmlTouch(marker))
            + xmlChangeSet("index", XML_INDEX_ORDERS));

        assertFalse(Files.exists(marker), "the command ran");
        assertEquals(List.of(CREATE_ORDERS, INDEX_ORDERS), run.sqlLines());
    }

    @Test
    void classOfAnXmlCustomChangeIsNotConstructedAndTheOtherChangesAreEmitted(
            @TempDir Path directory) throws Exception {
        BridgeRun run = runXml(directory, xmlChangeSet("create-custom-index",
            XML_CREATE_ORDERS
            + "        <customChange class=\"" + RECORDER + "\">\n"
            + "            <param name=\"table\" value=\"orders\"/>\n"
            + "        </customChange>\n"
            + XML_INDEX_ORDERS));

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get());
        assertEquals(List.of(CREATE_ORDERS, INDEX_ORDERS), run.sqlLines());
        assertSaysTheChangeIsNotRun(run, "customChange", "create-custom-index");
    }

    @Test
    void classOfAYamlCustomChangeIsNotConstructedAndTheOtherChangesAreEmitted(
            @TempDir Path directory) throws Exception {
        BridgeRun run = runYaml(directory, yamlChangeSet("create-custom-index",
            YAML_CREATE_ORDERS
            + "        - customChange:\n"
            + "            class: " + RECORDER + "\n"
            + "            table: orders\n"
            + YAML_INDEX_ORDERS));

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get());
        assertEquals(List.of(CREATE_ORDERS, INDEX_ORDERS), run.sqlLines());
        assertSaysTheChangeIsNotRun(run, "customChange", "create-custom-index");
    }

    @Test
    void customChangeWhoseClassIsNotOnTheClasspathDoesNotFailTheChangelog(@TempDir Path directory)
            throws Exception {
        BridgeRun run = runXml(directory, xmlChangeSet("create-and-custom",
            XML_CREATE_ORDERS + "        <customChange class=\"com.example.NotThere\"/>\n"));

        assertEquals(List.of(CREATE_ORDERS), run.sqlLines());
        assertSaysTheChangeIsNotRun(run, "customChange", "create-and-custom");
    }

    @Test
    void classOfACustomChangeInARollbackIsNotConstructed(@TempDir Path directory)
            throws Exception {
        BridgeRun run = runXml(directory,
            "    <changeSet id=\"create\" author=\"alice\">\n"
            + XML_CREATE_ORDERS
            + "        <rollback>\n"
            + "            <customChange class=\"" + RECORDER + "\"/>\n"
            + "        </rollback>\n"
            + "    </changeSet>\n");

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get());
        assertEquals(List.of(CREATE_ORDERS), run.sqlLines());
    }

    private static void writeIncludedChangelog(Path directory) throws Exception {
        Files.createDirectories(directory.resolve("included"));
        Files.writeString(directory.resolve("included/001-orders.xml"),
            ChangelogText.XML_HEADER + xmlChangeSet("create", XML_CREATE_ORDERS)
                + "</databaseChangeLog>\n");
    }

    @Test
    void classNamedAsTheFilterOfAnIncludeAllIsNotConstructedAndTheChangelogIsRefused(@TempDir Path directory)
            throws Exception {
        writeIncludedChangelog(directory);

        Exception failure = assertThrows(Exception.class, () -> runXml(directory,
            "    <includeAll path=\"included\" filter=\"" + RECORDER + "\"/>\n"));

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get());
        assertEquals(
            "the bridge does not load the class '" + RECORDER + "' that an includeAll names as"
                + " its filter; the bridge does not read a changelog that names one",
            LiquibaseBridge.refusalIn(failure));
    }

    @Test
    void failureThatIsNoRefusalIsNotReportedAsOne(@TempDir Path directory) {
        Exception failure = assertThrows(Exception.class, () -> runXml(directory,
            "    <include file=\"missing.xml\"/>\n"));

        assertEquals(null, LiquibaseBridge.refusalIn(failure));
    }

    @Test
    void classNamedAsTheComparatorOfAnIncludeAllIsNotConstructedAndTheFilesAreRead(
            @TempDir Path directory) throws Exception {
        writeIncludedChangelog(directory);

        BridgeRun run = runXml(directory,
            "    <includeAll path=\"included\" resourceComparator=\"" + RECORDER + "\"/>\n");

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get());
        assertEquals(List.of(CREATE_ORDERS), run.sqlLines());
        assertEquals(
            List.of("Warning: the bridge does not load the class '" + RECORDER + "' that an"
                + " includeAll names as its resourceComparator; the files are read in"
                + " Liquibase's standard order"),
            run.warnings());
    }

    @Test
    void classOfACustomPreconditionIsNotConstructedAndItsChangesetIsEmitted(
            @TempDir Path directory) throws Exception {
        BridgeRun run = runXml(directory,
            "    <changeSet id=\"guarded\" author=\"alice\">\n"
            + "        <preConditions onFail=\"HALT\">\n"
            + "            <customPrecondition className=\"" + RECORDER + "\"/>\n"
            + "        </preConditions>\n"
            + XML_CREATE_ORDERS
            + "    </changeSet>\n");

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get());
        assertEquals(List.of(CREATE_ORDERS), run.sqlLines());
    }

    @Test
    void sqlCheckPreconditionIsNotEvaluatedAndItsChangesetIsEmitted(@TempDir Path directory)
            throws Exception {
        BridgeRun run = runXml(directory,
            "    <changeSet id=\"guarded\" author=\"alice\">\n"
            + "        <preConditions onFail=\"HALT\">\n"
            + "            <sqlCheck expectedResult=\"1\">SELECT count(*) FROM no_such_table</sqlCheck>\n"
            + "        </preConditions>\n"
            + XML_CREATE_ORDERS
            + "    </changeSet>\n");

        assertEquals(List.of(CREATE_ORDERS), run.sqlLines());
        assertFalse(run.stderr.contains("no_such_table"), run.stderr);
    }

    @Test
    void messageOfAnOutputChangeIsNotPrintedAndTheOtherChangesAreEmitted(@TempDir Path directory)
            throws Exception {
        BridgeRun run = runXml(directory, xmlChangeSet("create-and-announce",
            XML_CREATE_ORDERS
            + "        <output target=\"STDERR\">orders-are-here</output>\n"
            + XML_INDEX_ORDERS));

        assertEquals(List.of(CREATE_ORDERS, INDEX_ORDERS), run.sqlLines());
        assertEquals("", run.stderr);
    }

    @Test
    void changesetOfOnlyAnOutputChangeHasNoEntryAndNoWarning(@TempDir Path directory)
            throws Exception {
        BridgeRun run = runXml(directory, xmlChangeSet("announce",
            "        <output target=\"STDERR\">orders-are-here</output>\n"));

        assertEquals(List.of(), run.entries);
        assertEquals("", run.stderr);
    }
}
