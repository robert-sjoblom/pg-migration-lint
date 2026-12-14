package com.pgmigrationlint;

import liquibase.resource.ClassLoaderResourceAccessor;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * An XML changelog names the schema it is written for. The bridge reads one
 * that names the schema of a Liquibase later than the one it bundles.
 */
class ChangelogSchemaTest {

    @TempDir
    Path directory;

    private Path changelogNaming(String schema, String changeSetAttributes) throws Exception {
        Path changelog = directory.resolve("changelog.xml");
        Files.writeString(changelog,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
            + "<databaseChangeLog xmlns=\"http://www.liquibase.org/xml/ns/dbchangelog\"\n"
            + "    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n"
            + "    xsi:schemaLocation=\"http://www.liquibase.org/xml/ns/dbchangelog\n"
            + "    http://www.liquibase.org/xml/ns/dbchangelog/" + schema + "\">\n"
            + "    <changeSet id=\"create\" author=\"alice\"" + changeSetAttributes + ">\n"
            + "        <createTable tableName=\"orders\">\n"
            + "            <column name=\"id\" type=\"bigint\"/>\n"
            + "        </createTable>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");
        return changelog;
    }

    private static final class Run {
        final List<String> sql;
        final List<String> warnings;

        Run(List<String> sql, List<String> warnings) {
            this.sql = sql;
            this.warnings = warnings;
        }
    }

    private static Run run(Path changelog) throws Exception {
        PrintStream originalErr = System.err;
        ByteArrayOutputStream captured = new ByteArrayOutputStream();
        System.setErr(new PrintStream(captured));
        try {
            List<String> sql = LiquibaseBridge.processChangelog(changelog.toString()).stream()
                .map(entry -> entry.sql)
                .toList();
            return new Run(sql, captured.toString().lines()
                .filter(line -> line.startsWith("Warning: "))
                .toList());
        } finally {
            System.setErr(originalErr);
        }
    }

    @Test
    void changelogThatNamesTheSchemaOfALaterLiquibaseIsReadWithAWarning() throws Exception {
        Run run = run(changelogNaming("dbchangelog-5.0.xsd", ""));

        assertEquals(List.of("CREATE TABLE orders (id BIGINT);"), run.sql);
        assertEquals(1, run.warnings.size(), run.warnings.toString());
        assertTrue(run.warnings.get(0).matches(
            "Warning: a changelog names the schema dbchangelog-5\\.0\\.xsd, which the Liquibase"
                + " in the bridge \\(4\\.\\d+\\.\\d+\\) does not have; the changelog is checked"
                + " against the schema of that Liquibase"),
            run.warnings.get(0));
    }

    @Test
    void changelogThatNamesASchemaOfTheBundledLiquibaseIsReadWithoutAWarning() throws Exception {
        for (String schema : List.of("dbchangelog-4.33.xsd", "dbchangelog-latest.xsd")) {
            Run run = run(changelogNaming(schema, ""));

            assertEquals(List.of("CREATE TABLE orders (id BIGINT);"), run.sql, schema);
            assertEquals(List.of(), run.warnings, schema);
        }
    }

    @Test
    void changelogOfALaterSchemaIsStillCheckedAgainstTheBundledOne() throws Exception {
        Path changelog = changelogNaming("dbchangelog-5.0.xsd", " notAnAttribute=\"true\"");

        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(changelog.toString()));

        assertTrue(String.valueOf(failure.getMessage()).contains("notAnAttribute"),
            String.valueOf(failure.getMessage()));
    }

    @Test
    void schemaThatIsNoNumberedChangelogSchemaIsNotAnswered() throws Exception {
        Path changelog = changelogNaming("dbchangelog-of-my-own.xsd", "");

        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(changelog.toString()));

        assertTrue(String.valueOf(failure.getMessage()).contains("Unable to resolve xml entity"),
            String.valueOf(failure.getMessage()));
    }

    @Test
    void laterSchemaIsWarnedOfOnceHoweverOftenItIsLookedUp() throws Exception {
        SchemasOfLaterLiquibase schemas =
            new SchemasOfLaterLiquibase(new ClassLoaderResourceAccessor());
        String directory = "www.liquibase.org/xml/ns/dbchangelog/";

        PrintStream originalErr = System.err;
        ByteArrayOutputStream captured = new ByteArrayOutputStream();
        System.setErr(new PrintStream(captured));
        try {
            for (String schema : List.of(
                    "dbchangelog-5.0.xsd", "dbchangelog-5.0.xsd", "dbchangelog-5.1.xsd",
                    "dbchangelog-5.0.xsd", "dbchangelog-latest.xsd")) {
                assertEquals(1, schemas.getAll(directory + schema).size(), schema);
            }
        } finally {
            System.setErr(originalErr);
        }

        List<String> schemasWarnedOf = captured.toString().lines()
            .map(line -> line.replaceFirst("^Warning: a changelog names the schema (\\S+),.*", "$1"))
            .toList();
        assertEquals(List.of("dbchangelog-5.0.xsd", "dbchangelog-5.1.xsd"), schemasWarnedOf);
    }

    @Test
    void twoChangelogsThatNameTheSameLaterSchemaGetOneWarning() throws Exception {
        Files.writeString(directory.resolve("included.xml"),
            Files.readString(changelogNaming("dbchangelog-5.0.xsd", ""))
                .replace("id=\"create\"", "id=\"create-again\""));
        Path changelog = directory.resolve("master.xml");
        Files.writeString(changelog,
            Files.readString(changelogNaming("dbchangelog-5.0.xsd", ""))
                .replace("</databaseChangeLog>",
                    "    <include file=\"included.xml\"/>\n</databaseChangeLog>"));

        Run run = run(changelog);

        assertEquals(2, run.sql.size(), run.sql.toString());
        assertEquals(1, run.warnings.size(), run.warnings.toString());
    }
}
