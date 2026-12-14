package com.pgmigrationlint;

import liquibase.database.DatabaseList;
import org.yaml.snakeyaml.LoaderOptions;
import org.yaml.snakeyaml.Yaml;
import org.yaml.snakeyaml.constructor.SafeConstructor;
import org.yaml.snakeyaml.nodes.MappingNode;
import org.yaml.snakeyaml.nodes.Node;
import org.yaml.snakeyaml.nodes.NodeTuple;
import org.yaml.snakeyaml.nodes.ScalarNode;
import org.yaml.snakeyaml.nodes.SequenceNode;

import java.io.IOException;
import java.io.StringReader;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.function.UnaryOperator;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * The lines of one formatted SQL, YAML or JSON changelog file, and where its
 * changesets stand on them. Liquibase keeps no positions for these formats,
 * so the file is read a second time here.
 *
 * An XML changelog, a file that cannot be read and a file this class cannot
 * parse all have no changesets here, and nothing is thrown. take then
 * answers null for every changeset of the file, and the bridge reports such
 * a changeset without positions: an XML one from the line of its id
 * attribute, any other with all its statements on line 1 of the file.
 */
final class ChangelogFile {

    /**
     * Liquibase's own pattern for the line that opens a changeset in a
     * formatted SQL changelog: author, then id, either of them in double
     * quotes when it holds a colon or a space.
     */
    private static final Pattern FORMATTED_SQL_CHANGESET = Pattern.compile(
        "\\s*--[\\s]*changeset\\s+(\"[^\"]+\"|[^:]+):\\s*(\"[^\"]+\"|\\S+).*",
        Pattern.CASE_INSENSITIVE);

    private static final String POSTGRES = "postgresql";

    private final List<String> lines;
    private final List<ChangesetLines> changesets;
    private final Set<ChangesetLines> taken = new HashSet<>();

    private ChangelogFile(List<String> lines, List<ChangesetLines> changesets) {
        this.lines = lines;
        this.changesets = changesets;
    }

    /**
     * An id or author as the file has it. Liquibase reports a YAML or JSON
     * scalar that is not quoted by the value YAML gives it: `002` as 2,
     * `1.10` as 1.1, `yes` as true, a date as the text of a Date. resolved
     * is that value, and the text itself where YAML reads a string.
     */
    static final class Written {
        final String text;
        final String resolved;

        Written(String text, String resolved) {
            this.text = text;
            this.resolved = resolved;
        }

        boolean is(String reported, UnaryOperator<String> expanded) {
            return expanded.apply(text).equals(reported) || resolved.equals(reported);
        }
    }

    /** One change of a YAML or JSON changeset: the lines from its name to the next change. */
    static final class ChangeLines {
        final String name;
        final int firstLine;
        final int lastLine;

        ChangeLines(String name, int firstLine, int lastLine) {
            this.name = name;
            this.firstLine = firstLine;
            this.lastLine = lastLine;
        }
    }

    /**
     * One changeset: the 1-based lines from the one that opens it through its
     * last. changes is empty for formatted SQL, where the statements are
     * found in the lines themselves.
     *
     * A SQL file without a changeset line is a plain SQL file, which
     * Liquibase runs as one changeset under an id of its own making: it is
     * the whole file (isTheWholeFile), with statements from its first line.
     */
    static final class ChangesetLines {
        final Written id;
        final Written author;
        final int firstLine;
        final int lastLine;
        final boolean isFormattedSql;
        final boolean isTheWholeFile;
        final List<ChangeLines> changes;
        /**
         * The dbms attribute of a YAML or JSON changeset, or null. Liquibase
         * leaves such a changeset out of what it reports when the attribute
         * rules PostgreSQL out, reading it in any letter case. A formatted SQL changeset has none here:
         * Liquibase reports it whatever its dbms.
         */
        final String dbms;

        ChangesetLines(Written id, Written author, String dbms, int firstLine, int lastLine,
                boolean isFormattedSql, List<ChangeLines> changes) {
            this.id = id;
            this.author = author;
            this.dbms = dbms;
            this.firstLine = firstLine;
            this.lastLine = lastLine;
            this.isFormattedSql = isFormattedSql;
            this.isTheWholeFile = false;
            this.changes = changes;
        }

        private ChangesetLines(int lineCount) {
            this.id = asWritten("");
            this.author = asWritten("");
            this.dbms = null;
            this.firstLine = 1;
            this.lastLine = lineCount;
            this.isFormattedSql = true;
            this.isTheWholeFile = true;
            this.changes = List.of();
        }

        boolean isReportedForPostgres(UnaryOperator<String> expanded) {
            return dbms == null
                || DatabaseList.definitionMatches(
                    expanded.apply(dbms).toLowerCase(Locale.ROOT), POSTGRES, true);
        }

        int firstLineOfStatements() {
            return isTheWholeFile || !isFormattedSql ? firstLine : firstLine + 1;
        }
    }

