package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * Liquibase constructs an object of the named class from a changelog value
 * written `text!{class}`. The bridge refuses a changelog that holds one,
 * before Liquibase reads the value.
 */
class ClassConstructingValueTest {

    private static final String XML_HEADER =
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
        + "<databaseChangeLog xmlns=\"http://www.liquibase.org/xml/ns/dbchangelog\"\n"
        + "    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n"
        + "    xsi:schemaLocation=\"http://www.liquibase.org/xml/ns/dbchangelog\n"
        + "    http://www.liquibase.org/xml/ns/dbchangelog/dbchangelog-4.20.xsd\">\n";

    private static final String VALUE = "orders!{" + ConstructionRecorder.class.getName() + "}";

    @BeforeEach
    void forgetConstructions() {
        ConstructionRecorder.CONSTRUCTED.set(0);
    }

    private static Path write(Path directory, String fileName, String content) throws Exception {
        Path file = directory.resolve(fileName);
        Files.writeString(file, content);
        return file;
    }

    private static Path xml(Path directory, String fileName, String body) throws Exception {
        return write(directory, fileName, XML_HEADER + body + "</databaseChangeLog>\n");
    }

    private static void assertRefusedWithoutConstructing(Path changelog, String fileNamed) {
        assertRefusedWithoutConstructing(changelog, fileNamed, VALUE);
    }

