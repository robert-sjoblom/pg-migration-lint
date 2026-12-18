package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeAll;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.condition.EnabledOnOs;
import org.junit.jupiter.api.condition.OS;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.Arguments;
import org.junit.jupiter.params.provider.MethodSource;
import org.junit.jupiter.params.provider.ValueSource;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.TimeUnit;
import java.util.regex.Pattern;
import java.util.stream.Stream;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * The bridge writes UTF-8 whatever the locale and the default charset of
 * its JVM, and refuses the file names it cannot read under a locale that
 * is not UTF-8. Each test starts the bridge as a program of its own, under
 * the locale and the JVM options it names, so none depends on the locale
 * the tests run under.
 */
class Utf8UnderEveryLocaleTest {

    private static final Map<String, String> UTF_8_LOCALE = Map.of("LC_ALL", "C.UTF-8");
    private static final Map<String, String> POSIX_LOCALE = Map.of("LC_ALL", "POSIX");
    private static final List<String> NO_OPTIONS = List.of();

    private static final String NEEDS_LOCALEDEF =
        "the tests under an ISO-8859-1 locale compile it with localedef, from the locale"
        + " en_US and the charmap ISO-8859-1 (on Debian and Ubuntu, the package locales)";

    private static final String MISSING_FILE_NAMED_OUTSIDE_ASCII = "saknas-åäö.xml";

    @TempDir
    static Path project;

    private static Run underAUtf8Locale;

    /**
     * The environment of an ISO-8859-1 locale that localedef compiled into
     * the project directory.
     */
    private static Map<String, String> singleByteLocale;

    /** What a run of the bridge wrote, and its exit status. */
    private static final class Run {
        final String startedWith;
        final int exitStatus;
        final byte[] stdout;
        final byte[] stderr;

        Run(String startedWith, int exitStatus, byte[] stdout, byte[] stderr) {
            this.startedWith = startedWith;
            this.exitStatus = exitStatus;
            this.stdout = stdout;
            this.stderr = stderr;
        }

        @Override
        public String toString() {
            return startedWith;
        }

        String stdoutAsUtf8() {
            return decodedAsUtf8(stdout);
        }

        String stderrAsUtf8() {
            return decodedAsUtf8(stderr);
        }

