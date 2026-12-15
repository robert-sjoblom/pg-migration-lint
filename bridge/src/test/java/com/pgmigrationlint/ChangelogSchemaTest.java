package com.pgmigrationlint;

import liquibase.resource.ClassLoaderResourceAccessor;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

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
            ChangelogText.XML_HEADER.replace("dbchangelog-4.20.xsd", schema)
            + "    <changeSet id=\"create\" author=\"alice\"" + changeSetAttributes + ">\n"
            + "        <createTable tableName=\"orders\">\n"
            + "            <column name=\"id\" type=\"bigint\"/>\n"
            + "        </createTable>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");
        return changelog;
    }

    @Test
    void changelogThatNamesTheSchemaOfALaterLiquibaseIsReadWithAWarning() throws Exception {
        BridgeRun run = BridgeRun.of(changelogNaming("dbchangelog-5.0.xsd", ""));

        assertEquals(List.of("CREATE TABLE orders (id BIGINT);"), run.sql());
        assertEquals(1, run.warnings().size(), run.warnings().toString());
        assertTrue(run.warnings().get(0).matches(
            "Warning: a changelog names the schema dbchangelog-5\\.0\\.xsd, which the Liquibase"
                + " in the bridge \\(4\\.\\d+\\.\\d+\\) does not have; the changelog is checked"
                + " against the schema of that Liquibase"),
            run.warnings().get(0));
    }

    @Test
    void changelogThatNamesASchemaOfTheBundledLiquibaseIsReadWithoutAWarning() throws Exception {
        for (String schema : List.of("dbchangelog-4.33.xsd", "dbchangelog-latest.xsd")) {
            BridgeRun run = BridgeRun.of(changelogNaming(schema, ""));

            assertEquals(List.of("CREATE TABLE orders (id BIGINT);"), run.sql(), schema);
            assertEquals(List.of(), run.warnings(), schema);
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

        String stderr = Stderr.writtenBy(() -> {
            for (String schema : List.of(
                    "dbchangelog-5.0.xsd", "dbchangelog-5.0.xsd", "dbchangelog-5.1.xsd",
                    "dbchangelog-5.0.xsd", "dbchangelog-latest.xsd")) {
                assertEquals(1, schemas.getAll(directory + schema).size(), schema);
            }
        });

        List<String> schemasWarnedOf = stderr.lines()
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

        BridgeRun run = BridgeRun.of(changelog);

        assertEquals(2, run.sql().size(), run.sql().toString());
        assertEquals(1, run.warnings().size(), run.warnings().toString());
    }
}