    /** Whether a file of this name is a formatted SQL, YAML or JSON changelog. */
    static boolean isOfAFormatReadForLines(String fileName) {
        return isFormattedSql(fileName) || isYamlOrJson(fileName);
    }

    private static boolean isFormattedSql(String fileName) {
        return fileName.toLowerCase(Locale.ROOT).endsWith(".sql");
    }

    private static boolean isYamlOrJson(String fileName) {
        String name = fileName.toLowerCase(Locale.ROOT);
        return name.endsWith(".yaml") || name.endsWith(".yml") || name.endsWith(".json");
    }

    /** The file, read as one whose directory is all a changelog may read. */
    static ChangelogFile read(Path file) {
        return read(file, ProjectFiles.under(List.of(file.toAbsolutePath().getParent())));
    }

    /**
     * The file and where its changesets stand in it. A file that does not
     * exist, cannot be read or is refused by the rules for which files are
     * read has no lines and no changesets.
     */
    static ChangelogFile read(Path file, ProjectFiles files) {
        String name = file.getFileName().toString();
        boolean isFormattedSql = isFormattedSql(name);
        if (!isOfAFormatReadForLines(name)) {
            return new ChangelogFile(List.of(), new ArrayList<>());
        }
        try {
            byte[] bytes = files.readForLines(file);
            if (bytes == null) {
                return new ChangelogFile(List.of(), new ArrayList<>());
            }
            String text = textOf(bytes);
            List<String> lines = text.lines().toList();
            List<ChangesetLines> changesets = isFormattedSql
                ? formattedSqlChangesets(lines)
                : yamlChangesets(text, lines.size());
            return new ChangelogFile(lines, changesets);
        } catch (IOException | RuntimeException e) {
            return new ChangelogFile(List.of(), new ArrayList<>());
        }
    }