        private static String decodedAsUtf8(byte[] bytes) {
            try {
                return StandardCharsets.UTF_8.newDecoder()
                    .onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT)
                    .decode(ByteBuffer.wrap(bytes))
                    .toString();
            } catch (CharacterCodingException e) {
                throw new AssertionError("not UTF-8: "
                    + new String(bytes, StandardCharsets.ISO_8859_1), e);
            }
        }
    }

    private static Run started(
            String startedWith, Map<String, String> environment, List<String> command)
            throws IOException, InterruptedException {
        Path stdout = Files.createTempFile(project, "stdout", ".bytes");
        Path stderr = Files.createTempFile(project, "stderr", ".bytes");
        ProcessBuilder builder = new ProcessBuilder(command)
            .directory(project.toFile())
            .redirectOutput(stdout.toFile())
            .redirectError(stderr.toFile());
        builder.environment().keySet().removeIf(name -> name.startsWith("LC_")
            || name.startsWith("LIQUIBASE_")
            || List.of("LANG", "LANGUAGE", "LOCPATH", "JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS",
                "_JAVA_OPTIONS").contains(name));
        builder.environment().putAll(environment);
        Process process = builder.start();
        assertTrue(process.waitFor(5, TimeUnit.MINUTES), "the program did not exit");
        return new Run(startedWith,
            process.exitValue(), Files.readAllBytes(stdout), Files.readAllBytes(stderr));
    }

    private static String javaProgram() {
        return Path.of(System.getProperty("java.home"), "bin", "java").toString();
    }

    private static String classPath() {
        return System.getProperty(
            "surefire.test.class.path", System.getProperty("java.class.path"));
    }

    private static Run java(
            Map<String, String> environment, List<String> jvmOptions, String mainClass,
            String... arguments)
            throws IOException, InterruptedException {
        List<String> command = new ArrayList<>();
        command.add(javaProgram());
        command.addAll(jvmOptions);
        command.add("-cp");
        command.add(classPath());
        command.add(mainClass);
        command.addAll(List.of(arguments));
        return started(environment + " " + jvmOptions, environment, command);
    }

    private static Run bridge(
            Map<String, String> environment, List<String> jvmOptions, String... arguments)
            throws IOException, InterruptedException {
        return java(environment, jvmOptions, LiquibaseBridge.class.getName(), arguments);
    }

    /**
     * The text as a printf format of sh that prints its UTF-8 bytes, in
     * ASCII: a JVM under a POSIX locale cannot pass a path outside ASCII to
     * a program it starts, a shell can.
     */
    private static String asPrintfFormat(String text) {
        StringBuilder format = new StringBuilder();
        for (byte value : text.getBytes(StandardCharsets.UTF_8)) {
            if (value < 0 || value == '\\' || value == '%' || value == '\'') {
                format.append(String.format("\\%03o", value & 0xFF));
            } else {
                format.append((char) value);
            }
        }
        return format.toString();
    }

    /**
     * Starts the bridge from a shell, in the directory and with the
     * changelog argument given, either of which may be outside ASCII.
     */
    private static Run bridgeStartedByAShell(
            Map<String, String> environment, String directory, String changelog)
            throws IOException, InterruptedException {
        String script = "cd \"$(printf '" + asPrintfFormat(directory) + "')\" && exec \"$1\""
            + " -cp \"$2\" \"$3\" --changelog \"$(printf '" + asPrintfFormat(changelog) + "')\"";
        return started(environment + " in " + directory + " on " + changelog, environment,
            List.of("sh", "-c", script, "sh", javaProgram(), classPath(),
                LiquibaseBridge.class.getName()));
    }

    private static void write(String file, String content) throws IOException {
        Path path = project.resolve(file);
        Files.createDirectories(path.getParent());
        Files.write(path, content.getBytes(StandardCharsets.UTF_8));
    }

    private static String xmlWith(String elements) {
        return ChangelogText.XML_HEADER + elements + "</databaseChangeLog>\n";
    }

    private static String includeAllOf(String directory) {
        return xmlWith("    <includeAll path=\"" + directory
            + "\" relativeToChangelogFile=\"true\"/>\n");
    }

    private static final String FORMATTED_SQL_WITH_NAMES_OUTSIDE_ASCII =
        "--liquibase formatted sql\n\n"
        + "--changeset östen:lägg-till-kolumn\n"
        + "ALTER TABLE \"räksmörgås\" ADD COLUMN \"sås\" text DEFAULT 'remoulad';\n";

    @BeforeAll
    static void writeTheChangelogsAndReadThemUnderAUtf8Locale() throws Exception {
        write("content/master.xml", xmlWith(
            "    <changeSet id=\"skapa-räksmörgås-€-日本\" author=\"åsa\">\n"
            + "        <comment>en kommentar: smörgåsbord</comment>\n"
            + "        <createTable tableName=\"räksmörgås\" remarks=\"anmärkning 日本語\">\n"
            + "            <column name=\"pålägg\" type=\"text\" defaultValue=\"ost på bröd €\"/>\n"
            + "        </createTable>\n"
            + "        <sql>-- kommentar: åäö\n"
            + "INSERT INTO \"räksmörgås\" (\"pålägg\") VALUES ('gräddfil 😀');</sql>\n"
            + "        <sqlFile path=\"sql/utf8.sql\" relativeToChangelogFile=\"true\"/>\n"
            + "        <sqlFile path=\"sql/latin1.sql\" relativeToChangelogFile=\"true\""
            + " encoding=\"ISO-8859-1\"/>\n"
            + "        <sqlFile path=\"sql/missing.sql\" relativeToChangelogFile=\"true\"/>\n"
            + "    </changeSet>\n"
            + "    <include file=\"formatted.sql\" relativeToChangelogFile=\"true\"/>\n"
            + "    <include file=\"more.yaml\" relativeToChangelogFile=\"true\"/>\n"));
        write("content/sql/utf8.sql",
            "-- kommentar: åäö\nCREATE TABLE \"kött\" (\"smör\" text DEFAULT 'bröd €');\n");
        Files.write(project.resolve("content/sql/latin1.sql"),
            "CREATE TABLE \"färs\" (\"lök\" text DEFAULT 'gräslök');\n"
                .getBytes(StandardCharsets.ISO_8859_1));
        write("content/formatted.sql", "--liquibase formatted sql\n\n"
            + "--changeset östen:lägg-till-kolumn\n"
            + "ALTER TABLE \"räksmörgås\" ADD COLUMN \"sås\" text DEFAULT 'remoulad € 日本';\n");
        write("content/more.yaml", "databaseChangeLog:\n"
            + "  - changeSet:\n"
            + "      id: yaml-ändring\n"
            + "      author: örjan\n"
            + "      changes:\n"
            + "        - createTable:\n"
            + "            tableName: grönsak\n"
            + "            columns:\n"
            + "              - column:\n"
            + "                  name: färg\n"
            + "                  type: text\n");

        Files.createDirectories(project.resolve("latin1"));
        Files.write(project.resolve("latin1/formatted.sql"),
            FORMATTED_SQL_WITH_NAMES_OUTSIDE_ASCII.getBytes(StandardCharsets.ISO_8859_1));

        write("logical/master.xml",
            xmlWith("    <include file=\"db/recorded-elsewhere.sql\"/>\n"));
        write("logical/db/recorded-elsewhere.sql",
            "--liquibase formatted sql logicalFilePath:logisk/sökväg.sql\n\n"
            + "--changeset dev:recorded\nCREATE TABLE recorded_elsewhere (id bigint);\n");

        write("names/include.xml", xmlWith("    <include file=\""
            + FilesNamedOutsideAscii.INCLUDED_CHANGELOG + "\" relativeToChangelogFile=\"true\"/>\n"));
        write("names/sql-file.xml", xmlWith("    <changeSet id=\"1\" author=\"dev\">\n"
            + "        <sqlFile path=\"" + FilesNamedOutsideAscii.SQL_FILE
            + "\" relativeToChangelogFile=\"true\"/>\n    </changeSet>\n"));
        write("names/missing-sql-file.xml", xmlWith("    <changeSet id=\"1\" author=\"dev\">\n"
            + "        <sqlFile path=\"sql/saknas-åäö.sql\" relativeToChangelogFile=\"true\"/>\n"
            + "    </changeSet>\n"));
        write("names/include-of-a-missing-file.yaml", "databaseChangeLog:\n"
            + "  - include:\n"
            + "      file: " + MISSING_FILE_NAMED_OUTSIDE_ASCII + "\n"
            + "      relativeToChangelogFile: true\n"
            + "      errorIfMissing: false\n");
        write("names/include-all.xml",
            includeAllOf(FilesNamedOutsideAscii.DIRECTORY_OF_AN_INCLUDE_ALL));
        write("names/include-all-beside-a-readme.xml",
            includeAllOf(FilesNamedOutsideAscii.DIRECTORY_WITH_A_CHANGELOG_AND_A_README));
        write("names/include-all-of-only-a-readme.xml",
            includeAllOf(FilesNamedOutsideAscii.DIRECTORY_WITH_ONLY_A_README));
        for (String changelog : FilesNamedOutsideAscii.CHANGELOGS_BESIDE_ONE_NAMED_IN_ASCII) {
            String directory = FilesNamedOutsideAscii.directoryWithOneInAsciiAnd(changelog);
            write("names/include-all-" + directory + ".xml", includeAllOf(directory));
        }
        Run written = java(UTF_8_LOCALE, NO_OPTIONS, FilesNamedOutsideAscii.class.getName(),
            project.resolve("names").toString());
        assertEquals(0, written.exitStatus, written.stderrAsUtf8());

        underAUtf8Locale = bridge(UTF_8_LOCALE, NO_OPTIONS, "--changelog", "content/master.xml");
        singleByteLocale = compiledSingleByteLocale();
    }

    private static Map<String, String> compiledSingleByteLocale()
            throws IOException, InterruptedException {
        Files.createDirectories(project.resolve("locales"));
        Run compiled;
        try {
            compiled = started("localedef", Map.of(), List.of("localedef", "-i", "en_US",
                "-f", "ISO-8859-1", project.resolve("locales/en_US.ISO-8859-1").toString()));
        } catch (IOException e) {
            throw new AssertionError(NEEDS_LOCALEDEF + ", which did not start", e);
        }
        assertEquals(0, compiled.exitStatus, NEEDS_LOCALEDEF + ", which failed: "
            + new String(compiled.stderr, StandardCharsets.ISO_8859_1));
        return Map.of("LOCPATH", project.resolve("locales").toString(),
            "LC_ALL", "en_US.ISO-8859-1");
    }

    @Test
    void underAUtf8LocaleEveryNameAndLiteralIsWrittenAsTheChangelogsHaveIt() {
        assertEquals(0, underAUtf8Locale.exitStatus, underAUtf8Locale.stderrAsUtf8());
        String json = underAUtf8Locale.stdoutAsUtf8();

        for (String written : List.of(
                "\"changeset_id\": \"skapa-räksmörgås-€-日本\"", "\"author\": \"åsa\"",
                "CREATE TABLE \\\"räksmörgås\\\" (\\\"pålägg\\\" TEXT DEFAULT \\u0027ost på bröd €\\u0027)",
                "IS \\u0027anmärkning 日本語\\u0027", "-- kommentar: åäö", "gräddfil 😀",
                "CREATE TABLE \\\"kött\\\" (\\\"smör\\\" text DEFAULT \\u0027bröd €\\u0027)",
                "CREATE TABLE \\\"färs\\\" (\\\"lök\\\" text DEFAULT \\u0027gräslök\\u0027)",
                "\"changeset_id\": \"lägg-till-kolumn\"", "\"author\": \"östen\"",
                "remoulad € 日本", "\"changeset_id\": \"yaml-ändring\"", "\"author\": \"örjan\"",
                "CREATE TABLE \\\"grönsak\\\" (\\\"färg\\\" TEXT)")) {
            assertTrue(json.contains(written), written + " is not in " + json);
        }
    }

    static Stream<Run> runsUnderOtherLocalesAndDefaultCharsets() throws Exception {
        String[] changelog = {"--changelog", "content/master.xml"};
        return Stream.of(
            bridge(POSIX_LOCALE, NO_OPTIONS, changelog),
            bridge(Map.of("LC_ALL", "C"), NO_OPTIONS, changelog),
            bridge(Map.of(), NO_OPTIONS, changelog),
            bridge(Map.of("LANG", "POSIX"), NO_OPTIONS, changelog),
            bridge(POSIX_LOCALE, List.of("-Dfile.encoding=ISO-8859-1"), changelog),
            bridge(UTF_8_LOCALE, List.of("-Dfile.encoding=ISO-8859-1"), changelog),
            bridge(UTF_8_LOCALE,
                List.of("-Dstdout.encoding=ISO-8859-1", "-Dstderr.encoding=ISO-8859-1"),
                changelog));
    }

    @ParameterizedTest
    @MethodSource("runsUnderOtherLocalesAndDefaultCharsets")
    void jsonIsByteForByteWhatItIsUnderAUtf8Locale(Run run) {
        assertEquals(0, run.exitStatus, new String(run.stderr, StandardCharsets.ISO_8859_1));
        assertArrayEquals(underAUtf8Locale.stdout, run.stdout);
    }

    @ParameterizedTest
    @MethodSource("runsUnderOtherLocalesAndDefaultCharsets")
    void stderrIsByteForByteWhatItIsUnderAUtf8Locale(Run run) {
        assertTrue(underAUtf8Locale.stderrAsUtf8().contains(
            "Warning: Skipped change 'sqlFile' of changeset 'skapa-räksmörgås-€-日本'"),
            underAUtf8Locale.stderrAsUtf8());
        assertArrayEquals(underAUtf8Locale.stderr, run.stderr);
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void jsonAndStderrUnderASingleByteLocaleAreWhatTheyAreUnderAUtf8Locale() throws Exception {
        Run run = bridge(singleByteLocale, NO_OPTIONS, "--changelog", "content/master.xml");

        assertArrayEquals(underAUtf8Locale.stdout, run.stdout);
        assertArrayEquals(underAUtf8Locale.stderr, run.stderr);
    }

    @Test
    void formattedSqlThatNamesNoEncodingIsReadAsUtf8UnderAPosixLocale() throws Exception {
        Run run = bridge(POSIX_LOCALE, NO_OPTIONS, "--changelog", "content/formatted.sql");

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        assertTrue(run.stdoutAsUtf8().contains("ALTER TABLE \\\"räksmörgås\\\" ADD COLUMN"
            + " \\\"sås\\\" text DEFAULT \\u0027remoulad € 日本\\u0027"), run.stdoutAsUtf8());
    }

    @Test
    void formattedSqlInIso88591IsNotReadAsSuchWithoutTheSettingOfLiquibase() throws Exception {
        Run run = bridge(POSIX_LOCALE, NO_OPTIONS, "--changelog", "latin1/formatted.sql");

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        assertFalse(run.stdoutAsUtf8().contains("räksmörgås"), run.stdoutAsUtf8());
    }

    @ParameterizedTest
    @ValueSource(strings = {"POSIX", "C.UTF-8"})
    void fileEncodingOfLiquibaseInTheEnvironmentIsFollowed(String locale) throws Exception {
        Run run = bridge(
            Map.of("LC_ALL", locale, "LIQUIBASE_FILE_ENCODING", "ISO-8859-1"), NO_OPTIONS,
            "--changelog", "latin1/formatted.sql");

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        String json = run.stdoutAsUtf8();
        assertTrue(json.contains("\"author\": \"östen\""), json);
        assertTrue(json.contains(
            "ALTER TABLE \\\"räksmörgås\\\" ADD COLUMN \\\"sås\\\" text"), json);
    }

    static Stream<String> jvmOptionsThatGiveTheLogHandlerAnotherCharset() throws IOException {
        write("logging.properties", "handlers=java.util.logging.ConsoleHandler\n"
            + "java.util.logging.ConsoleHandler.encoding=ISO-8859-1\n");
        return Stream.of("-Dfile.encoding=ISO-8859-1", "-Dstderr.encoding=ISO-8859-1",
            "-Djava.util.logging.config.file=" + project.resolve("logging.properties"));
    }

    @ParameterizedTest
    @EnabledOnOs({OS.LINUX, OS.MAC})
    @MethodSource("jvmOptionsThatGiveTheLogHandlerAnotherCharset")
    void whatLiquibaseLogsIsUtf8WhenTheCharsetItsHandlerWouldUseIsNot(String jvmOption)
            throws Exception {
        Run run = bridge(UTF_8_LOCALE, List.of(jvmOption),
            "--changelog", "names/include-of-a-missing-file.yaml");

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        assertTrue(run.stderrAsUtf8().contains(
            "WARNING: The file " + MISSING_FILE_NAMED_OUTSIDE_ASCII + " was not found"),
            run.stderrAsUtf8());
    }

    @ParameterizedTest
    @EnabledOnOs({OS.LINUX, OS.MAC})
    @MethodSource("changelogsThatNameFilesOutsideAscii")
    void fileNamedOutsideAsciiIsReportedByItsNameUnderAUtf8Locale(
            String changelog, String key, String fileName) throws Exception {
        Run run = bridge(UTF_8_LOCALE, NO_OPTIONS, "--changelog", changelog);

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        assertTrue(run.stdoutAsUtf8().contains("\"" + key + "\": \"" + fileName + "\""),
            run.stdoutAsUtf8());
    }

    static Stream<Arguments> changelogsThatNameFilesOutsideAscii() {
        return Stream.of(
            Arguments.of(
                "names/include.xml", "xml_file", FilesNamedOutsideAscii.INCLUDED_CHANGELOG),
            Arguments.of("names/sql-file.xml", "sql_file", FilesNamedOutsideAscii.SQL_FILE),
            Arguments.of("names/include-all.xml", "xml_file",
                FilesNamedOutsideAscii.CHANGELOG_OF_THE_INCLUDE_ALL));
    }

    /**
     * The end of every refusal of a name. The encoding is the JVM's name
     * for that of the locale, which differs between C libraries.
     */
    private static final String WHY_NAMES_OUTSIDE_ASCII_ARE_NOT_READ =
        "this JVM encodes file names as \\S+, not UTF-8, which the locale it runs under decides"
        + " \\(LC_ALL, LC_CTYPE, LANG\\): run it under a UTF-8 locale, such as LC_ALL=C.UTF-8\n";

    /**
     * Asserts that the run refused its changelog and printed the refusal on
     * a line of its own. It need not be the last: a JVM whose working
     * directory it could not decode prints a line of its own as it exits.
     */
    private static void assertRefusedWith(Run run, String startOfTheRefusal) {
        assertEquals(LiquibaseBridge.REFUSED_EXIT_STATUS, run.exitStatus, run.stderrAsUtf8());
        assertEquals(0, run.stdout.length, run.stdoutAsUtf8());
        Pattern refusal = Pattern.compile("(^|\n)Error processing changelog: "
            + Pattern.quote(startOfTheRefusal) + WHY_NAMES_OUTSIDE_ASCII_ARE_NOT_READ);
        assertTrue(refusal.matcher(run.stderrAsUtf8()).find(), run.stderrAsUtf8());
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void includedFileNamedOutsideAsciiIsRefusedByItsNameUnderAPosixLocale() throws Exception {
        assertRefusedWith(bridge(POSIX_LOCALE, NO_OPTIONS, "--changelog", "names/include.xml"),
            "refused to read '" + FilesNamedOutsideAscii.INCLUDED_CHANGELOG
            + "': its name holds characters outside ASCII, and ");
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void sqlFileNamedOutsideAsciiIsRefusedAndNotSkippedUnderAPosixLocale() throws Exception {
        assertRefusedWith(bridge(POSIX_LOCALE, NO_OPTIONS, "--changelog", "names/sql-file.xml"),
            "refused to read '" + FilesNamedOutsideAscii.SQL_FILE
            + "': its name holds characters outside ASCII, and ");
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void missingSqlFileNamedOutsideAsciiIsRefusedUnderAPosixLocaleAndSkippedUnderAUtf8One()
            throws Exception {
        assertRefusedWith(
            bridge(POSIX_LOCALE, NO_OPTIONS, "--changelog", "names/missing-sql-file.xml"),
            "refused to read 'sql/saknas-åäö.sql': its name holds characters outside ASCII, and ");

        Run underUtf8 = bridge(UTF_8_LOCALE, NO_OPTIONS, "--changelog", "names/missing-sql-file.xml");
        assertEquals(0, underUtf8.exitStatus, underUtf8.stderrAsUtf8());
        assertTrue(underUtf8.stderrAsUtf8().contains("file not found: sql/saknas-åäö.sql"),
            underUtf8.stderrAsUtf8());
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void directoryOfAnIncludeAllIsRefusedForAChangelogNamedOutsideAsciiUnderAPosixLocale()
            throws Exception {
        Run run = bridge(POSIX_LOCALE, NO_OPTIONS, "--changelog", "names/include-all.xml");

        assertRefusedWith(run,
            "refused to read '" + FilesNamedOutsideAscii.DIRECTORY_OF_AN_INCLUDE_ALL
            + "': the name of a file under it holds characters outside ASCII, and ");
        assertFalse(run.stderrAsUtf8().contains("001-f"), run.stderrAsUtf8());
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void directoryOfAnIncludeAllIsRefusedForAChangelogNamedOutsideAsciiUnderASingleByteLocale()
            throws Exception {
        Run run = bridge(singleByteLocale, NO_OPTIONS, "--changelog", "names/include-all.xml");

        assertRefusedWith(run,
            "refused to read '" + FilesNamedOutsideAscii.DIRECTORY_OF_AN_INCLUDE_ALL
            + "': the name of a file under it holds characters outside ASCII, and ");
        assertFalse(run.stderrAsUtf8().contains("001-f"), run.stderrAsUtf8());
    }

    static Stream<Arguments> localesThatAreNotUtf8AndChangelogsBesideOneNamedInAscii() {
        return localesThatAreNotUtf8().flatMap(locale ->
            FilesNamedOutsideAscii.CHANGELOGS_BESIDE_ONE_NAMED_IN_ASCII.stream()
                .map(changelog -> Arguments.of(locale, changelog)));
    }

    @ParameterizedTest
    @EnabledOnOs(OS.LINUX)
    @MethodSource("localesThatAreNotUtf8AndChangelogsBesideOneNamedInAscii")
    void changelogNamedOutsideAsciiBesideOneNamedInAsciiIsRefusedAndNotLeftOut(
            Map<String, String> locale, String changelog) throws Exception {
        String directory = FilesNamedOutsideAscii.directoryWithOneInAsciiAnd(changelog);
        String[] arguments = {"--changelog", "names/include-all-" + directory + ".xml"};
        Run underUtf8 = bridge(UTF_8_LOCALE, NO_OPTIONS, arguments);
        assertEquals(0, underUtf8.exitStatus, underUtf8.stderrAsUtf8());
        assertTrue(underUtf8.stdoutAsUtf8().contains("named_outside_ascii"),
            underUtf8.stdoutAsUtf8());

        assertRefusedWith(bridge(locale, NO_OPTIONS, arguments),
            "refused to read '" + directory
            + "': the name of a file under it holds characters outside ASCII, and ");
    }

    static Stream<Map<String, String>> localesThatAreNotUtf8() {
        return Stream.of(POSIX_LOCALE, singleByteLocale);
    }

    @ParameterizedTest
    @EnabledOnOs(OS.LINUX)
    @MethodSource("localesThatAreNotUtf8")
    void fileAnIncludeAllWouldNotReadDoesNotFailItForItsNameAndIsNamedNowhere(
            Map<String, String> locale) throws Exception {
        String[] changelog = {"--changelog", "names/include-all-beside-a-readme.xml"};
        Run underUtf8 = bridge(UTF_8_LOCALE, NO_OPTIONS, changelog);
        assertEquals(0, underUtf8.exitStatus, underUtf8.stderrAsUtf8());
        assertTrue(underUtf8.stdoutAsUtf8().contains("beside_a_readme"), underUtf8.stdoutAsUtf8());

        Run run = bridge(locale, NO_OPTIONS, changelog);

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        assertArrayEquals(underUtf8.stdout, run.stdout);
        assertFalse(run.stderrAsUtf8().contains("SMIG"), run.stderrAsUtf8());
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void directoryOfAnIncludeAllThatHoldsOnlyFilesLeftOutForTheirNamesIsRefused()
            throws Exception {
        assertRefusedWith(
            bridge(POSIX_LOCALE, NO_OPTIONS,
                "--changelog", "names/include-all-of-only-a-readme.xml"),
            "refused to read '" + FilesNamedOutsideAscii.DIRECTORY_WITH_ONLY_A_README
            + "': the name of a file under it holds characters outside ASCII, and ");
    }

    static Stream<Arguments> localesThatAreNotUtf8WithAndWithoutASearchPath() {
        return localesThatAreNotUtf8().flatMap(locale -> Stream.of(
            Arguments.of(locale, List.of("--changelog", "logical/master.xml")),
            Arguments.of(locale,
                List.of("--changelog", "logical/master.xml", "--search-path", "logical"))));
    }

    @ParameterizedTest
    @EnabledOnOs(OS.LINUX)
    @MethodSource("localesThatAreNotUtf8WithAndWithoutASearchPath")
    void changelogWithALogicalFilePathOutsideAsciiIsReportedUnderItsFileAndLines(
            Map<String, String> locale, List<String> arguments) throws Exception {
        Run underUtf8 = bridge(UTF_8_LOCALE, NO_OPTIONS, arguments.toArray(new String[0]));
        assertEquals(0, underUtf8.exitStatus, underUtf8.stderrAsUtf8());
        assertTrue(underUtf8.stdoutAsUtf8().contains("\"xml_file\": \"db/recorded-elsewhere.sql\""),
            underUtf8.stdoutAsUtf8());
        assertTrue(underUtf8.stdoutAsUtf8().contains("\"xml_line\": 3"),
            underUtf8.stdoutAsUtf8());

        Run run = bridge(locale, NO_OPTIONS, arguments.toArray(new String[0]));

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        assertArrayEquals(underUtf8.stdout, run.stdout);
    }

    private static final String CHANGELOG_IN_A_DIRECTORY_NAMED_OUTSIDE_ASCII =
        "names/" + FilesNamedOutsideAscii.DIRECTORY_NAMED_OUTSIDE_ASCII + "/"
        + FilesNamedOutsideAscii.CHANGELOG_IN_THAT_DIRECTORY;

    @Test
    @EnabledOnOs(OS.LINUX)
    void changelogArgumentOutsideAsciiIsReadUnderAUtf8Locale() throws Exception {
        Run run = bridgeStartedByAShell(
            UTF_8_LOCALE, ".", CHANGELOG_IN_A_DIRECTORY_NAMED_OUTSIDE_ASCII);

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        assertTrue(run.stdoutAsUtf8().contains("in_a_directory_named_outside_ascii"),
            run.stdoutAsUtf8());
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void changelogArgumentTheJvmCannotDecodeIsRefusedUnderAPosixLocaleAndNotQuoted()
            throws Exception {
        Run run = bridgeStartedByAShell(
            POSIX_LOCALE, ".", CHANGELOG_IN_A_DIRECTORY_NAMED_OUTSIDE_ASCII);

        assertRefusedWith(run, "refused to read files: the --changelog argument holds"
            + " characters outside ASCII that this JVM could not decode, and ");
        assertFalse(run.stderrAsUtf8().contains("ndringar"), run.stderrAsUtf8());
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void workingDirectoryTheJvmCannotDecodeIsRefusedUnderAPosixLocaleAndNotQuoted()
            throws Exception {
        Run run = bridgeStartedByAShell(
            POSIX_LOCALE, "names/" + FilesNamedOutsideAscii.DIRECTORY_NAMED_OUTSIDE_ASCII,
            FilesNamedOutsideAscii.CHANGELOG_IN_THAT_DIRECTORY);

        assertRefusedWith(run, "refused to read files: the working directory holds"
            + " characters outside ASCII that this JVM could not decode, and ");
        assertFalse(run.stderrAsUtf8().contains("ndringar"), run.stderrAsUtf8());
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void changelogInADirectoryNamedOutsideAsciiIsReadUnderASingleByteLocale() throws Exception {
        Run underUtf8 = bridgeStartedByAShell(
            UTF_8_LOCALE, ".", CHANGELOG_IN_A_DIRECTORY_NAMED_OUTSIDE_ASCII);

        Run run = bridgeStartedByAShell(
            singleByteLocale, ".", CHANGELOG_IN_A_DIRECTORY_NAMED_OUTSIDE_ASCII);

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        assertArrayEquals(underUtf8.stdout, run.stdout);
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void changelogNamedOutsideAsciiIsRefusedUnderASingleByteLocaleAndNotQuoted() throws Exception {
        Run run = bridgeStartedByAShell(singleByteLocale, ".",
            "names/" + FilesNamedOutsideAscii.CHANGELOG_NAMED_OUTSIDE_ASCII);

        assertRefusedWith(run, "refused to read files: the name of the changelog, in the"
            + " --changelog argument, holds characters outside ASCII, and ");
        assertFalse(run.stderrAsUtf8().contains("huvud"), run.stderrAsUtf8());
    }

    @Test
    @EnabledOnOs(OS.LINUX)
    void changelogNamedOutsideAsciiIsReadAndReportedByItsNameUnderAUtf8Locale() throws Exception {
        Run run = bridgeStartedByAShell(UTF_8_LOCALE, ".",
            "names/" + FilesNamedOutsideAscii.CHANGELOG_NAMED_OUTSIDE_ASCII);

        assertEquals(0, run.exitStatus, run.stderrAsUtf8());
        assertTrue(run.stdoutAsUtf8().contains("\"xml_file\": \""
            + FilesNamedOutsideAscii.CHANGELOG_NAMED_OUTSIDE_ASCII + "\""), run.stdoutAsUtf8());
    }
}
