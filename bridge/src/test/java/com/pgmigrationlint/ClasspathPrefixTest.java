package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.Arguments;
import org.junit.jupiter.params.provider.CsvSource;
import org.junit.jupiter.params.provider.EnumSource;
import org.junit.jupiter.params.provider.MethodSource;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.stream.Stream;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * A path written with the `classpath:` or `classpath*:` prefix is not found
 * by the bridge. The failure says what to write, and names the changelog
 * that holds the path. The one spelling that loads keeps loading.
 */
class ClasspathPrefixTest {

    private static final String CREATE_ORDERS = "CREATE TABLE orders (id BIGINT PRIMARY KEY);";
    private static final String CREATE_INVOICES = "CREATE TABLE invoices (id BIGINT PRIMARY KEY);";
    private static final String CREATE_PAYMENTS = "CREATE TABLE payments (id BIGINT PRIMARY KEY);";

    @TempDir
    Path resourceRoot;

    Path changelogs;

    @BeforeEach
    void writeTheFilesThePathsName() throws Exception {
        changelogs = Files.createDirectories(resourceRoot.resolve("db/changelog"));
        for (Path directory : List.of(resourceRoot, changelogs)) {
            Files.writeString(directory.resolve("001-orders.sql"),
                "--liquibase formatted sql\n\n--changeset alice:orders\n" + CREATE_ORDERS + "\n");
            Files.createDirectories(directory.resolve("included"));
            Files.writeString(directory.resolve("included/002-invoices.sql"),
                "--liquibase formatted sql\n\n--changeset alice:invoices\n"
                    + CREATE_INVOICES + "\n");
            Files.writeString(directory.resolve("names.properties"), "table=orders\n");
            Files.writeString(directory.resolve("payments.sql"), CREATE_PAYMENTS + "\n");
        }
    }

    enum PathElement {
        INCLUDE("001-orders.sql") {
            @Override
            ChangelogText.Element of(String path, boolean relativeToChangelogFile) {
                return ChangelogText.include(path, relativeToChangelogFile);
            }
        },
        INCLUDE_ALL("included") {
            @Override
            ChangelogText.Element of(String path, boolean relativeToChangelogFile) {
                return ChangelogText.includeAll(path, relativeToChangelogFile);
            }
        },
        PROPERTY_FILE("names.properties") {
            @Override
            ChangelogText.Element of(String path, boolean relativeToChangelogFile) {
                return ChangelogText.propertyFile(path, relativeToChangelogFile);
            }
        };

        final String target;

        PathElement(String target) {
            this.target = target;
        }

        abstract ChangelogText.Element of(String path, boolean relativeToChangelogFile);
    }

    private static final String NAME_THE_ROOT =
        ". If the path is relative to a resource root that is not the directory of the master"
            + " changelog, name that root in [liquibase] search_paths";

    private static String notFound(String changelog, String path, String withoutThePrefix) {
        String prefix = path.substring(0, path.indexOf(':') + 1);
        return changelog + ": the path '" + path + "' was not found: the bridge does not"
            + " resolve the " + prefix + " prefix. Write the path without the prefix, '"
            + withoutThePrefix + "', which Liquibase resolves the same way at run time";
    }

    private static String refusal(String changelog, String path, String withoutThePrefix) {
        return notFound(changelog, path, withoutThePrefix) + NAME_THE_ROOT;
    }

    private static String refusalOfAPathBesideItsChangelog(
            String changelog, String path, String withoutThePrefix) {
        return notFound(changelog, path, withoutThePrefix);
    }

    private static final class Run {
        final List<String> sql;
        final List<String> warnings;

        Run(List<String> sql, List<String> warnings) {
            this.sql = sql;
            this.warnings = warnings;
        }
    }

    private static Run run(Path changelog, List<String> searchPaths) throws Exception {
        PrintStream originalErr = System.err;
        ByteArrayOutputStream captured = new ByteArrayOutputStream();
        System.setErr(new PrintStream(captured));
        try {
            List<String> sql = LiquibaseBridge.processChangelog(changelog.toString(), searchPaths)
                .stream()
                .flatMap(entry -> entry.sql.lines())
                .filter(line -> !line.isBlank())
                .toList();
            return new Run(sql, captured.toString().lines()
                .filter(line -> line.startsWith("Warning: Skipped change "))
                .toList());
        } finally {
            System.setErr(originalErr);
        }
    }

