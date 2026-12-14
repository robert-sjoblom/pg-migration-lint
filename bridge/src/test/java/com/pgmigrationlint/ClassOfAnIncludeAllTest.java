package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.CsvSource;
import org.junit.jupiter.params.provider.EnumSource;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

/**
 * Liquibase constructs the class an includeAll names as its filter or its
 * resourceComparator. The bridge takes the name out of the changelog before
 * Liquibase reads it, in every changelog format.
 */
class ClassOfAnIncludeAllTest {

    private static final String RECORDER = ConstructionRecorder.class.getName();

    private static final String CREATE_ORDERS = "CREATE TABLE orders (id BIGINT);";

    private static final String FILTER_REFUSAL =
        "the bridge does not load the class '" + RECORDER + "' that an includeAll names as"
            + " its filter; the bridge does not read a changelog that names one";

    private static final String COMPARATOR_WARNING =
        "Warning: the bridge does not load the class '" + RECORDER + "' that an includeAll"
            + " names as its resourceComparator; the files are read in Liquibase's standard"
            + " order";

    enum Format {
        XML("changelog.xml") {
            @Override
            String includeAll(String attribute, String value) {
                return ChangelogText.XML_HEADER
                    + "    <includeAll path=\"included\" " + attribute + "=\"" + value + "\"/>\n"
                    + "</databaseChangeLog>\n";
            }
        },
        YAML("changelog.yaml") {
            @Override
            String includeAll(String attribute, String value) {
                return "databaseChangeLog:\n"
                    + "  - includeAll:\n"
                    + "      path: included\n"
                    + "      " + attribute + ": " + value + "\n";
            }
        },
        JSON("changelog.json") {
            @Override
            String includeAll(String attribute, String value) {
                return "{ \"databaseChangeLog\": [ { \"includeAll\": {\n"
                    + "  \"path\": \"included\", \"" + attribute + "\": \"" + value + "\"\n"
                    + "} } ] }\n";
            }
        };

        final String fileName;

        Format(String fileName) {
            this.fileName = fileName;
        }

        abstract String includeAll(String attribute, String value);
    }

    @TempDir
    Path directory;

    @BeforeEach
    void forgetConstructions() {
        ConstructionRecorder.CONSTRUCTED.set(0);
    }

