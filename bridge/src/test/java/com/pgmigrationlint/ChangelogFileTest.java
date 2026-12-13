package com.pgmigrationlint;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNull;

class ChangelogFileTest {

    private static final int NO_PLACE = -1;

    @TempDir
    Path directory;

    private Path twoChangesets;

    @BeforeEach
    void writeChangelog() throws Exception {
        twoChangesets = directory.resolve("notes.sql");
        Files.writeString(twoChangesets, """
            --liquibase formatted sql

            --changeset dev:create-notes
            CREATE TABLE notes (id bigint PRIMARY KEY);

            --changeset dev:index-notes
            CREATE INDEX notes_idx ON notes (id);
            """);
    }

    @Test
    void fileIncludedTwiceHasItsChangesetOnItsLineBothTimes() {
        ChangelogFile file = ChangelogFile.read(twoChangesets);

        assertEquals(3, file.take("create-notes", "dev", text -> text, NO_PLACE, 4, 2).firstLine);
        assertEquals(3, file.take("create-notes", "dev", text -> text, NO_PLACE, 4, 2).firstLine);
    }

    @Test
    void changesetThatIsNotWrittenInTheFileIsNotFound() {
        ChangelogFile file = ChangelogFile.read(twoChangesets);

        assertNull(file.take("create-notes", "someone else", text -> text, NO_PLACE, 2, 1));
        assertNull(ChangelogFile.read(directory.resolve("missing.yaml"))
            .take("create-notes", "dev", text -> text, 0, 1, 1));
    }

    @Test
    void changesetReportedUnderAnotherIdIsTakenByItsPlaceWhenTheFileHoldsAsManyAsAreReported() {
        ChangelogFile file = ChangelogFile.read(twoChangesets);

        assertEquals(6, file.take("reported otherwise", "dev", text -> text, 1, 2, 1).firstLine);
    }

    @Test
    void changesetReportedUnderAnotherIdIsNotTakenByItsPlaceWhenTheCountsDiffer() {
        ChangelogFile file = ChangelogFile.read(twoChangesets);

        assertNull(file.take("reported otherwise", "dev", text -> text, 1, 3, 1));
    }

    @Test
    void changesetWhoseLinesCannotBeWorkedOutIsStillReportedWithItsStatementsOnLineOne() {
        LiquibaseBridge.ChangesetEntry entry = new LiquibaseBridge.ChangesetEntry();
        entry.changeset_id = "create-notes";
        entry.author = "dev";
        entry.xml_file = "notes.sql";
        entry.fileOnDisk = twoChangesets;

        boolean found = LiquibaseBridge.layOutSql(
            entry, List.of(), List.of(List.of("CREATE TABLE notes (\n  id bigint\n)", "ANALYZE notes")),
            text -> text,
            file -> {
                throw new IllegalStateException("no lines today");
            },
            0, 2, 1);

        assertFalse(found);
        assertEquals(1, entry.xml_line);
        assertEquals("CREATE TABLE notes ( id bigint ); ANALYZE notes;", entry.sql);
    }

    @Test
    void xmlChangesetWithoutLinesKeepsOneStatementPerLine() {
        LiquibaseBridge.ChangesetEntry entry = new LiquibaseBridge.ChangesetEntry();
        entry.changeset_id = "create-notes";
        entry.author = "dev";
        entry.xml_file = "notes.xml";

        LiquibaseBridge.layOutSql(
            entry, List.of(), List.of(List.of("CREATE TABLE notes (id bigint)", "ANALYZE notes")),
            text -> text, ChangelogFile::read, 0, 1, 1);

        assertEquals("CREATE TABLE notes (id bigint);\nANALYZE notes;", entry.sql);
    }

    private Path changelogWithOneIdWrittenTwice() throws Exception {
        Path changelog = directory.resolve("changes.yaml");
        Files.writeString(changelog, """
            databaseChangeLog:
              - changeSet:
                  id: drop-notes
                  author: dev
                  changes:
                    - dropTable:
                        tableName: notes
              - changeSet:
                  id: drop-notes
                  author: dev
                  changes:
                    - dropTable:
                        tableName: drafts
            """);
        return changelog;
    }

    @Test
    void changesetWrittenMoreOftenThanItIsReportedIsNotFound() throws Exception {
        ChangelogFile file = ChangelogFile.read(changelogWithOneIdWrittenTwice());

        assertNull(file.take("drop-notes", "dev", text -> text, 0, 1, 1));
    }

    @Test
    void changesetWrittenAsOftenAsItIsReportedIsTakenInTheOrderOfTheFile() throws Exception {
        ChangelogFile file = ChangelogFile.read(changelogWithOneIdWrittenTwice());

        assertEquals(2, file.take("drop-notes", "dev", text -> text, 0, 2, 2).firstLine);
        assertEquals(8, file.take("drop-notes", "dev", text -> text, 1, 2, 2).firstLine);
    }
}