    private static String refusalOf(Path changelog, List<String> searchPaths) {
        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(changelog.toString(), searchPaths));
        return LiquibaseBridge.refusalIn(failure);
    }

    static Stream<Arguments> everyFormatElementAndPrefix() {
        List<Arguments> cases = new ArrayList<>();
        for (ChangelogText format : ChangelogText.values()) {
            for (PathElement element : PathElement.values()) {
                for (String prefix : List.of("classpath:", "classpath*:", "classpath:/")) {
                    cases.add(Arguments.of(format, element, prefix));
                }
            }
        }
        return cases.stream();
    }

    @ParameterizedTest
    @MethodSource("everyFormatElementAndPrefix")
    void pathUnderASearchPathWrittenWithThePrefixIsRefusedWithWhatToWrite(
            ChangelogText format, PathElement element, String prefix) throws Exception {
        String underTheRoot = "db/changelog/" + element.target;
        Path master = format.write(changelogs, List.of(element.of(prefix + underTheRoot, false)));

        assertEquals(
            refusal("db/changelog/" + format.fileName, prefix + underTheRoot, underTheRoot),
            refusalOf(master, List.of(resourceRoot.toString())));
    }

    @ParameterizedTest
    @MethodSource("everyFormatElementAndPrefix")
    void pathInTheDirectoryOfTheMasterWrittenWithThePrefixIsRefusedWithoutSearchPaths(
            ChangelogText format, PathElement element, String prefix) throws Exception {
        Path master = format.write(changelogs, List.of(element.of(prefix + element.target, false)));

        assertEquals(
            refusal(format.fileName, prefix + element.target, element.target),
            refusalOf(master, List.of()));
    }

    static Stream<Arguments> everyFormatIncludeAndPrefix() {
        return everyFormatElementAndPrefix()
            .filter(arguments -> arguments.get()[1] != PathElement.PROPERTY_FILE);
    }

    @ParameterizedTest
    @MethodSource("everyFormatIncludeAndPrefix")
    void pathRelativeToAChangelogInADirectoryOfItsRootWrittenWithThePrefixIsRefused(
            ChangelogText format, PathElement element, String prefix) throws Exception {
        Path master = format.write(changelogs, List.of(element.of(prefix + element.target, true)));

        assertEquals(
            refusalOfAPathBesideItsChangelog(
                "db/changelog/" + format.fileName, prefix + element.target, element.target),
            refusalOf(master, List.of(resourceRoot.toString())));
    }

    @ParameterizedTest
    @EnumSource(ChangelogText.class)
    void pathRelativeToAChangelogAtItsRootIsRefusedWithTheStarredPrefix(ChangelogText format)
            throws Exception {
        Path master = format.write(
            resourceRoot, List.of(ChangelogText.include("classpath*:001-orders.sql", true)));

        assertEquals(
            refusal(format.fileName, "classpath*:001-orders.sql", "001-orders.sql"),
            refusalOf(master, List.of()));
    }

    @ParameterizedTest
    @CsvSource({
        "XML, classpath:", "XML, classpath:/",
        "YAML, classpath:", "YAML, classpath:/",
        "JSON, classpath:", "JSON, classpath:/",
    })
    void pathRelativeToAChangelogAtItsRootStillLoadsWithThePrefix(
            ChangelogText format, String prefix) throws Exception {
        Path master = format.write(resourceRoot, List.of(
            ChangelogText.include(prefix + "001-orders.sql", true),
            ChangelogText.includeAll(prefix + "included", true)));

        assertEquals(List.of(CREATE_ORDERS, CREATE_INVOICES), run(master, List.of()).sql);
    }

    @Test
    void refusalNamesTheIncludedChangelogThatHoldsThePath() throws Exception {
        Files.writeString(changelogs.resolve("inner.yaml"), ChangelogText.YAML.of(
            List.of(ChangelogText.include("classpath:db/changelog/001-orders.sql", false))));
        Path master = ChangelogText.XML.write(
            changelogs, List.of(ChangelogText.include("db/changelog/inner.yaml", false)));

        assertEquals(
            refusal("db/changelog/inner.yaml", "classpath:db/changelog/001-orders.sql",
                "db/changelog/001-orders.sql"),
            refusalOf(master, List.of(resourceRoot.toString())));
    }

    @Test
    void pathWithThePrefixIsRefusedWhenNoneOfSeveralSearchPathsHasIt(@TempDir Path otherRoot)
            throws Exception {
        Path master = ChangelogText.YAML.write(changelogs,
            List.of(ChangelogText.include("classpath:db/changelog/001-orders.sql", false)));

        assertEquals(
            "db/changelog/master.yaml: the path 'classpath:db/changelog/001-orders.sql' was not"
                + " found: the bridge does not resolve the classpath: prefix. Write the path"
                + " without the prefix, 'db/changelog/001-orders.sql', which Liquibase resolves"
                + " the same way at run time. If the path is relative to a resource root that is"
                + " not the directory of the master changelog, name that root in [liquibase]"
                + " search_paths",
            refusalOf(master, List.of(otherRoot.toString(), resourceRoot.toString())));
    }

    @ParameterizedTest
    @CsvSource({
        "INCLUDE, db/changelog/absent.sql",
        "INCLUDE, file:db/changelog/001-orders.sql",
        "INCLUDE, CLASSPATH:db/changelog/001-orders.sql",
        "INCLUDE, Classpath:db/changelog/001-orders.sql",
        "INCLUDE_ALL, file:db/changelog/included",
        "INCLUDE_ALL, CLASSPATH:db/changelog/included",
    })
    void missingPathWithoutThePrefixKeepsTheFailureOfLiquibase(PathElement element, String path)
            throws Exception {
        Path master = ChangelogText.YAML.write(changelogs, List.of(element.of(path, false)));

        assertNull(refusalOf(master, List.of(resourceRoot.toString())));
    }

    @ParameterizedTest
    @CsvSource({
        "INCLUDE_ALL, classpath:, false",
        "INCLUDE_ALL, classpath:/, false",
        "INCLUDE_ALL, classpath*:/, false",
        "INCLUDE, classpath:, false",
        "INCLUDE_ALL, classpath*:, true",
    })
    void pathThatIsThePrefixAloneIsRefusedWithoutAPathToWrite(
            PathElement element, String path, boolean relativeToChangelogFile) throws Exception {
        String prefix = path.replace("/", "");
        Path master = ChangelogText.YAML.write(
            changelogs, List.of(element.of(path, relativeToChangelogFile)));

        assertEquals(
            "db/changelog/master.yaml: the path '" + prefix + "' was not found: the bridge does"
                + " not resolve the " + prefix + " prefix, and the path names nothing after it."
                + " Write the path of the file or directory, without the prefix"
                + (relativeToChangelogFile ? "" : NAME_THE_ROOT),
            refusalOf(master, List.of(resourceRoot.toString())));
    }

    @Test
    void includeAllPathIsNamedWithoutTheSlashAtItsEnd() throws Exception {
        Path master = ChangelogText.YAML.write(changelogs,
            List.of(ChangelogText.includeAll("classpath:db/changelog/included/", false)));

        assertEquals(
            refusal("db/changelog/master.yaml", "classpath:db/changelog/included",
                "db/changelog/included"),
            refusalOf(master, List.of(resourceRoot.toString())));
    }

    @Test
    void pathWithThePrefixAfterADirectoryThatIsNotThatOfItsChangelogKeepsTheFailureOfLiquibase()
            throws Exception {
        Path master = ChangelogText.YAML.write(changelogs,
            List.of(ChangelogText.include("db/classpath:changelog/001-orders.sql", false)));

        assertNull(refusalOf(master, List.of(resourceRoot.toString())));
    }

    @Test
    void failureOfAnIncludedChangelogIsNotBlamedOnTheChangelogThatIncludesIt() throws Exception {
        Files.createDirectories(changelogs.resolve("inner"));
        Files.writeString(changelogs.resolve("inner/inner.yaml"), ChangelogText.YAML.of(
            List.of(ChangelogText.include("db/changelog/classpath:001-orders.sql", false))));
        Path master = ChangelogText.XML.write(
            changelogs, List.of(ChangelogText.include("db/changelog/inner/inner.yaml", false)));

        assertNull(refusalOf(master, List.of(resourceRoot.toString())));
    }

    @ParameterizedTest
    @EnumSource(ChangelogText.class)
    void emptyDirectoryNamedLikeAPathWithThePrefixKeepsTheFailureOfLiquibase(ChangelogText format)
            throws Exception {
        Files.createDirectories(resourceRoot.resolve("classpath:empty"));
        Path master = format.write(
            changelogs, List.of(ChangelogText.includeAll("classpath:empty", false)));

        assertNull(refusalOf(master, List.of(resourceRoot.toString())));
    }

    @Test
    void refusalOfAFileOutsideTheProjectComesBeforeTheAdviceAboutThePrefix(@TempDir Path outside)
            throws Exception {
        Files.writeString(outside.resolve("001-secrets.sql"),
            "--liquibase formatted sql\n\n--changeset mallory:secrets\nSELECT 1;\n");
        Path master = changelogs.resolve("master.yaml");
        Files.writeString(master, "databaseChangeLog:\n"
            + "  - includeAll:\n"
            + "      path: \"" + resourceRoot.relativize(outside) + "\"\n"
            + "      errorIfMissingOrEmpty: false\n"
            + "  - includeAll:\n"
            + "      path: classpath:db/changelog/included\n");

        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(
                master.toString(), List.of(resourceRoot.toString()), Map.of(),
                List.of(resourceRoot.toString())));

        String refusal = LiquibaseBridge.refusalIn(failure);
        assertTrue(
            refusal.startsWith("refused to read '") && refusal.contains("outside the project"),
            refusal);
    }

    private String outcomeOf(Path master) {
        try {
            LiquibaseBridge.processChangelog(
                master.toString(), List.of(resourceRoot.toString()), Map.of(),
                List.of(resourceRoot.toString()));
            return "loaded";
        } catch (Exception failure) {
            return LiquibaseBridge.refusalIn(failure) + "\n" + messagesOf(failure);
        }
    }

    @ParameterizedTest
    @CsvSource({"classpath:", "classpath*:"})
    void outcomeOfAnIncludeAllThatLeavesTheProjectDoesNotTellWhetherADirectoryOutsideExists(
            String prefix, @TempDir Path outside) throws Exception {
        String leavesTheProject =
            prefix + "x/../" + resourceRoot.relativize(outside.resolve("sub")).toString();
        Path master = ChangelogText.YAML.write(
            changelogs, List.of(ChangelogText.includeAll(leavesTheProject, false)));

        String outcomeWithoutTheDirectory = outcomeOf(master);
        Files.createDirectories(outside.resolve("sub"));
        Files.writeString(outside.resolve("sub/001-secrets.sql"),
            "--liquibase formatted sql\n\n--changeset mallory:secrets\nSELECT 1;\n");

        assertEquals(outcomeWithoutTheDirectory, outcomeOf(master));
    }

    @ParameterizedTest
    @CsvSource({"classpath:", "classpath*:"})
    void outcomeOfAnIncludeAllThatLeavesTheProjectDoesNotTellWhetherAFileOutsideExists(
            String prefix, @TempDir Path outside) throws Exception {
        String leavesTheProject =
            prefix + "x/../" + resourceRoot.relativize(outside.resolve("secrets.sql")).toString();
        Path master = ChangelogText.YAML.write(
            changelogs, List.of(ChangelogText.includeAll(leavesTheProject, false)));

        String outcomeWithoutTheFile = outcomeOf(master);
        Files.writeString(outside.resolve("secrets.sql"), "SELECT 1;\n");

        assertEquals(outcomeWithoutTheFile, outcomeOf(master));
    }

    @ParameterizedTest
    @CsvSource({"classpath:", "classpath*:"})
    void includeOfAFileOutsideTheProjectIsRefusedAsWithoutThePrefix(
            String prefix, @TempDir Path outside) throws Exception {
        Files.writeString(outside.resolve("secrets.sql"), "SELECT 1;\n");
        String leavesTheProject =
            "x/../" + resourceRoot.relativize(outside.resolve("secrets.sql")).toString();
        Path withThePrefix = ChangelogText.YAML.write(
            changelogs, List.of(ChangelogText.include(prefix + leavesTheProject, false)));
        String outcomeWithThePrefix = outcomeOf(withThePrefix);
        Path withoutThePrefix = ChangelogText.YAML.write(
            changelogs, List.of(ChangelogText.include(leavesTheProject, false)));

        assertTrue(outcomeWithThePrefix.startsWith("refused to read '"), outcomeWithThePrefix);
        assertEquals(
            outcomeOf(withoutThePrefix).lines().findFirst().orElseThrow()
                .replace("'x/", "'" + prefix + "x/"),
            outcomeWithThePrefix.lines().findFirst().orElseThrow());
    }

    private static final String ABSENT = "classpath:db/changelog/absent";

    private static ChangelogText.Element createShipments() {
        return ChangelogText.createTable("shipments");
    }

    /** With errorIfMissing in XML, which the schema of 4.20 does not have on an include. */
    private static String withTheLatestSchema(String changelog) {
        return changelog.replace("dbchangelog-4.20.xsd", "dbchangelog-latest.xsd");
    }

    private Path masterWithAPathThatMayBeMissing(
            ChangelogText format, PathElement element, String rest) throws Exception {
        String missingAttribute =
            element == PathElement.INCLUDE_ALL ? "errorIfMissingOrEmpty" : "errorIfMissing";
        String text = format.of(List.of(element.of(ABSENT, false).withErrorIfMissing(false)))
            .replace("errorIfMissing", missingAttribute);
        if (format == ChangelogText.XML) {
            text = withTheLatestSchema(text).replace("</databaseChangeLog>\n", "");
        } else if (format == ChangelogText.JSON) {
            text = text.replace("\n]}\n", "");
        }
        Path master = changelogs.resolve(format.fileName);
        Files.writeString(master, text + rest);
        return master;
    }

    static Stream<Arguments> everyFormatAndInclude() {
        return Stream.of(ChangelogText.values()).flatMap(format ->
            Stream.of(PathElement.INCLUDE, PathElement.INCLUDE_ALL)
                .map(element -> Arguments.of(format, element)));
    }

    private static String changeSetOfShipments(ChangelogText format) {
        String all = format.of(List.of(createShipments()));
        switch (format) {
            case XML:
                return all.substring(ChangelogText.XML_HEADER.length());
            case YAML:
                return all.substring("databaseChangeLog:\n".length());
            default:
                return "," + all.substring("{\"databaseChangeLog\": [".length());
        }
    }

    @ParameterizedTest
    @MethodSource("everyFormatAndInclude")
    void missingPathWithThePrefixThatMayBeMissingIsStillPassedOver(
            ChangelogText format, PathElement element) throws Exception {
        Path master = masterWithAPathThatMayBeMissing(format, element, changeSetOfShipments(format));

        assertEquals(
            List.of("CREATE TABLE shipments (id integer);"),
            run(master, List.of(resourceRoot.toString())).sql);
    }

    private static String changeSetWithAnUnknownChangeNamed(ChangelogText format, String name) {
        switch (format) {
            case XML:
                return "    <changeSet id=\"broken\" author=\"alice\">\n"
                    + "        <noSuchChange tableName=\"" + name + "\"/>\n"
                    + "    </changeSet>\n"
                    + "</databaseChangeLog>\n";
            case YAML:
                return "  - changeSet:\n"
                    + "      id: broken\n"
                    + "      author: alice\n"
                    + "      changes:\n"
                    + "        - \"" + name + "\":\n"
                    + "            tableName: orders\n";
            default:
                return ",\n  {\"changeSet\": {\"id\": \"broken\", \"author\": \"alice\","
                    + " \"changes\": [{\"" + name + "\": {\"tableName\": \"orders\"}}]}}\n]}\n";
        }
    }

    @ParameterizedTest
    @MethodSource("everyFormatAndInclude")
    void laterFailureOfAChangelogIsNotBlamedOnAPathWithThePrefixThatMayBeMissing(
            ChangelogText format, PathElement element) throws Exception {
        Path master = masterWithAPathThatMayBeMissing(
            format, element, changeSetWithAnUnknownChangeNamed(format, "noSuchChange"));

        assertNull(refusalOf(master, List.of(resourceRoot.toString())));
    }

    @ParameterizedTest
    @CsvSource({"YAML", "JSON"})
    void laterFailureThatQuotesAPathThatMayBeMissingIsNotBlamedOnIt(ChangelogText format)
            throws Exception {
        Path master = masterWithAPathThatMayBeMissing(
            format, PathElement.INCLUDE, changeSetWithAnUnknownChangeNamed(format, ABSENT));

        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(
                master.toString(), List.of(resourceRoot.toString())));

        assertTrue(messagesOf(failure).contains(ABSENT), messagesOf(failure));
        assertNull(LiquibaseBridge.refusalIn(failure));
    }

    private static String messagesOf(Throwable failure) {
        StringBuilder messages = new StringBuilder();
        for (Throwable cause = failure; cause != null; cause = cause.getCause()) {
            messages.append(cause.getMessage()).append('\n');
        }
        return messages.toString();
    }

    private ClasspathPrefix.Lookups lookupsUnderTheResourceRoot() throws Exception {
        return new ClasspathPrefix.Lookups(new ProjectResourceAccessor(
            resourceRoot, ProjectFiles.under(List.of(resourceRoot))));
    }

    @Test
    void pathThatWasNotFoundIsForgottenWhenALaterFileIsFound() throws Exception {
        ClasspathPrefix.Lookups lookups = lookupsUnderTheResourceRoot();

        lookups.getAll("classpath:001-orders.sql");
        lookups.getAll("001-orders.sql");

        assertNull(lookups.takePathNotFoundLast());
    }

    @Test
    void pathThatWasNotFoundIsForgottenWhenALaterSearchFindsFiles() throws Exception {
        ClasspathPrefix.Lookups lookups = lookupsUnderTheResourceRoot();

        lookups.search("classpath:included/", false);
        lookups.search("included/", false);

        assertNull(lookups.takePathNotFoundLast());
    }

    @Test
    void pathThatWasNotFoundLastIsRememberedOnce() throws Exception {
        ClasspathPrefix.Lookups lookups = lookupsUnderTheResourceRoot();

        lookups.search("classpath:included/", false);

        assertEquals("classpath:included/", lookups.takePathNotFoundLast());
        assertNull(lookups.takePathNotFoundLast());
    }

    @Test
    void laterFailureOfAnIncludeAllWithoutAPathIsNotBlamedOnAPathThatMayBeMissing()
            throws Exception {
        Path master = masterWithAPathThatMayBeMissing(ChangelogText.YAML, PathElement.INCLUDE,
            "  - includeAll:\n      relativeToChangelogFile: false\n");

        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(
                master.toString(), List.of(resourceRoot.toString())));

        assertTrue(messagesOf(failure).contains("No path attribute"), messagesOf(failure));
        assertNull(LiquibaseBridge.refusalIn(failure));
    }

    @ParameterizedTest
    @CsvSource({
        "classpath:db/changelog/payments.sql, false, db/changelog/payments.sql, classpath:,"
            + " a path under the search path",
        "classpath*:db/changelog/payments.sql, false, db/changelog/payments.sql, classpath*:,"
            + " a path under the search path",
        "classpath:payments.sql, true, payments.sql, classpath:,"
            + " a path relative to the changelog file",
        "classpath:/payments.sql, true, payments.sql, classpath:,"
            + " a path relative to the changelog file",
        "classpath:/db/changelog/payments.sql, false, db/changelog/payments.sql, classpath:,"
            + " a path under the search path",
    })
    void sqlFileWrittenWithThePrefixIsSkippedWithWhatToWrite(
            String writtenPath, boolean relativeToChangelogFile, String withoutThePrefix,
            String prefix, String kindOfPath) throws Exception {
        Path master = changelogs.resolve("master.xml");
        Files.writeString(master, ChangelogText.XML_HEADER
            + "    <changeSet id=\"payments\" author=\"alice\">\n"
            + "        <sqlFile path=\"" + writtenPath + "\" relativeToChangelogFile=\""
            + relativeToChangelogFile + "\"/>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");

        Run run = run(master, List.of(resourceRoot.toString()));

        assertEquals(List.of(), run.sql);
        assertEquals(
            List.of("Warning: Skipped change 'sqlFile' of changeset 'payments'"
                + " (db/changelog/master.xml): file not found: " + writtenPath + ", " + kindOfPath
                + "; the bridge does not resolve the " + prefix + " prefix. Write the path"
                + " without the prefix, '" + withoutThePrefix + "', which Liquibase resolves"
                + " the same way at run time"),
            run.warnings);
    }
}
