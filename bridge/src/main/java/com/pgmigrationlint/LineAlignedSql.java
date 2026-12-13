package com.pgmigrationlint;

/**
 * The SQL of one changeset, laid out so that its line N is line
 * firstLine + N - 1 of the changelog file: the reader of the bridge's output
 * adds a statement's line in the sql to xml_line and gets a line of the file.
 *
 * Blank lines stand in for the lines of the file that hold no statement.
 * Statements with the same line share it. A statement whose line is already
 * passed, because the one before it has more lines than the file gives it,
 * follows that one directly.
 */
final class LineAlignedSql {

    private final StringBuilder sql = new StringBuilder();
    private int lastLine;

    LineAlignedSql(int firstLine) {
        this.lastLine = firstLine;
    }

    void place(String statement, int line) {
        if (line > lastLine) {
            sql.append("\n".repeat(line - lastLine));
            lastLine = line;
        } else if (lastLineHoldsALineComment()) {
            sql.append('\n');
            lastLine++;
        } else if (sql.length() > 0 && sql.charAt(sql.length() - 1) != '\n') {
            sql.append(' ');
        }
        sql.append(statement).append(';');
        lastLine += (int) statement.chars().filter(character -> character == '\n').count();
    }

    /** A statement appended to such a line would be part of the comment. */
    private boolean lastLineHoldsALineComment() {
        return sql.indexOf("--", sql.lastIndexOf("\n") + 1) >= 0;
    }

    @Override
    public String toString() {
        return sql.toString();
    }
}
