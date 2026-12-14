package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.Arguments;
import org.junit.jupiter.params.provider.MethodSource;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.stream.Stream;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * A changelog makes the bridge read no file outside the project: not by a
 * path with `..`, not by an absolute path, not through a symbolic link, in
 * no changelog format and with no element that takes a path. The run fails
 * and names the file.
 *
 * The project here is the directory of the master changelog, which is the
 * only root a run without --readable-root has beside the working directory.
 */
class FilesOutsideTheProjectTest {

    static final String VALUE_OUTSIDE = "value-of-a-file-outside-the-project";
    static final String TABLE_OUTSIDE = "table_of_a_changelog_outside_the_project";

    @TempDir
    Path directory;

    Path project;
    Path outside;

    @BeforeEach
    void writeTheFilesOutsideTheProject() throws Exception {
        project = Files.createDirectories(directory.toRealPath().resolve("project"));
        outside = Files.createDirectories(directory.toRealPath().resolve("outside"));
        Files.writeString(outside.resolve("secret.properties"), "leaked=" + VALUE_OUTSIDE + "\n");
        Files.writeString(outside.resolve("other.xml"), ChangelogText.XML.of(
            List.of(ChangelogText.createTable(TABLE_OUTSIDE))));
    }

    /** The elements of a changelog that take a path, each written to the file outside. */
    static Stream<Arguments> elementsThatTakeAPath() {
        List<Arguments> cases = new ArrayList<>();
        for (ChangelogText format : ChangelogText.values()) {
            for (boolean relativeToChangelogFile : new boolean[] {false, true}) {
                cases.add(Arguments.of(format, "property file",
                    ChangelogText.propertyFile("../outside/secret.properties",
                        relativeToChangelogFile), "secret.properties"));
                cases.add(Arguments.of(format, "include",
                    ChangelogText.include("../outside/other.xml", relativeToChangelogFile),
                    "other.xml"));
                cases.add(Arguments.of(format, "includeAll",
                    ChangelogText.includeAll("../outside/", relativeToChangelogFile),
                    "outside"));
            }
        }
        return cases.stream();
    }

    @ParameterizedTest(name = "{0} {1} relativeToChangelogFile={2}")
    @MethodSource("elementsThatTakeAPath")
    void pathThatLeavesTheProjectIsRefused(
            ChangelogText format, String element, ChangelogText.Element written, String named)
            throws Exception {
        Path master = format.write(project, List.of(written, ChangelogText.selectTheProperty()));

        String refusal = refusalOf(master);

        assertTrue(refusal.startsWith("refused to read '"), refusal);
        assertTrue(refusal.contains(named), refusal);
        assertTrue(refusal.contains("which is outside the project"), refusal);
        assertFalse(refusal.contains("\n"), refusal);
    }

    @ParameterizedTest(name = "{0} {1} relativeToChangelogFile={2}")
    @MethodSource("elementsThatTakeAPath")
    void fileBehindALinkedDirectoryThatLeavesTheProjectIsRefused(
            ChangelogText format, String element, ChangelogText.Element written, String named)
            throws Exception {
        Files.createSymbolicLink(project.resolve("linked"), outside);
        Path master = format.write(project,
            List.of(written.withPath(written.path.replace("../outside", "linked")),
                ChangelogText.selectTheProperty()));

        String refusal = refusalOf(master);

        assertTrue(refusal.contains("which is outside the project"), refusal);
    }

    static Stream<Arguments> elementsThatNameOneFile() {
        return elementsThatTakeAPath()
            .filter(arguments -> !"includeAll".equals(arguments.get()[1]));
    }

    @ParameterizedTest(name = "{0} {1} relativeToChangelogFile={2}")
    @MethodSource("elementsThatNameOneFile")
    void symbolicLinkToAFileOutsideTheProjectIsRefused(
            ChangelogText format, String element, ChangelogText.Element written, String named)
            throws Exception {
        String link = "linked-" + named;
        Files.createSymbolicLink(project.resolve(link), outside.resolve(named));
        Path master = format.write(project,
            List.of(written.withPath(link), ChangelogText.selectTheProperty()));

        String refusal = refusalOf(master);

        assertEquals("refused to read '" + link + "': it is " + outside.resolve(named)
            + ", which is outside the project: a file is read only under the working directory,"
            + " the directory of the config file when it holds the working directory,"
            + " migrations.paths and liquibase.search_paths",
            refusal);
    }

