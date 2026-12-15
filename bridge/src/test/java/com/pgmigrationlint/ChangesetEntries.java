package com.pgmigrationlint;

import java.util.List;

import static org.junit.jupiter.api.Assertions.assertTrue;

/** Looks an entry up among the entries of a run, and a statement in an entry. */
final class ChangesetEntries {

    private ChangesetEntries() {
    }

    static LiquibaseBridge.ChangesetEntry entry(
            List<LiquibaseBridge.ChangesetEntry> entries, String changesetId) {
        return entries.stream()
            .filter(e -> changesetId.equals(e.changeset_id))
            .findFirst()
            .orElseThrow(() -> new AssertionError("No entry for changeset " + changesetId));
    }

    /** The line of the entry's changelog file that the statement starts on. */
    static int fileLineOf(LiquibaseBridge.ChangesetEntry entry, String statementStart) {
        int at = entry.sql.indexOf(statementStart);
        assertTrue(at >= 0, "'" + statementStart + "' is not in the sql: " + entry.sql);
        int newlinesBefore =
            (int) entry.sql.substring(0, at).chars().filter(c -> c == '\n').count();
        return entry.xml_line + newlinesBefore;
    }
}
