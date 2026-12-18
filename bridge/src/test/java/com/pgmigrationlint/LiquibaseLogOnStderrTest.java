package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeAll;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * Of what Liquibase logs, only warnings and errors are on the bridge's
 * stderr, unless a logging configuration sets a level for Liquibase's log.
 * Each test reads what the bridge wrote as a program of its own: in the
 * test process the log handler writes to a stream no test can read.
 */
class LiquibaseLogOnStderrTest {

    private static final String READING_A_FILE_OF_THE_INCLUDE_ALL =
        "INFO: Reading resource: changes/001-orders.sql";

    private static final String XML_HEADER_OF_A_SCHEMA_WITH_ERROR_IF_MISSING =
        ChangelogText.XML_HEADER.replace("dbchangelog-4.20.xsd", "dbchangelog-4.33.xsd");

    @TempDir
    static Path project;

    private static Run withoutOptions;

    private static final class Run {
        final int exitStatus;
        final byte[] stdout;
        final String stderr;

        Run(int exitStatus, byte[] stdout, String stderr) {
            this.exitStatus = exitStatus;
            this.stdout = stdout;
            this.stderr = stderr;
        }

        List<String> stderrLinesStartingWith(String start) {
            return stderr.lines().filter(line -> line.startsWith(start)).toList();
        }
    }

    private static Run bridge(String... jvmOptions) throws IOException, InterruptedException {
        Path stdout = Files.createTempFile(project, "stdout", ".bytes");
        Path stderr = Files.createTempFile(project, "stderr", ".bytes");
        List<String> command = new ArrayList<>();
        command.add(Path.of(System.getProperty("java.home"), "bin", "java").toString());
        command.addAll(List.of(jvmOptions));
        command.addAll(List.of(
            "-cp",
            System.getProperty(
                "surefire.test.class.path", System.getProperty("java.class.path")),
            LiquibaseBridge.class.getName(), "--changelog", "master.xml"));
        ProcessBuilder builder = new ProcessBuilder(command)
            .directory(project.toFile())
            .redirectOutput(stdout.toFile())
            .redirectError(stderr.toFile());
        builder.environment().keySet().removeIf(name -> name.startsWith("LIQUIBASE_")
            || List.of("JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS").contains(name));
        builder.environment().put("LC_ALL", "C.UTF-8");
        Process process = builder.start();
        assertTrue(process.waitFor(5, TimeUnit.MINUTES), "the bridge did not exit");
        return new Run(
            process.exitValue(), Files.readAllBytes(stdout), Files.readString(stderr));
    }

    private static String loggingConfigurationWith(String... lines) throws IOException {
        Path file = Files.createTempFile(project, "logging", ".properties");
        Files.writeString(file,
            "handlers=java.util.logging.ConsoleHandler\n" + String.join("\n", lines) + "\n");
        return "-Djava.util.logging.config.file=" + file;
    }

    @BeforeAll
    static void writeAChangelogThatLiquibaseLogsAboutAtInfoAndAtWarning() throws Exception {
        Files.createDirectories(project.resolve("changes"));
        for (String table : List.of("001-orders", "002-customers", "003-invoices")) {
            Files.writeString(project.resolve("changes/" + table + ".sql"),
                "--liquibase formatted sql\n\n--changeset dev:" + table + "\n"
                + "CREATE TABLE \"" + table + "\" (id bigint PRIMARY KEY);\n");
        }
        Files.writeString(project.resolve("master.xml"),
            XML_HEADER_OF_A_SCHEMA_WITH_ERROR_IF_MISSING
            + "    <includeAll path=\"changes\" relativeToChangelogFile=\"true\"/>\n"
            + "    <include file=\"absent.xml\" relativeToChangelogFile=\"true\""
            + " errorIfMissing=\"false\"/>\n"
            + "    <changeSet id=\"load-countries\" author=\"dev\">\n"
            + "        <loadData tableName=\"countries\" file=\"countries.csv\"/>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n",
            StandardCharsets.UTF_8);

        withoutOptions = bridge();
    }

    @Test
    void infoLinesOfLiquibaseAreNotOnStderr() {
        assertEquals(0, withoutOptions.exitStatus, withoutOptions.stderr);
        assertFalse(withoutOptions.stderr.contains("INFO"), withoutOptions.stderr);
        assertFalse(withoutOptions.stderr.contains("Reading resource"), withoutOptions.stderr);
    }

    @Test
    void warningOfLiquibaseIsOnStderr() {
        assertEquals(
            List.of("WARNING: The file absent.xml was not found in the configured search path:"),
            withoutOptions.stderrLinesStartingWith("WARNING: "), withoutOptions.stderr);
    }

    @Test
    void linesOfTheBridgeItselfAreOnStderr() {
        assertEquals(
            List.of(
                "Warning: Skipped change 'loadData' of changeset 'load-countries' (master.xml):"
                    + " the bridge does not read the file countries.csv, so the SQL of the"
                    + " change is not known",
                "Warning: 1 change(s) were skipped; their SQL is neither linted nor replayed."
                    + " The other changes of their changesets are read as usual"),
            withoutOptions.stderrLinesStartingWith("Warning: "), withoutOptions.stderr);
    }

    @Test
    void levelALoggingConfigurationSetsForTheLogOfLiquibaseIsKept() throws Exception {
        Run run = bridge(loggingConfigurationWith("liquibase.level=INFO"));

        assertEquals(0, run.exitStatus, run.stderr);
        assertTrue(run.stderr.contains(READING_A_FILE_OF_THE_INCLUDE_ALL), run.stderr);
        assertEquals(withoutOptions.stderrLinesStartingWith("Warning: "),
            run.stderrLinesStartingWith("Warning: "), run.stderr);
        assertArrayEquals(withoutOptions.stdout, run.stdout);
    }

    @Test
    void loggingConfigurationThatSetsNoLevelForTheLogOfLiquibaseShowsNoInfoLines()
            throws Exception {
        Run run = bridge(loggingConfigurationWith(".level=ALL"));

        assertEquals(0, run.exitStatus, run.stderr);
        assertFalse(run.stderr.contains("INFO"), run.stderr);
        assertEquals(withoutOptions.stderrLinesStartingWith("WARNING: "),
            run.stderrLinesStartingWith("WARNING: "), run.stderr);
    }

    @Test
    void logLevelPropertyOfTheLiquibaseCommandLineChangesNothing() throws Exception {
        Run run = bridge("-Dliquibase.logLevel=INFO");

        assertEquals(0, run.exitStatus, run.stderr);
        assertFalse(run.stderr.contains("INFO"), run.stderr);
    }
}