    @ParameterizedTest
    @MethodSource("formats")
    void includeAllOfADirectoryThatHoldsALinkToAChangelogOutsideIsRefused(ChangelogText format)
            throws Exception {
        Path changes = Files.createDirectories(project.resolve("changes"));
        Files.createSymbolicLink(changes.resolve("001.xml"), outside.resolve("other.xml"));
        Path master = format.write(project, List.of(ChangelogText.includeAll("changes/", false)));

        String refusal = refusalOf(master);

        assertTrue(refusal.startsWith("refused to read 'changes/001.xml': "), refusal);
    }

    @ParameterizedTest
    @MethodSource("formats")
    void includeAllOfADirectoryThatHoldsALinkedDirectoryOutsideIsRefused(ChangelogText format)
            throws Exception {
        Path changes = Files.createDirectories(project.resolve("changes"));
        Files.createSymbolicLink(changes.resolve("more"), outside);
        Path master = format.write(project, List.of(ChangelogText.includeAll("changes/", false)));

        String refusal = refusalOf(master);

        assertTrue(refusal.startsWith("refused to read 'changes/more': "), refusal);
        assertTrue(refusal.contains("which is outside the project"), refusal);
    }

    static Stream<ChangelogText> formats() {
        return Stream.of(ChangelogText.values());
    }

    @ParameterizedTest
    @MethodSource("formats")
    void propertyFileWithAnAbsolutePathOutsideTheProjectIsRefused(ChangelogText format)
            throws Exception {
        Path master = format.write(project, List.of(
            ChangelogText.propertyFile(outside.resolve("secret.properties").toString(), true),
            ChangelogText.selectTheProperty()));

        String refusal = refusalOf(master);

        assertTrue(refusal.contains("which is outside the project"), refusal);
    }

    @ParameterizedTest
    @MethodSource("formats")
    void includeWithAnAbsolutePathOutsideTheProjectIsNotRead(ChangelogText format)
            throws Exception {
        Path master = format.write(project, List.of(
            ChangelogText.include(outside.resolve("other.xml").toString(), false)));

        assertThrows(Exception.class, () -> LiquibaseBridge.processChangelog(master.toString()));
    }

    @ParameterizedTest
    @MethodSource("formats")
    void propertyFileInTheGitDirectoryIsRefused(ChangelogText format) throws Exception {
        Files.createDirectories(project.resolve(".git"));
        Files.writeString(project.resolve(".git/config"), "leaked=" + VALUE_OUTSIDE + "\n");
        Path master = format.write(project, List.of(
            ChangelogText.propertyFile(".git/config", false), ChangelogText.selectTheProperty()));

        String refusal = refusalOf(master);

        assertEquals("refused to read '.git/config': it is " + project.resolve(".git/config")
            + ", which is inside a .git directory", refusal);
    }

    @Test
    void gitDirectoryWrittenInAnotherLetterCaseIsRefusedToo() throws Exception {
        Files.createDirectories(project.resolve(".GIT"));
        Files.writeString(project.resolve(".GIT/config"), "leaked=" + VALUE_OUTSIDE + "\n");
        Path master = ChangelogText.XML.write(project, List.of(
            ChangelogText.propertyFile(".GIT/config", false), ChangelogText.selectTheProperty()));

        assertTrue(refusalOf(master).endsWith("which is inside a .git directory"));
    }

    @ParameterizedTest
    @MethodSource("formats")
    void environmentOfAProcessIsNotReadAsAPropertyFile(ChangelogText format) throws Exception {
        Path master = format.write(project, List.of(
            ChangelogText.propertyFile("/proc/self/environ", true),
            ChangelogText.selectTheProperty()));

        String refusal = refusalOf(master);

        assertTrue(refusal.startsWith("refused to read '"), refusal);
        assertTrue(refusal.endsWith(", which is under /proc"), refusal);
    }

