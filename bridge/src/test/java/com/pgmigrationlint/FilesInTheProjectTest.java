package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.Arguments;
import org.junit.jupiter.params.provider.CsvSource;
import org.junit.jupiter.params.provider.MethodSource;

import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.UncheckedIOException;
import java.nio.file.StandardCopyOption;
import liquibase.resource.Resource;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.NoSuchFileException;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.stream.Collectors;
import java.util.stream.Stream;
import java.util.zip.GZIPOutputStream;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * What a changelog may read stays readable: files of the project outside
 * the changelog's own directory, by a path with `..`, by an absolute path
 * and through symbolic links, up to the size limit. The project is the
 * directory given as --readable-root; the master changelog is two
 * directories below it.
 */
class FilesInTheProjectTest {

    private static final String VALUE_IN_THE_PROJECT = "value-of-a-file-in-the-project";
    private static final String TABLE_IN_THE_PROJECT = "table_of_a_changelog_in_the_project";
    private static final long SMALL_LIMIT = 4096;

    @TempDir
    Path directory;

    Path project;
    Path changelogs;
    Path shared;

    @BeforeEach
    void writeTheSharedFiles() throws Exception {
        project = Files.createDirectories(directory.toRealPath().resolve("project"));
        changelogs = Files.createDirectories(project.resolve("db/changelog"));
        shared = Files.createDirectories(project.resolve("db/shared"));
        Files.writeString(shared.resolve("shared.properties"),
            ChangelogText.PROPERTY + "=" + VALUE_IN_THE_PROJECT + "\n");
        Files.writeString(shared.resolve("other.xml"), ChangelogText.XML.of(
            List.of(ChangelogText.createTable(TABLE_IN_THE_PROJECT))));
    }

    private String sqlOf(Path master) throws Exception {
        return sqlOf(master, ProjectFiles.MAX_FILE_BYTES);
    }

    private String sqlOf(Path master, long maxFileBytes) throws Exception {
        return LiquibaseBridge.processChangelog(
                master.toString(), List.of(), Map.of(), List.of(project.toString()), maxFileBytes)
            .stream().map(entry -> entry.sql).collect(Collectors.joining("\n"));
    }

    private String refusalOf(Path master, long maxFileBytes) {
        Exception failure = assertThrows(Exception.class, () -> sqlOf(master, maxFileBytes));
        String refusal = LiquibaseBridge.refusalIn(failure);
        assertNotNull(refusal, "not a refusal: " + failure);
        return refusal;
    }

    /** Each element that takes a path, written to a file of db/shared, and what reading it shows. */
    static Stream<Arguments> elementsThatTakeAPath() {
        List<Arguments> cases = new ArrayList<>();
        for (ChangelogText format : ChangelogText.values()) {
            cases.add(Arguments.of(format, "property file",
                ChangelogText.propertyFile("../shared/shared.properties", true),
                VALUE_IN_THE_PROJECT));
            cases.add(Arguments.of(format, "include",
                ChangelogText.include("../shared/other.xml", true), TABLE_IN_THE_PROJECT));
            cases.add(Arguments.of(format, "includeAll",
                ChangelogText.includeAll("../shared/", true), TABLE_IN_THE_PROJECT));
        }
        return cases.stream();
    }

    @ParameterizedTest(name = "{0} {1}")
    @MethodSource("elementsThatTakeAPath")
    void pathWithParentDirectoriesThatStaysInTheProjectIsRead(
            ChangelogText format, String element, ChangelogText.Element written, String shown)
            throws Exception {
        Path master = format.write(changelogs,
            List.of(written, ChangelogText.selectTheProperty()));

        assertTrue(sqlOf(master).contains(shown));
    }

    @ParameterizedTest(name = "{0} {1}")
    @MethodSource("elementsThatTakeAPath")
    void fileBehindALinkedDirectoryOfTheProjectIsRead(
            ChangelogText format, String element, ChangelogText.Element written, String shown)
            throws Exception {
        Files.createSymbolicLink(changelogs.resolve("linked"), shared);
        Path master = format.write(changelogs,
            List.of(written.withPath(written.path.replace("../shared", "linked")),
                ChangelogText.selectTheProperty()));

        assertTrue(sqlOf(master).contains(shown));
    }

