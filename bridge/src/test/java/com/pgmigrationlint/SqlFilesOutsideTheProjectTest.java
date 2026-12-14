package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.Arguments;
import org.junit.jupiter.params.provider.MethodSource;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.stream.Stream;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * The file a sqlFile, createProcedure or createView change names is read
 * under the rules of every other file of a changelog: a path that leaves
 * the project, by `..`, by an absolute path or through a symbolic link,
 * and a path into a `.git` directory or /proc, fails the run and names the
 * file. Nothing of such a file is emitted.
 */
class SqlFilesOutsideTheProjectTest {

    @TempDir
    Path directory;

    Path project;
    Path outside;

    @BeforeEach
    void writeTheFileOutsideTheProject() throws Exception {
        project = Files.createDirectories(directory.toRealPath().resolve("project"));
        outside = Files.createDirectories(directory.toRealPath().resolve("outside"));
        Files.writeString(outside.resolve("secret.sql"), "SELECT 'outside-the-project';\n");
    }

    /** One of the three changes, written with the path and relativeToChangelogFile. */
    enum ChangeWithAPath {
        SQL_FILE("<sqlFile path=\"%s\" relativeToChangelogFile=\"%s\"/>"),
        CREATE_PROCEDURE("<createProcedure path=\"%s\" relativeToChangelogFile=\"%s\"/>"),
        CREATE_VIEW("<createView viewName=\"leak\" path=\"%s\" relativeToChangelogFile=\"%s\"/>");

        final String xml;

        ChangeWithAPath(String xml) {
            this.xml = xml;
        }
    }

    static Stream<Arguments> changesThatTakeAPath() {
        List<Arguments> cases = new ArrayList<>();
        for (ChangeWithAPath change : ChangeWithAPath.values()) {
            cases.add(Arguments.of(change, false));
            cases.add(Arguments.of(change, true));
        }
        return cases.stream();
    }

    private Path changelogWith(ChangeWithAPath change, String path, boolean relativeToChangelogFile)
            throws Exception {
        Path changelog = project.resolve("changelog.xml");
        Files.writeString(changelog, ChangelogText.XML_HEADER
            + "    <changeSet id=\"read-a-file\" author=\"mallory\">\n"
            + "        <createTable tableName=\"beside\">\n"
            + "            <column name=\"id\" type=\"int\"/>\n"
            + "        </createTable>\n"
            + "        " + String.format(change.xml, path, relativeToChangelogFile) + "\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");
        return changelog;
    }

    private static String refusalOf(Path changelog) {
        return refusalOf(changelog, ProjectFiles.MAX_FILE_BYTES);
    }