    @Test
    void directoryNamedAsAPropertyFileIsRefused() throws Exception {
        Files.createDirectories(project.resolve("properties"));
        Path master = ChangelogText.XML.write(project, List.of(
            ChangelogText.propertyFile("properties", false), ChangelogText.selectTheProperty()));

        assertEquals("refused to read 'properties': it is not a regular file", refusalOf(master));
    }

    @Test
    void includeOfASymbolicLinkThatLeadsNowhereIsRefused() throws Exception {
        Files.createSymbolicLink(project.resolve("gone.xml"), project.resolve("no-such-file.xml"));
        Path master = ChangelogText.XML.write(project, List.of(
            ChangelogText.include("gone.xml", false).withErrorIfMissing(false)));

        assertTrue(Files.isSymbolicLink(project.resolve("gone.xml")));
        assertDoesNotReadOrRefuses(master);
    }

    /**
     * Liquibase asks whether the file exists before it opens it, and a link
     * that leads nowhere does not: the include is then a missing file, as it
     * was. What matters is that nothing is read.
     */
    private void assertDoesNotReadOrRefuses(Path master) {
        try {
            List<LiquibaseBridge.ChangesetEntry> entries =
                LiquibaseBridge.processChangelog(master.toString());
            assertTrue(entries.isEmpty(), "nothing can have been read");
        } catch (Exception e) {
            assertNotNull(e.getMessage());
        }
    }

    @Test
    void masterChangelogThatIsALinkToAFileOutsideTheProjectIsRefused() throws Exception {
        Path master = Files.createSymbolicLink(
            project.resolve("master.xml"), outside.resolve("other.xml"));

        String refusal = refusalOf(master);

        assertTrue(refusal.startsWith("refused to read 'master.xml': "), refusal);
    }

    @Test
    void pathThatLeavesASearchPathAndTheProjectIsRefused() throws Exception {
        Path resources = Files.createDirectories(project.resolve("src/main/resources"));
        Path master = ChangelogText.YAML.write(resources, List.of(
            ChangelogText.propertyFile("../../../../outside/secret.properties", false),
            ChangelogText.selectTheProperty()));

        Exception failure = assertThrows(Exception.class, () -> LiquibaseBridge.processChangelog(
            master.toString(), List.of(resources.toString())));

        String refusal = LiquibaseBridge.refusalIn(failure);
        assertNotNull(refusal, "not a refusal: " + failure);
        assertTrue(refusal.contains("which is outside the project"), refusal);
    }

    @Test
    void formattedSqlChangesetRecordedUnderAFileOutsideTheProjectHasTheLinesOfItsOwnFile()
            throws Exception {
        Files.writeString(outside.resolve("lines.sql"),
            "--liquibase formatted sql\n\n\n--changeset alice:probe\n\n\nSELECT 'guess';\n");
        Path master = project.resolve("master.sql");
        Files.writeString(master,
            "--liquibase formatted sql\n"
            + "--changeset alice:probe logicalFilePath:../outside/lines.sql\n"
            + "SELECT 'guess';\n");

        String stderr = stderrOf(() -> {
            List<LiquibaseBridge.ChangesetEntry> entries =
                LiquibaseBridge.processChangelog(master.toString());
            assertEquals(1, entries.size());
            assertEquals("master.sql", entries.get(0).xml_file);
            assertEquals(2, entries.get(0).xml_line);
            assertEquals("\nSELECT 'guess';", entries.get(0).sql);
        });

        assertEquals("", stderr);
    }

    @Test
    void fileOutsideTheProjectIsNotReadForLinesAndTheWarningSaysTheLinesAreNotKnown()
            throws Exception {
        Path lines = outside.resolve("lines.sql");
        Files.writeString(lines, "--liquibase formatted sql\n--changeset alice:probe\nSELECT 1;\n");
        ProjectFiles files = ProjectFiles.under(List.of(project));

        String stderr = stderrOf(() -> assertNull(files.readForLines(lines)));

        assertTrue(stderr.startsWith("Warning: refused to read '"), stderr);
        assertTrue(stderr.stripTrailing().endsWith(
            "; the lines of its changesets are not known"), stderr);
    }