    @BeforeEach
    void writeIncludedChangelog() throws Exception {
        Files.createDirectories(directory.resolve("included"));
        Files.writeString(directory.resolve("included/001-orders.xml"),
            ChangelogText.XML_HEADER
                + "    <changeSet id=\"create\" author=\"alice\">\n"
                + "        <createTable tableName=\"orders\">\n"
                + "            <column name=\"id\" type=\"bigint\"/>\n"
                + "        </createTable>\n"
                + "    </changeSet>\n"
                + "</databaseChangeLog>\n");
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
                .flatMap(entry -> entry.sql.lines())
                .filter(line -> !line.isBlank())
                .toList();
            return new Run(sql, captured.toString().lines()
                .filter(line -> line.startsWith("Warning: "))
                .toList());
        } finally {
            System.setErr(originalErr);
        }
    }

    private static void assertRefusedWithoutConstructing(Path changelog) {
        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(changelog.toString()));

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get(), "the class was constructed");
        assertEquals(FILTER_REFUSAL, LiquibaseBridge.refusalIn(failure));
    }

    @ParameterizedTest
    @CsvSource({
        "XML, filter",
        "YAML, filter", "YAML, resourceFilter", "YAML, FILTER", "YAML, ResourceFilter",
        "JSON, filter", "JSON, resourceFilter", "JSON, Filter", "JSON, RESOURCEFILTER",
    })
    void filterClassIsNotConstructedAndTheChangelogIsRefused(
            Format format, String attribute) throws Exception {
        Path changelog = directory.resolve(format.fileName);
        Files.writeString(changelog, format.includeAll(attribute, RECORDER));

        assertRefusedWithoutConstructing(changelog);
    }

    @ParameterizedTest
    @CsvSource({
        "XML, resourceComparator",
        "YAML, resourceComparator", "YAML, RESOURCECOMPARATOR",
        "JSON, resourceComparator", "JSON, ResourceComparator",
    })
    void comparatorClassIsNotConstructedAndTheFilesAreReadWithAWarning(
            Format format, String attribute) throws Exception {
        Path changelog = directory.resolve(format.fileName);
        Files.writeString(changelog, format.includeAll(attribute, RECORDER));

        Run run = run(changelog);

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get(), "the class was constructed");
        assertEquals(List.of(CREATE_ORDERS), run.sql);
        assertEquals(List.of(COMPARATOR_WARNING), run.warnings);
    }

    @ParameterizedTest
    @EnumSource(Format.class)
    void includeAllThatNamesNoClassIsReadWithoutAWarning(Format format) throws Exception {
        Path changelog = directory.resolve(format.fileName);
        Files.writeString(changelog, format.includeAll("errorIfMissingOrEmpty", "true"));

        Run run = run(changelog);

        assertEquals(List.of(CREATE_ORDERS), run.sql);
        assertEquals(List.of(), run.warnings);
    }

    @ParameterizedTest
    @EnumSource(Format.class)
    void filterClassInAnIncludedChangelogIsNotConstructedAndTheChangelogIsRefused(
            Format format) throws Exception {
        Files.createDirectories(directory.resolve("nested"));
        Files.writeString(directory.resolve("nested/" + format.fileName),
            format.includeAll("filter", RECORDER));
        Path changelog = directory.resolve("master.xml");
        Files.writeString(changelog, ChangelogText.XML_HEADER
            + "    <include file=\"nested/" + format.fileName + "\"/>\n"
            + "</databaseChangeLog>\n");

        assertRefusedWithoutConstructing(changelog);
    }

    @Test
    void xmlFilterClassInsideModifyChangeSetsIsNotConstructedAndTheChangelogIsRefused()
            throws Exception {
        Path changelog = directory.resolve("changelog.xml");
        Files.writeString(changelog, ChangelogText.XML_HEADER
            + "    <modifyChangeSets runWith=\"jdbc\">\n"
            + "        <includeAll path=\"included\" filter=\"" + RECORDER + "\"/>\n"
            + "    </modifyChangeSets>\n"
            + "</databaseChangeLog>\n");

        assertRefusedWithoutConstructing(changelog);
    }

    @Test
    void yamlFilterClassInsideModifyChangeSetsIsNotConstructedAndTheChangelogIsRefused()
            throws Exception {
        Path changelog = directory.resolve("changelog.yaml");
        Files.writeString(changelog, "databaseChangeLog:\n"
            + "  - modifyChangeSets:\n"
            + "      runWith: jdbc\n"
            + "      includeAll:\n"
            + "        path: included\n"
            + "        filter: " + RECORDER + "\n");

        assertRefusedWithoutConstructing(changelog);
    }

    @Test
    void yamlComparatorClassWrittenAsAListOfAttributesIsNotConstructed() throws Exception {
        Path changelog = directory.resolve("changelog.yaml");
        Files.writeString(changelog, "databaseChangeLog:\n"
            + "  - includeAll:\n"
            + "      - path: included\n"
            + "      - resourceComparator: " + RECORDER + "\n");

        Run run = run(changelog);

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get(), "the class was constructed");
        assertEquals(List.of(CREATE_ORDERS), run.sql);
        assertEquals(List.of(COMPARATOR_WARNING), run.warnings);
    }

    @Test
    void yamlFilterClassFilledInFromAPropertyIsNotConstructedAndTheChangelogIsRefused()
            throws Exception {
        Path changelog = directory.resolve("changelog.yaml");
        Files.writeString(changelog, "databaseChangeLog:\n"
            + "  - property:\n"
            + "      name: chooser\n"
            + "      value: " + RECORDER + "\n"
            + "  - includeAll:\n"
            + "      path: included\n"
            + "      filter: ${chooser}\n");

        assertRefusedWithoutConstructing(changelog);
    }

    @Test
    void xmlFilterClassFilledInFromAPropertyIsNotConstructedAndTheChangelogIsRefused()
            throws Exception {
        Path changelog = directory.resolve("changelog.xml");
        Files.writeString(changelog, ChangelogText.XML_HEADER
            + "    <property name=\"chooser\" value=\"" + RECORDER + "\"/>\n"
            + "    <includeAll path=\"included\" filter=\"${chooser}\"/>\n"
            + "</databaseChangeLog>\n");

        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(changelog.toString()));

        assertEquals(0, ConstructionRecorder.CONSTRUCTED.get(), "the class was constructed");
        assertEquals(
            "the bridge does not load the class '${chooser}' that an includeAll names as"
                + " its filter; the bridge does not read a changelog that names one",
            LiquibaseBridge.refusalIn(failure));
    }
}
