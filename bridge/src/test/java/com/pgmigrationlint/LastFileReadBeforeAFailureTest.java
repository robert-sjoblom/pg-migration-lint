package com.pgmigrationlint;

import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.Arguments;
import org.junit.jupiter.params.provider.MethodSource;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.stream.Stream;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertThrows;

/**
 * When a changelog fails to parse, one line on stderr names the last file
 * the bridge read, as Liquibase's message often names none.
 */
class LastFileReadBeforeAFailureTest {

    @TempDir
    Path directory;

    private static String xmlWith(String elements) {
        return ChangelogText.XML_HEADER + elements + "</databaseChangeLog>\n";
    }

    private static String formattedSqlThatCreates(String table) {
        return "--liquibase formatted sql\n\n--changeset dev:" + table + "\n"
            + "CREATE TABLE " + table + " (id bigint PRIMARY KEY);\n";
    }

    private Path masterThatIncludesAllWithSecondFile(String fileName, String content)
            throws IOException {
        Path project = directory.toRealPath().resolve("project");
        Files.createDirectories(project.resolve("changes"));
        Files.writeString(project.resolve("changes/001.sql"), formattedSqlThatCreates("first"));
        Files.writeString(project.resolve("changes/" + fileName), content);
        Files.writeString(project.resolve("changes/003.sql"), formattedSqlThatCreates("third"));
        Path master = project.resolve("master.xml");
        Files.writeString(master,
            xmlWith("    <includeAll path=\"changes\" relativeToChangelogFile=\"true\"/>\n"));
        return master;
    }

    private static List<String> linesNamingTheLastFileRead(String stderr) {
        return stderr.lines()
            .filter(line -> line.startsWith(LiquibaseBridge.LAST_FILE_READ_LINE_START))
            .toList();
    }

    static Stream<Arguments> secondFilesThatFailToParse() {
        return Stream.of(
            Arguments.of("002.yaml", "foo: bar\n"),
            Arguments.of("002.sql", "--liquibase formatted sql\n\n--changeset dev:second\n"
                + "--preconditions onFail:WAT\nCREATE TABLE second (id bigint);\n"),
            Arguments.of("002.xml", xmlWith("    <property file=\"nope.properties\"/>\n")),
            Arguments.of("002.xml", xmlWith("    <includeAll path=\"nodir\"/>\n")),
            Arguments.of("002.xml", xmlWith("    <include file=\"absent.xml\"/>\n")),
            Arguments.of("002.xml", "<databaseChangeLog><changeSet></databaseChangeLog>\n"));
    }

    @ParameterizedTest
    @MethodSource("secondFilesThatFailToParse")
    void fileOfAnIncludeAllThatFailsToParseIsNamedOnStderr(String fileName, String content)
            throws Exception {
        Path master = masterThatIncludesAllWithSecondFile(fileName, content);

        String stderr = Stderr.writtenBy(() -> assertThrows(Exception.class,
            () -> LiquibaseBridge.processChangelog(master.toString())));

        assertEquals(
            List.of("Last file read before the failure: changes/" + fileName),
            linesNamingTheLastFileRead(stderr), stderr);
    }

    @Test
    void changelogThatIsReadNamesNoLastFileOnStderr() throws Exception {
        Path master = masterThatIncludesAllWithSecondFile(
            "002.sql", formattedSqlThatCreates("second"));

        BridgeRun run = BridgeRun.of(master);

        assertEquals(3, run.entries.size(), run.stderr);
        assertEquals("", run.stderr);
    }

    @Test
    void refusedFileIsNamedByItsRefusalAlone() throws Exception {
        Files.writeString(directory.resolve("outside-the-project.xml"), xmlWith(""));
        Path master = masterThatIncludesAllWithSecondFile("002.xml", xmlWith(
            "    <include file=\"../../outside-the-project.xml\""
            + " relativeToChangelogFile=\"true\"/>\n"));

        String stderr = Stderr.writtenBy(() -> assertNotNull(
            LiquibaseBridge.refusalIn(assertThrows(Exception.class,
                () -> LiquibaseBridge.processChangelog(master.toString())))));

        assertFalse(stderr.contains(LiquibaseBridge.LAST_FILE_READ_LINE_START), stderr);
    }
}