    @ParameterizedTest(name = "{0} {1}")
    @MethodSource("elementsThatTakeAPath")
    void symbolicLinkToAFileOfTheProjectIsRead(
            ChangelogText format, String element, ChangelogText.Element written, String shown)
            throws Exception {
        Path linked = Files.createDirectories(changelogs.resolve("links"));
        Files.createSymbolicLink(
            linked.resolve("shared.properties"), shared.resolve("shared.properties"));
        Files.createSymbolicLink(linked.resolve("other.xml"), shared.resolve("other.xml"));
        Path master = format.write(changelogs,
            List.of(written.withPath(written.path.replace("../shared", "links")),
                ChangelogText.selectTheProperty()));

        assertTrue(sqlOf(master).contains(shown));
    }

    @ParameterizedTest
    @MethodSource("formats")
    void propertyFileWithAnAbsolutePathInTheProjectIsRead(ChangelogText format) throws Exception {
        Path master = format.write(changelogs, List.of(
            ChangelogText.propertyFile(shared.resolve("shared.properties").toString(), true),
            ChangelogText.selectTheProperty()));

        assertTrue(sqlOf(master).contains(VALUE_IN_THE_PROJECT));
    }

    static Stream<ChangelogText> formats() {
        return Stream.of(ChangelogText.values());
    }

    @Test
    void formattedSqlChangelogBehindALinkInTheProjectIsReadWithItsLines() throws Exception {
        Files.writeString(shared.resolve("001.sql"),
            "--liquibase formatted sql\n\n--changeset alice:one\nCREATE TABLE "
            + TABLE_IN_THE_PROJECT + " (id integer);\n");
        Files.createSymbolicLink(changelogs.resolve("001.sql"), shared.resolve("001.sql"));
        Path master = ChangelogText.XML.write(changelogs,
            List.of(ChangelogText.include("001.sql", false)));

        List<LiquibaseBridge.ChangesetEntry> entries = LiquibaseBridge.processChangelog(
            master.toString(), List.of(), Map.of(), List.of(project.toString()));

        assertEquals(1, entries.size());
        assertEquals(3, entries.get(0).xml_line);
    }

    @Test
    void includeAllPassesOverAGitDirectoryInTheTreeItWalks() throws Exception {
        Path tree = Files.createDirectories(project.resolve("tree"));
        Files.createDirectories(tree.resolve(".git/refs"));
        Files.writeString(tree.resolve(".git/refs/000.xml"), "not a changelog");
        Files.createDirectories(tree.resolve("changes"));
        Files.copy(shared.resolve("other.xml"), tree.resolve("changes/001.xml"));
        Path master = ChangelogText.XML.write(project,
            List.of(ChangelogText.includeAll("tree/", false)));

        assertTrue(sqlOf(master).contains(TABLE_IN_THE_PROJECT));
    }

    @Test
    void withoutReadableRootsTheChangelogDirectoryAndTheWorkingDirectoryAreTheProject()
            throws Exception {
        Path master = ChangelogText.XML.write(changelogs, List.of(
            ChangelogText.propertyFile("../shared/shared.properties", true),
            ChangelogText.selectTheProperty()));

        Exception failure = assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(master.toString()));

