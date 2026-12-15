package com.pgmigrationlint;

import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;

/** The entries the bridge made of a changelog, and what it wrote to stderr meanwhile. */
final class BridgeRun {
    final List<LiquibaseBridge.ChangesetEntry> entries;
    final String stderr;

    interface Bridge {
        List<LiquibaseBridge.ChangesetEntry> entries() throws Exception;
    }

    private BridgeRun(List<LiquibaseBridge.ChangesetEntry> entries, String stderr) {
        this.entries = entries;
        this.stderr = stderr;
    }

    static BridgeRun of(Path changelog) throws Exception {
        return of(() -> LiquibaseBridge.processChangelog(changelog.toString()));
    }

    static BridgeRun of(Path changelog, List<String> searchPaths) throws Exception {
        return of(() -> LiquibaseBridge.processChangelog(changelog.toString(), searchPaths));
    }

    static BridgeRun of(Bridge bridge) throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries = new ArrayList<>();
        String stderr = Stderr.writtenBy(() -> entries.addAll(bridge.entries()));
        return new BridgeRun(entries, stderr);
    }

    /** The whole sql of each entry, in order. */
    List<String> sql() {
        return entries.stream().map(entry -> entry.sql).toList();
    }

    /** The lines of the entries' sql that are not blank, in order. */
    List<String> sqlLines() {
        return entries.stream()
            .flatMap(entry -> entry.sql.lines())
            .filter(line -> !line.isBlank())
            .toList();
    }

    List<String> warnings() {
        return stderr.lines().filter(line -> line.startsWith("Warning: ")).toList();
    }
}