    private static String refusalOf(Path changelog, long maxFileBytes) {
        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(
                changelog.toString(), List.of(), Map.of(), List.of(), maxFileBytes),
            "the changelog was read");
        String refusal = LiquibaseBridge.refusalIn(failure);
        assertNotNull(refusal, "not a refusal: " + failure);
        return refusal;
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void pathThatLeavesTheProjectIsRefused(ChangeWithAPath change, boolean relative)
            throws Exception {
        String refusal = refusalOf(changelogWith(change, "../outside/secret.sql", relative));

        assertTrue(refusal.startsWith("refused to read '"), refusal);
        assertTrue(refusal.contains("secret.sql': it is " + outside.resolve("secret.sql")
            + ", which is outside the project"), refusal);
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void absolutePathOutsideTheProjectIsNotRead(ChangeWithAPath change, boolean relative)
            throws Exception {
        Path changelog =
            changelogWith(change, outside.resolve("secret.sql").toString(), relative);

        assertNothingOfTheFileOutsideIsEmitted(changelog, relative);
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void fileUrlOfAFileOutsideTheProjectIsAFileNotFound(ChangeWithAPath change, boolean relative)
            throws Exception {
        Path changelog =
            changelogWith(change, outside.resolve("secret.sql").toUri().toString(), relative);

        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(changelog.toString());

        assertEquals(1, entries.size());
        assertEquals("CREATE TABLE beside (id INTEGER);", entries.get(0).sql);
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void pathThatLeavesTheProjectForAFileThatDoesNotExistIsAFileNotFound(
            ChangeWithAPath change, boolean relative) throws Exception {
        Path changelog = changelogWith(change, "../outside/no-such-file.sql", relative);

        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(changelog.toString());

        assertEquals(1, entries.size());
        assertEquals("CREATE TABLE beside (id INTEGER);", entries.get(0).sql);
    }

    /**
     * Liquibase looks an absolute path up under the resource root unless
     * the path is relative to the changelog file, so it is a file that is
     * not found there, and the change is skipped. Relative to the
     * changelog file it names the file itself, which is refused.
     */
    private void assertNothingOfTheFileOutsideIsEmitted(Path changelog, boolean relative)
            throws Exception {
        if (relative) {
            assertTrue(refusalOf(changelog).contains("which is outside the project"));
            return;
        }
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(changelog.toString());
        assertEquals(1, entries.size());
        assertEquals("CREATE TABLE beside (id INTEGER);", entries.get(0).sql);
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void symbolicLinkToAFileOutsideTheProjectIsRefused(ChangeWithAPath change, boolean relative)
            throws Exception {
        Files.createSymbolicLink(project.resolve("linked.sql"), outside.resolve("secret.sql"));

        String refusal = refusalOf(changelogWith(change, "linked.sql", relative));

        assertEquals("refused to read 'linked.sql': it is " + outside.resolve("secret.sql")
            + ", which is outside the project: a file is read only under the working directory,"
            + " the directory of the config file when it holds the working directory,"
            + " migrations.paths and liquibase.search_paths",
            refusal);
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void fileBehindALinkedDirectoryThatLeavesTheProjectIsRefused(
            ChangeWithAPath change, boolean relative) throws Exception {
        Files.createSymbolicLink(project.resolve("linked"), outside);

        String refusal = refusalOf(changelogWith(change, "linked/secret.sql", relative));

        assertTrue(refusal.contains("which is outside the project"), refusal);
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void fileInTheGitDirectoryIsRefused(ChangeWithAPath change, boolean relative)
            throws Exception {
        Files.createDirectories(project.resolve(".git"));
        Files.writeString(project.resolve(".git/config"), "SELECT 'a-token';\n");

        String refusal = refusalOf(changelogWith(change, ".git/config", relative));

        assertEquals("refused to read '.git/config': it is " + project.resolve(".git/config")
            + ", which is inside a .git directory", refusal);
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void environmentOfTheProcessIsNotReadAsSql(ChangeWithAPath change, boolean relative)
            throws Exception {
        Path changelog = changelogWith(change, "/proc/self/environ", relative);

        if (relative) {
            assertTrue(refusalOf(changelog).endsWith(", which is under /proc"));
        } else {
            assertNothingOfTheFileOutsideIsEmitted(changelog, false);
        }
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void directoryNamedAsTheFileIsRefused(ChangeWithAPath change, boolean relative)
            throws Exception {
        Files.createDirectories(project.resolve("scripts"));

        assertEquals("refused to read 'scripts': it is not a regular file",
            refusalOf(changelogWith(change, "scripts", relative)));
    }

    @ParameterizedTest(name = "{0} relativeToChangelogFile={1}")
    @MethodSource("changesThatTakeAPath")
    void fileLargerThanTheSizeLimitIsRefused(ChangeWithAPath change, boolean relative)
            throws Exception {
        Files.writeString(project.resolve("large.sql"), "SELECT 1;\n".repeat(200));

        String refusal = refusalOf(changelogWith(change, "large.sql", relative), 1024);

        assertEquals("refused to read 'large.sql': it is larger than 1024 bytes", refusal);
    }
}