        assertNotNull(LiquibaseBridge.refusalIn(failure), "not a refusal: " + failure);
    }

    @Test
    void onlyTheReadableRootsAreTheProjectWhenTheyAreGiven() throws Exception {
        Path master = ChangelogText.XML.write(changelogs,
            List.of(ChangelogText.createTable("orders")));

        Exception failure = assertThrows(Exception.class, () -> LiquibaseBridge.processChangelog(
            master.toString(), List.of(), Map.of(), List.of(shared.toString())));

        String refusal = LiquibaseBridge.refusalIn(failure);
        assertNotNull(refusal, "not a refusal: " + failure);
        assertTrue(refusal.startsWith("refused to read 'master.xml': "), refusal);
    }

    @Test
    void readableRootIsAnArgumentThatMayBeGivenSeveralTimes() {
        LiquibaseBridge.Arguments arguments = LiquibaseBridge.Arguments.parse(new String[] {
            "--changelog", "master.xml", "--readable-root", "/work/repo",
            "--readable-root", "/work/shared"});

        assertEquals(List.of("/work/repo", "/work/shared"), arguments.readableRoots);
    }

    private static String xmlChangelogOfSize(long byteCount) {
        String changelog = ChangelogText.XML.of(List.of(ChangelogText.createTable("padded")));
        String padding = "<!-- -->\n";
        StringBuilder padded = new StringBuilder(changelog.replace(
            "</databaseChangeLog>\n", ""));
        while (padded.length() + "</databaseChangeLog>\n".length() < byteCount) {
            padded.append(padded.length() + "</databaseChangeLog>\n".length() + padding.length()
                <= byteCount ? padding : " ");
        }
        return padded + "</databaseChangeLog>\n";
    }

    @Test
    void includedChangelogOfExactlyTheSizeLimitIsRead() throws Exception {
        Files.writeString(changelogs.resolve("at-the-limit.xml"), xmlChangelogOfSize(SMALL_LIMIT));
        Path master = ChangelogText.XML.write(changelogs,
            List.of(ChangelogText.include("at-the-limit.xml", false)));

        assertEquals(SMALL_LIMIT, Files.size(changelogs.resolve("at-the-limit.xml")));
        assertTrue(sqlOf(master, SMALL_LIMIT).contains("CREATE TABLE padded"));
    }

    @ParameterizedTest
    @MethodSource("formats")
    void includedChangelogOneByteOverTheSizeLimitIsRefused(ChangelogText format)
            throws Exception {
        Files.writeString(changelogs.resolve("over-the-limit.xml"),
            xmlChangelogOfSize(SMALL_LIMIT + 1));
        Path master = format.write(changelogs,
            List.of(ChangelogText.include("over-the-limit.xml", false)));

        assertEquals(SMALL_LIMIT + 1, Files.size(changelogs.resolve("over-the-limit.xml")));
        assertEquals("refused to read 'over-the-limit.xml': it is larger than 4096 bytes",
            refusalOf(master, SMALL_LIMIT));
    }

    @Test
    void propertyFileOverTheSizeLimitIsRefused() throws Exception {
        Files.writeString(changelogs.resolve("large.properties"),
            ChangelogText.PROPERTY + "=" + "v".repeat((int) SMALL_LIMIT) + "\n");
        Path master = ChangelogText.XML.write(changelogs, List.of(
            ChangelogText.propertyFile("large.properties", false),
            ChangelogText.selectTheProperty()));

        assertEquals("refused to read 'large.properties': it is larger than 4096 bytes",
            refusalOf(master, SMALL_LIMIT));
    }

    @Test
    void compressedPropertyFileThatUnpacksToMoreThanTheSizeLimitIsRefused() throws Exception {
        Path compressed = changelogs.resolve("packed.properties.gz");
        try (OutputStream packed = new GZIPOutputStream(Files.newOutputStream(compressed))) {
            packed.write((ChangelogText.PROPERTY + "=" + "v".repeat(64 * 1024) + "\n")
                .getBytes(StandardCharsets.UTF_8));
        }
        Path master = ChangelogText.XML.write(changelogs, List.of(
            ChangelogText.propertyFile("packed.properties.gz", false),
            ChangelogText.selectTheProperty()));

        assertTrue(Files.size(compressed) < SMALL_LIMIT, "the packed file is under the limit");
        assertEquals("refused to read 'packed.properties.gz': it is larger than 4096 bytes",
            refusalOf(master, SMALL_LIMIT));
    }

    @Test
    void fileNamedByAnXmlEntityIsNotRead() throws Exception {
        Files.writeString(changelogs.resolve("entity.txt"), VALUE_IN_THE_PROJECT);
        Path master = changelogs.resolve("master.xml");
        Files.writeString(master,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
            + "<!DOCTYPE databaseChangeLog [<!ENTITY fromAFile SYSTEM \""
            + changelogs.resolve("entity.txt").toUri() + "\">]>\n"
            + ChangelogText.XML_HEADER.replace("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n", "")
            + "    <changeSet id=\"entity\" author=\"alice\">\n"
            + "        <sql>SELECT '&fromAFile;'</sql>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");

        assertThrows(Exception.class, () -> sqlOf(master));
    }

    @ParameterizedTest
    @CsvSource({
        "/proc/self/environ, /proc",
        "/proc/1/environ, /proc",
        "/sys/kernel/notes, /sys",
        "/dev/stdin, /dev",
    })
    void placeInASystemDirectoryIsRefusedEvenWhenARootHoldsIt(String file, String directory) {
        ProjectFiles wholeFileSystem = ProjectFiles.under(List.of(Path.of("/")));

        ProjectFiles.RefusedPlace refusal = wholeFileSystem.refusalOfPlace(Path.of(file));

        assertNotNull(refusal);
        assertEquals("it is " + file + ", which is under " + directory, refusal.detail);
    }

    @ParameterizedTest
    @CsvSource({
        ".git/config, true",
        ".GIT/config, true",
        ".Git/config, true",
        "vendor/module/.git/config, true",
        ".gitignore, false",
        ".github/workflows/lint.yml, false",
        "git/config, false",
    })
    void fileIsRefusedForAGitDirectoryAboveItInAnyLetterCase(String file, boolean isRefused) {
        ProjectFiles files = ProjectFiles.under(List.of(project));

        ProjectFiles.RefusedPlace refusal = files.refusalOfPlace(project.resolve(file));

        assertEquals(isRefused, refusal != null);
    }

    @Test
    void fileUnderARootThatLiesInAGitDirectoryIsRefused() throws Exception {
        Path hooks = Files.createDirectories(project.resolve(".git/hooks"));
        Files.writeString(hooks.resolve("001.sql"), "SELECT 1;");
        ProjectFiles files = ProjectFiles.under(List.of(hooks));

        ProjectFiles.RefusedFileException refusal = assertThrows(
            ProjectFiles.RefusedFileException.class,
            () -> files.open(hooks.resolve("001.sql"), "001.sql"));

        assertEquals("refused to read '001.sql': it is " + hooks.resolve("001.sql")
            + ", which is inside a .git directory", refusal.getMessage());
    }

    @Test
    void fileWhoseDirectoryBecameALinkOutOfTheProjectAfterItWasCheckedIsRefused()
            throws Exception {
        Path outside = Files.createDirectories(project.resolveSibling("outside"));
        ProjectFiles files = ProjectFiles.under(List.of(project));
        files.betweenCheckAndOpen = () -> {
            try {
                Files.move(shared, outside.resolve("shared"));
                Files.createSymbolicLink(shared, outside.resolve("shared"));
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
        };

        ProjectFiles.RefusedFileException refusal = assertThrows(
            ProjectFiles.RefusedFileException.class,
            () -> files.open(shared.resolve("shared.properties"), "shared.properties"));

        assertEquals("refused to read 'shared.properties': it was replaced by another file"
            + " while it was being opened", refusal.getMessage());
    }

    @Test
    void fileReplacedByAnotherFileOfTheProjectAfterItWasCheckedIsRefused() throws Exception {
        ProjectFiles files = ProjectFiles.under(List.of(project));
        files.betweenCheckAndOpen = () -> {
            try {
                Files.move(shared.resolve("other.xml"), shared.resolve("shared.properties"),
                    StandardCopyOption.REPLACE_EXISTING);
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
        };

        ProjectFiles.RefusedFileException refusal = assertThrows(
            ProjectFiles.RefusedFileException.class,
            () -> files.open(shared.resolve("shared.properties"), "shared.properties"));

        assertEquals(ProjectFiles.Reason.REPLACED_WHILE_OPENING, refusal.reason);
    }

    @Test
    void linkPutInPlaceOfTheFileWhileItIsOpenedIsNotFollowedThoughTheFileIsBackForTheSecondLook()
            throws Exception {
        Path outside = Files.createDirectories(project.resolveSibling("outside"));
        Files.writeString(outside.resolve("secret.properties"), "leaked=value-outside\n");
        Path file = shared.resolve("shared.properties");
        Path aside = shared.resolve("aside.properties");
        Path link = shared.resolve("link.properties");
        ProjectFiles files = ProjectFiles.under(List.of(project));
        files.betweenCheckAndOpen = () -> {
            try {
                Files.move(file, aside);
                Files.createSymbolicLink(file, outside.resolve("secret.properties"));
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
        };
        files.betweenOpenAndSecondCheck = () -> {
            try {
                Files.move(file, link);
                Files.move(aside, file);
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
        };

        ProjectFiles.RefusedFileException refusal = assertThrows(
            ProjectFiles.RefusedFileException.class,
            () -> files.open(file, "shared.properties"));

        assertEquals(ProjectFiles.Reason.REPLACED_WHILE_OPENING, refusal.reason);
    }

    @Test
    void resourceResolvedFromAFileOfTheProjectToAFileOutsideIsRefused() throws Exception {
        Path outside = Files.createDirectories(project.resolveSibling("outside"));
        Files.writeString(outside.resolve("secret.properties"), "leaked=value-outside\n");
        ProjectFiles files = ProjectFiles.under(List.of(project));
        Resource found = new ProjectResourceAccessor(project, files)
            .getAll("db/shared/shared.properties").get(0);

        Resource resolved = found.resolve("../../../../outside/secret.properties");

        ProjectFiles.RefusedFileException refusal = assertThrows(
            ProjectFiles.RefusedFileException.class, resolved::openInputStream);
        assertEquals(ProjectFiles.Reason.OUTSIDE_THE_PROJECT, refusal.reason);
    }

    @Test
    void resourceResolvedFromAFileOfTheProjectToAnotherFileOfTheProjectIsRead() throws Exception {
        ProjectFiles files = ProjectFiles.under(List.of(project));
        Resource found = new ProjectResourceAccessor(project, files)
            .getAll("db/shared/shared.properties").get(0);

        Resource resolved = found.resolve("../other.xml");

        try (InputStream stream = resolved.openInputStream()) {
            assertTrue(new String(stream.readAllBytes(), StandardCharsets.UTF_8)
                .contains(TABLE_IN_THE_PROJECT));
        }
    }

    @Test
    void bytesThatAreSkippedCountTowardTheSizeLimit() {
        ProjectFiles files = ProjectFiles.under(List.of(project)).withMaxFileBytes(8);
        InputStream stream = files.upToTheLimit(new ByteArrayInputStream(new byte[64]), "big.xml");

        ProjectFiles.RefusedFileException refusal = assertThrows(
            ProjectFiles.RefusedFileException.class, () -> stream.skip(32));

        assertEquals("refused to read 'big.xml': it is larger than 8 bytes", refusal.getMessage());
    }

    @Test
    void noMoreThanTheSizeLimitAndOneByteIsAskedOfTheFile() {
        ProjectFiles files = ProjectFiles.under(List.of(project)).withMaxFileBytes(8);
        ByteArrayInputStream content = new ByteArrayInputStream(new byte[64]);
        InputStream stream = files.upToTheLimit(content, "big.xml");

        assertThrows(ProjectFiles.RefusedFileException.class, () -> stream.read(new byte[32]));

        assertEquals(64 - 9, content.available());
    }

    @Test
    void symbolicLinkThatLeadsNowhereIsRefused() throws Exception {
        Path link = Files.createSymbolicLink(
            changelogs.resolve("gone.xml"), changelogs.resolve("no-such-file.xml"));
        ProjectFiles files = ProjectFiles.under(List.of(project));

        ProjectFiles.RefusedFileException refusal = assertThrows(
            ProjectFiles.RefusedFileException.class, () -> files.open(link, "gone.xml"));

        assertEquals("refused to read 'gone.xml': it is a symbolic link that leads to no file",
            refusal.getMessage());
        assertEquals(refusal, files.firstRefusal());
    }

    @Test
    void fileThatDoesNotExistIsMissingAndNotRefused() {
        ProjectFiles files = ProjectFiles.under(List.of(project));

        assertThrows(NoSuchFileException.class,
            () -> files.open(changelogs.resolve("no-such-file.xml"), "no-such-file.xml"));
        assertNull(files.firstRefusal());
    }

    @Test
    void sizeLimitIsNamedInMebibytes() throws Exception {
        Files.writeString(changelogs.resolve("two-mebibytes.sql"), "-".repeat(2 * 1024 * 1024 + 1));
        ProjectFiles files = ProjectFiles.under(List.of(project)).withMaxFileBytes(2 * 1024 * 1024);

        ProjectFiles.RefusedFileException refusal = assertThrows(
            ProjectFiles.RefusedFileException.class,
            () -> files.open(changelogs.resolve("two-mebibytes.sql"), "two-mebibytes.sql")
                .readAllBytes());

        assertEquals("refused to read 'two-mebibytes.sql': it is larger than 2 MiB",
            refusal.getMessage());
    }

    @Test
    void theSizeLimitIs64Mebibytes() {
        assertEquals(64L * 1024 * 1024, ProjectFiles.MAX_FILE_BYTES);
    }

    private Path directoryIncludedWith(String name, String content) throws Exception {
        Path included = Files.createDirectories(changelogs.resolve("included"));
        Files.writeString(included.resolve(name), content);
        Files.writeString(changelogs.resolve("master.xml"), ChangelogText.XML_HEADER
            + "    <includeAll path=\"included\" relativeToChangelogFile=\"true\"/>\n"
            + "</databaseChangeLog>\n");
        return changelogs.resolve("master.xml");
    }

    private static final String FORMATTED_SQL =
        "--liquibase formatted sql\n\n--changeset dev:1\nCREATE TABLE in_the_file (id bigint);\n";
    private static final String XML = ChangelogText.XML_HEADER
        + "    <changeSet id=\"1\" author=\"dev\"><sql>CREATE TABLE in_the_file (id bigint);</sql>"
        + "</changeSet>\n</databaseChangeLog>\n";

    private boolean liquibaseReadsFromAnIncludeAll(String name, String content) throws Exception {
        Path master = directoryIncludedWith(name, content);
        try {
            return LiquibaseBridge.processChangelog(
                    master.toString(), List.of(), Map.of(), List.of(project.toString()))
                .stream().anyMatch(entry -> entry.sql.contains("in_the_file"));
        } catch (Exception e) {
            return true;
        }
    }

    @ParameterizedTest
    @CsvSource({
        "a.xml", "a.XML", "a.myxml", "axml", "aXML", "b.yaml", "b.Yml", "c.json", "c.JSON"})
    void fileThatLiquibaseReadsFromAnIncludeAllByItsNameIsOneAnIncludeAllReads(String name)
            throws Exception {
        assertTrue(liquibaseReadsFromAnIncludeAll(name, name.toLowerCase().endsWith("xml")
            ? XML : "not a changelog of that format: {"));
        assertTrue(ProjectResourceAccessor.isReadByAnIncludeAll(name));
    }

    @ParameterizedTest
    @CsvSource({"d.sql", "d.SQL"})
    void formattedSqlThatLiquibaseReadsFromAnIncludeAllIsOneAnIncludeAllReads(String name)
            throws Exception {
        assertTrue(liquibaseReadsFromAnIncludeAll(name, FORMATTED_SQL));
        assertTrue(ProjectResourceAccessor.isReadByAnIncludeAll(name));
    }

    @ParameterizedTest
    @CsvSource({
        "README.md", "notes.txt", "LICENSE", "d.sql.bak", "a.xml.gz", "sql", "dsql", "d.pgsql",
        "yaml", "ayml", "json", ".xmlx"})
    void fileThatLiquibasePassesOverInAnIncludeAllIsNotOneAnIncludeAllReads(String name)
            throws Exception {
        assertEquals(false, liquibaseReadsFromAnIncludeAll(name, FORMATTED_SQL));
        assertEquals(false, liquibaseReadsFromAnIncludeAll(name, XML));
        assertEquals(false, ProjectResourceAccessor.isReadByAnIncludeAll(name));
    }
}