    @Test
    void xmlChangesetRecordedUnderAFileOutsideTheProjectHasTheLineOfItsOwnFile() throws Exception {
        Files.writeString(outside.resolve("lines.xml"), "\n\n\n\n<changeSet id=\"probe\"/>\n");
        Path master = project.resolve("master.xml");
        Files.writeString(master, ChangelogText.XML_HEADER.replace(
                "<databaseChangeLog ", "<databaseChangeLog logicalFilePath=\"../outside/lines.xml\" ")
            + "    <changeSet id=\"probe\" author=\"alice\"><sql>SELECT 1</sql></changeSet>\n"
            + "</databaseChangeLog>\n");

        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(master.toString());

        assertEquals(1, entries.size());
        assertEquals("master.xml", entries.get(0).xml_file);
        assertEquals(6, entries.get(0).xml_line);
    }

    /** The schema that knows errorIfMissing on every element that takes a path. */
    static final String HEADER_OF_THE_LATEST_SCHEMA =
        ChangelogText.XML_HEADER.replace("dbchangelog-4.20.xsd", "dbchangelog-latest.xsd");

    /**
     * Elements that tell Liquibase to go on when their file is missing or
     * their directory is empty, each written to a place outside the project.
     */
    static Stream<Arguments> elementsLiquibaseGoesOnAfter() {
        return Stream.of(
            Arguments.of("include", "<include file=\"../outside/other.xml\""
                + " relativeToChangelogFile=\"true\" errorIfMissing=\"false\"/>"),
            Arguments.of("property file", "<property file=\"../outside/secret.properties\""
                + " relativeToChangelogFile=\"true\" errorIfMissing=\"false\"/>"),
            Arguments.of("includeAll of a directory with a link out of the project",
                "<includeAll path=\"linked/\" relativeToChangelogFile=\"true\""
                + " errorIfMissingOrEmpty=\"false\"/>"),
            Arguments.of("includeAll that leaves the project",
                "<includeAll path=\"../outside/\" relativeToChangelogFile=\"true\""
                + " errorIfMissingOrEmpty=\"false\"/>"));
    }

    @ParameterizedTest(name = "{0}")
    @MethodSource("elementsLiquibaseGoesOnAfter")
    void refusedFileFailsTheRunThoughTheElementLetsLiquibaseGoOnWithoutIt(
            String element, String written) throws Exception {
        Files.createDirectories(project.resolve("linked"));
        Files.createSymbolicLink(project.resolve("linked/out"), outside);
        Path master = project.resolve("master.xml");
        Files.writeString(master, HEADER_OF_THE_LATEST_SCHEMA + written + "\n"
            + "<changeSet id=\"1\" author=\"dev\"><sql>SELECT 1</sql></changeSet>\n"
            + "</databaseChangeLog>\n");

        String refusal = refusalOf(master);

        assertTrue(refusal.startsWith("refused to read '"), refusal);
        assertTrue(refusal.contains("which is outside the project"), refusal);
    }

    @Test
    void refusalIsTheFailureOfTheRunWhenLiquibaseFailsLaterForAnotherReason() throws Exception {
        Path master = project.resolve("master.xml");
        Files.writeString(master, HEADER_OF_THE_LATEST_SCHEMA
            + "<includeAll path=\"../outside/\" relativeToChangelogFile=\"true\""
            + " errorIfMissingOrEmpty=\"false\"/>\n"
            + "<include file=\"no-such-changelog.xml\" relativeToChangelogFile=\"true\"/>\n"
            + "</databaseChangeLog>\n");

        String refusal = refusalOf(master);

        assertTrue(refusal.startsWith("refused to read '"), refusal);
        assertTrue(refusal.contains("which is outside the project"), refusal);
    }

    private static String refusalOf(Path master) {
        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(master.toString()),
            "the changelog was read");
        String refusal = LiquibaseBridge.refusalIn(failure);
        assertNotNull(refusal, "not a refusal: " + failure);
        return refusal;
    }

    private interface Work {
        void run() throws Exception;
    }

    private static String stderrOf(Work work) throws Exception {
        PrintStream stderr = System.err;
        ByteArrayOutputStream captured = new ByteArrayOutputStream();
        System.setErr(new PrintStream(captured, true, StandardCharsets.UTF_8));
        try {
            work.run();
        } finally {
            System.setErr(stderr);
        }
        return captured.toString(StandardCharsets.UTF_8);
    }
}