    private static void assertRefusedWithoutConstructing(Path changelog, String fileNamed,
            String value) {
        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(changelog.toString()));

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get(), "the class was constructed");
        assertEquals(
            fileNamed + ": the value '" + value + "' has the form 'text!{class}', from which"
                + " Liquibase constructs an object of that class; the bridge does not read a"
                + " changelog that holds one. If the value is data, write its change as a sql"
                + " change of two or more lines, or in a formatted SQL changelog",
            LiquibaseBridge.refusalIn(failure));
    }

    private static void assertSqlTextOfThatFormFailsTheRun(Path directory, String change)
            throws Exception {
        String sqlText = "SELECT id FROM orders -- " + VALUE;
        assertRefusedWithoutConstructing(
            xml(directory, "changelog.xml",
                "    <changeSet id=\"create\" author=\"alice\">\n"
                + "        <createTable tableName=\"orders\">\n"
                + "            <column name=\"id\" type=\"bigint\"/>\n"
                + "        </createTable>\n"
                + "    </changeSet>\n"
                + "    <changeSet id=\"text\" author=\"alice\">\n"
                + "        " + String.format(change, sqlText) + "\n"
                + "    </changeSet>\n"),
            "changelog.xml", sqlText);
    }

    @Test
    void singleLineSqlTextOfThatFormFailsTheRunAndIsNotASkippedChangeset(@TempDir Path directory)
            throws Exception {
        assertSqlTextOfThatFormFailsTheRun(directory, "<sql>%s</sql>");
    }

    @Test
    void singleLineViewBodyOfThatFormFailsTheRunAndIsNotASkippedChangeset(@TempDir Path directory)
            throws Exception {
        assertSqlTextOfThatFormFailsTheRun(directory,
            "<createView viewName=\"order_ids\">%s</createView>");
    }

    @Test
    void singleLineProcedureBodyOfThatFormFailsTheRunAndIsNotASkippedChangeset(
            @TempDir Path directory) throws Exception {
        assertSqlTextOfThatFormFailsTheRun(directory,
            "<createProcedure procedureName=\"order_ids\">%s</createProcedure>");
    }

    @Test
    void sqlChangeOfTwoLinesHoldingDataOfThatFormIsRead(@TempDir Path directory)
            throws Exception {
        Path changelog = xml(directory, "changelog.xml",
            "    <changeSet id=\"greet\" author=\"alice\">\n"
            + "        <sql>INSERT INTO templates (body)\n"
            + "VALUES ('{\"greeting\":\"Hi !{name}\"}')</sql>\n"
            + "    </changeSet>\n");

        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(changelog.toString());

        assertEquals(1, entries.size());
        assertTrue(entries.get(0).sql.contains("VALUES ('{\"greeting\":\"Hi !{name}\"}')"),
            entries.get(0).sql);
    }

    private static final String XML_PRECONDITION =
        "    <changeSet id=\"guarded\" author=\"alice\">\n"
        + "        <preConditions onFail=\"MARK_RAN\">\n"
        + "            <tableExists tableName=\"%s\"/>\n"
        + "        </preConditions>\n"
        + "        <createTable tableName=\"orders\">\n"
        + "            <column name=\"id\" type=\"bigint\"/>\n"
        + "        </createTable>\n"
        + "    </changeSet>\n";

    @Test
    void xmlPreconditionValueIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            xml(directory, "changelog.xml", String.format(XML_PRECONDITION, VALUE)),
            "changelog.xml");
    }

    @Test
    void xmlPreconditionOfTheChangelogIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            xml(directory, "changelog.xml",
                "    <preConditions>\n"
                + "        <tableExists tableName=\"" + VALUE + "\"/>\n"
                + "    </preConditions>\n"),
            "changelog.xml");
    }

    @Test
    void xmlChangeValueIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            xml(directory, "changelog.xml",
                "    <changeSet id=\"create\" author=\"alice\">\n"
                + "        <createTable tableName=\"orders\">\n"
                + "            <column name=\"" + VALUE + "\" type=\"bigint\"/>\n"
                + "        </createTable>\n"
                + "    </changeSet>\n"),
            "changelog.xml");
    }

    @Test
    void xmlRollbackValueIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            xml(directory, "changelog.xml",
                "    <changeSet id=\"create\" author=\"alice\">\n"
                + "        <createTable tableName=\"orders\">\n"
                + "            <column name=\"id\" type=\"bigint\"/>\n"
                + "        </createTable>\n"
                + "        <rollback>\n"
                + "            <createTable tableName=\"orders_backup\">\n"
                + "                <column name=\"" + VALUE + "\" type=\"bigint\"/>\n"
                + "            </createTable>\n"
                + "        </rollback>\n"
                + "    </changeSet>\n"),
            "changelog.xml");
    }

    @Test
    void xmlValueAssembledFromPropertiesIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            xml(directory, "changelog.xml",
                "    <property name=\"opening\" value=\"orders!\"/>\n"
                + "    <property name=\"class\" value=\"{"
                + ConstructionRecorder.class.getName() + "}\"/>\n"
                + String.format(XML_PRECONDITION, "${opening}${class}")),
            "changelog.xml");
    }

    @Test
    void valueInAnIncludedXmlChangelogIsRefused(@TempDir Path directory) throws Exception {
        xml(directory, "included.xml", String.format(XML_PRECONDITION, VALUE));

        assertRefusedWithoutConstructing(
            xml(directory, "changelog.xml", "    <include file=\"included.xml\"/>\n"),
            "included.xml");
    }

    private static String yamlChangeSet(String preconditionTable, String column,
            String rollbackColumn) {
        return "databaseChangeLog:\n"
            + "  - changeSet:\n"
            + "      id: guarded\n"
            + "      author: alice\n"
            + "      preConditions:\n"
            + "        - onFail: MARK_RAN\n"
            + "        - tableExists:\n"
            + "            tableName: '" + preconditionTable + "'\n"
            + "      changes:\n"
            + "        - createTable:\n"
            + "            tableName: orders\n"
            + "            columns:\n"
            + "              - column:\n"
            + "                  name: '" + column + "'\n"
            + "                  type: bigint\n"
            + "      rollback:\n"
            + "        - createTable:\n"
            + "            tableName: orders_backup\n"
            + "            columns:\n"
            + "              - column:\n"
            + "                  name: '" + rollbackColumn + "'\n"
            + "                  type: bigint\n";
    }

    @Test
    void yamlPreconditionValueIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            write(directory, "changelog.yaml", yamlChangeSet(VALUE, "id", "id")),
            "changelog.yaml");
    }

    @Test
    void yamlChangeValueIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            write(directory, "changelog.yaml", yamlChangeSet("orders", VALUE, "id")),
            "changelog.yaml");
    }

    @Test
    void yamlRollbackValueIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            write(directory, "changelog.yaml", yamlChangeSet("orders", "id", VALUE)),
            "changelog.yaml");
    }

    @Test
    void yamlValueThatASecondExpansionCompletesWhenPropertyEscapingIsOnIsRefused(
            @TempDir Path directory) throws Exception {
        String content =
            "databaseChangeLog:\n"
            + "  - property:\n"
            + "      name: class\n"
            + "      value: '{" + ConstructionRecorder.class.getName() + "}'\n"
            + yamlChangeSet("orders!${:class}", "id", "id")
                .substring("databaseChangeLog:\n".length());
        Path changelog = write(directory, "changelog.yaml", content);

        System.setProperty("liquibase.supportPropertyEscaping", "true");
        try {
            assertRefusedWithoutConstructing(changelog, "changelog.yaml");
        } finally {
            System.clearProperty("liquibase.supportPropertyEscaping");
        }
    }

    private static String jsonChangeSet(String preconditionTable, String column,
            String rollbackColumn) {
        return "{ \"databaseChangeLog\": [ { \"changeSet\": {\n"
            + "  \"id\": \"guarded\", \"author\": \"alice\",\n"
            + "  \"preConditions\": [ { \"onFail\": \"MARK_RAN\" },\n"
            + "    { \"tableExists\": { \"tableName\": \"" + preconditionTable + "\" } } ],\n"
            + "  \"changes\": [ { \"createTable\": { \"tableName\": \"orders\", \"columns\": [\n"
            + "    { \"column\": { \"name\": \"" + column + "\", \"type\": \"bigint\" } } ] } } ],\n"
            + "  \"rollback\": [ { \"createTable\": { \"tableName\": \"orders_backup\", \"columns\": [\n"
            + "    { \"column\": { \"name\": \"" + rollbackColumn + "\", \"type\": \"bigint\" } } ] } } ]\n"
            + "} } ] }\n";
    }

    @Test
    void jsonPreconditionValueIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            write(directory, "changelog.json", jsonChangeSet(VALUE, "id", "id")),
            "changelog.json");
    }

    @Test
    void jsonChangeValueIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            write(directory, "changelog.json", jsonChangeSet("orders", VALUE, "id")),
            "changelog.json");
    }

    @Test
    void jsonRollbackValueIsRefused(@TempDir Path directory) throws Exception {
        assertRefusedWithoutConstructing(
            write(directory, "changelog.json", jsonChangeSet("orders", "id", VALUE)),
            "changelog.json");
    }

    @Test
    void changelogsWithoutSuchAValueAreReadInEveryFormat(@TempDir Path directory)
            throws Exception {
        for (Path changelog : List.of(
                xml(directory, "changelog.xml", String.format(XML_PRECONDITION, "orders")),
                write(directory, "changelog.yaml", yamlChangeSet("orders", "id", "id")),
                write(directory, "changelog.json", jsonChangeSet("orders", "id", "id")))) {
            List<LiquibaseBridge.ChangesetEntry> entries =
                LiquibaseBridge.processChangelog(changelog.toString());

            assertEquals(1, entries.size(), changelog.toString());
            assertTrue(entries.get(0).sql.contains("CREATE TABLE orders (id BIGINT);"),
                entries.get(0).sql);
        }
    }

    @Test
    void formattedSqlStatementOfThatFormIsReadAsSqlAndConstructsNothing(@TempDir Path directory)
            throws Exception {
        Path changelog = write(directory, "changelog.sql",
            "--liquibase formatted sql\n\n"
            + "--changeset alice:note splitStatements:false\n"
            + "COMMENT ON TABLE orders IS '" + VALUE + "'\n");

        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(changelog.toString());

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get());
        assertEquals(1, entries.size());
        assertTrue(entries.get(0).sql.contains(VALUE), entries.get(0).sql);
    }
}