    /**
     * A file that is not UTF-8 is read as ISO-8859-1, which maps every byte
     * to a character and keeps the lines where they are.
     */
    static String textOf(byte[] bytes) {
        try {
            return StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(bytes))
                .toString();
        } catch (CharacterCodingException e) {
            return new String(bytes, StandardCharsets.ISO_8859_1);
        }
    }

    List<String> lines() {
        return lines;
    }

    /**
     * The changeset of the file that is written with this id and author, or
     * null. When several are, each call takes the next one in the order of
     * the file, and the last one again once all are taken, as for a file
     * that is included twice. Both are compared as Liquibase reports them:
     * with the changelog's properties filled in, which is what expanded does
     * to the text of the file, or with the value YAML gives the scalar.
     *
     * A YAML or JSON changeset whose dbms attribute rules PostgreSQL out is
     * not one of those Liquibase reports, and is never taken. When the file
     * still holds more changesets of this id and author than Liquibase
     * reports for it (countReportedWithTheSameIdAndAuthor), which of them is
     * meant is not known, and the answer is null.
     *
     * A plain SQL file is its one changeset whatever the id and author.
     * A changeset that no id and author match is taken by its place: the
     * one at position among the changesets of the file, when Liquibase
     * reports as many for the file (countReported) as the file holds.
     */
    ChangesetLines take(String id, String author, UnaryOperator<String> expanded,
            int position, int countReported, int countReportedWithTheSameIdAndAuthor) {
        if (changesets.size() == 1 && changesets.get(0).isTheWholeFile) {
            return changesets.get(0);
        }
        List<ChangesetLines> reported = new ArrayList<>();
        List<ChangesetLines> written = new ArrayList<>();
        for (ChangesetLines changeset : changesets) {
            if (!changeset.isReportedForPostgres(expanded)) {
                continue;
            }
            reported.add(changeset);
            if (changeset.id.is(id, expanded) && changeset.author.is(author, expanded)) {
                written.add(changeset);
            }
        }
        if (written.size() > countReportedWithTheSameIdAndAuthor) {
            return null;
        }
        for (ChangesetLines changeset : written) {
            if (taken.add(changeset)) {
                return changeset;
            }
        }
        if (!written.isEmpty()) {
            return written.get(written.size() - 1);
        }
        if (countReported == reported.size() && position >= 0 && position < reported.size()) {
            taken.add(reported.get(position));
            return reported.get(position);
        }
        return null;
    }

    private static List<ChangesetLines> formattedSqlChangesets(List<String> lines) {
        List<Integer> openingLines = new ArrayList<>();
        List<Matcher> openings = new ArrayList<>();
        for (int i = 0; i < lines.size(); i++) {
            Matcher opening = FORMATTED_SQL_CHANGESET.matcher(lines.get(i));
            if (opening.matches()) {
                openingLines.add(i + 1);
                openings.add(opening);
            }
        }

        List<ChangesetLines> changesets = new ArrayList<>();
        if (openings.isEmpty() && !lines.isEmpty()) {
            changesets.add(new ChangesetLines(lines.size()));
        }
        for (int i = 0; i < openings.size(); i++) {
            int lastLine = i + 1 < openings.size() ? openingLines.get(i + 1) - 1 : lines.size();
            changesets.add(new ChangesetLines(
                asWritten(withoutEnclosingQuotes(openings.get(i).group(2))),
                asWritten(withoutEnclosingQuotes(openings.get(i).group(1))),
                null,
                openingLines.get(i), lastLine, true, List.of()));
        }
        return changesets;
    }

    private static Written asWritten(String text) {
        return new Written(text, text);
    }

    private static String withoutEnclosingQuotes(String text) {
        String trimmed = text.trim();
        if (trimmed.length() >= 2 && trimmed.startsWith("\"") && trimmed.endsWith("\"")) {
            return trimmed.substring(1, trimmed.length() - 1);
        }
        return trimmed;
    }

    /**
     * Liquibase reads a JSON changelog with its YAML parser, and so does
     * this: JSON is YAML written in flow style.
     */
    private static List<ChangesetLines> yamlChangesets(String text, int lineCount) {
        LoaderOptions options = new LoaderOptions();
        options.setCodePointLimit(Integer.MAX_VALUE);
        Yaml yaml = new Yaml(new SafeConstructor(options));
        Node root = yaml.compose(new StringReader(text));

        List<ChangesetLines> changesets = new ArrayList<>();
        Node entries = valueOf(root, "databaseChangeLog");
        if (!(entries instanceof SequenceNode)) {
            return changesets;
        }
        List<NodeTuple> changeSets = new ArrayList<>();
        for (Node entry : ((SequenceNode) entries).getValue()) {
            NodeTuple changeSet = tupleOf(entry, "changeSet");
            if (changeSet != null) {
                changeSets.add(changeSet);
            }
        }
        for (int i = 0; i < changeSets.size(); i++) {
            NodeTuple changeSet = changeSets.get(i);
            int firstLine = lineOf(changeSet.getKeyNode());
            int lastLine = i + 1 < changeSets.size()
                ? Math.max(firstLine, lineOf(changeSets.get(i + 1).getKeyNode()) - 1)
                : Math.max(firstLine, lineCount);
            changesets.add(new ChangesetLines(
                scalarOf(changeSet.getValueNode(), "id", yaml),
                scalarOf(changeSet.getValueNode(), "author", yaml),
                dbmsOf(changeSet.getValueNode()),
                firstLine, lastLine, false,
                changesOf(changeSet.getValueNode(), lastLine)));
        }
        return changesets;
    }

    private static List<ChangeLines> changesOf(Node changeSet, int lastLineOfChangeset) {
        List<ChangeLines> changes = new ArrayList<>();
        Node written = valueOf(changeSet, "changes");
        if (!(written instanceof SequenceNode)) {
            return changes;
        }
        List<Node> items = ((SequenceNode) written).getValue();
        List<NodeTuple> named = new ArrayList<>();
        for (Node item : items) {
            if (!(item instanceof MappingNode) || ((MappingNode) item).getValue().size() != 1) {
                return List.of();
            }
            named.add(((MappingNode) item).getValue().get(0));
        }
        for (int i = 0; i < named.size(); i++) {
            Node name = named.get(i).getKeyNode();
            if (!(name instanceof ScalarNode)) {
                return List.of();
            }
            int firstLine = lineOf(name);
            int lastLine = i + 1 < named.size()
                ? Math.max(firstLine, lineOf(named.get(i + 1).getKeyNode()) - 1)
                : Math.max(firstLine, lastLineOfChangeset);
            changes.add(new ChangeLines(((ScalarNode) name).getValue(), firstLine, lastLine));
        }
        return changes;
    }

    private static int lineOf(Node node) {
        return node.getStartMark().getLine() + 1;
    }

    private static NodeTuple tupleOf(Node mapping, String key) {
        if (!(mapping instanceof MappingNode)) {
            return null;
        }
        for (NodeTuple tuple : ((MappingNode) mapping).getValue()) {
            Node keyNode = tuple.getKeyNode();
            if (keyNode instanceof ScalarNode && key.equals(((ScalarNode) keyNode).getValue())) {
                return tuple;
            }
        }
        return null;
    }

    private static Node valueOf(Node mapping, String key) {
        NodeTuple tuple = tupleOf(mapping, key);
        return tuple == null ? null : tuple.getValueNode();
    }

    private static String dbmsOf(Node changeSet) {
        Node dbms = valueOf(changeSet, "dbms");
        return dbms instanceof ScalarNode ? ((ScalarNode) dbms).getValue() : null;
    }

    private static Written scalarOf(Node mapping, String key, Yaml yaml) {
        Node value = valueOf(mapping, key);
        if (!(value instanceof ScalarNode)) {
            return asWritten("");
        }
        ScalarNode scalar = (ScalarNode) value;
        if (!scalar.isPlain()) {
            return asWritten(scalar.getValue());
        }
        try {
            return new Written(scalar.getValue(), String.valueOf((Object) yaml.load(scalar.getValue())));
        } catch (RuntimeException e) {
            return asWritten(scalar.getValue());
        }
    }
}
