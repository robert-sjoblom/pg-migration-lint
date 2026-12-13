package com.pgmigrationlint;

import java.util.ArrayList;
import java.util.List;
import java.util.function.UnaryOperator;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Finds the lines that the statements of one changeset or change start on,
 * in a range of lines of its file, by the text of each statement's first
 * line.
 *
 * Liquibase hands over the statements in the order they are written, so each
 * search starts where the statement before it was found. It hands them over
 * without their comments unless the changeset says stripComments:false, so a
 * statement is looked for in the lines with their comments taken out first:
 * a copy of it inside a comment is not it, and a comment inside its first
 * line does not hide it. Only then is it looked for in the lines as they are
 * written, and last by its first word alone. A statement that is not found
 * is given the line the one before it ends on, or the range's fallback line
 * when it is the first.
 */
final class StatementFinder {

    private static final Pattern FIRST_WORD = Pattern.compile("[A-Za-z_]\\w*");

    private final List<String> written;
    private final List<String> withoutComments;
    private final int firstLine;
    private final int lastLine;
    private int line;
    private int column;
    private int fallbackLine;

    /**
     * @param lines the file's lines
     * @param firstLine 1-based first line to search
     * @param lastLine 1-based last line to search
     * @param fallbackLine the line of a statement that is not found, until one is
     * @param expanded fills the changelog's properties into a line of the file
     */
    StatementFinder(List<String> lines, int firstLine, int lastLine, int fallbackLine,
            UnaryOperator<String> expanded) {
        this.firstLine = firstLine;
        this.lastLine = Math.min(lastLine, lines.size());
        this.line = firstLine;
        this.fallbackLine = fallbackLine;
        this.written = new ArrayList<>();
        this.withoutComments = new ArrayList<>();

        boolean inBlockComment = false;
        for (int number = firstLine; number <= this.lastLine; number++) {
            String text = expanded.apply(lines.get(number - 1));
            StringBuilder code = new StringBuilder();
            inBlockComment = appendCode(text, inBlockComment, code);
            written.add(withSingleSpaces(text));
            withoutComments.add(withSingleSpaces(code.toString()));
        }
    }

    /**
     * Appends text without its SQL comments to code, a space for each block
     * comment, and returns whether a block comment is still open at the end
     * of the line. Quotes are not followed: a comment marker inside a string
     * only costs the statement its match in this form of the line.
     */
    private static boolean appendCode(String text, boolean inBlockComment, StringBuilder code) {
        int at = 0;
        while (at < text.length()) {
            if (inBlockComment) {
                int end = text.indexOf("*/", at);
                if (end < 0) {
                    return true;
                }
                inBlockComment = false;
                code.append(' ');
                at = end + 2;
            } else if (text.startsWith("/*", at)) {
                inBlockComment = true;
                at += 2;
            } else if (text.startsWith("--", at)) {
                return false;
            } else {
                code.append(text.charAt(at));
                at++;
            }
        }
        return inBlockComment;
    }

    /**
     * The first line in the range that is neither blank nor a SQL line
     * comment, or fallbackLine when there is none.
     */
    static int firstCodeLine(List<String> lines, int firstLine, int lastLine, int fallbackLine) {
        for (int candidate = firstLine; candidate <= Math.min(lastLine, lines.size()); candidate++) {
            String text = lines.get(candidate - 1).trim();
            if (!text.isEmpty() && !text.startsWith("--")) {
                return candidate;
            }
        }
        return fallbackLine;
    }

    int lineOf(String statement) {
        String start = withSingleSpaces(statement.lines()
            .filter(statementLine -> !statementLine.isBlank())
            .findFirst()
            .orElse(""));
        if (start.isEmpty()) {
            return fallbackLine;
        }
        int linesOfStatement = (int) statement.strip().lines().count();
        Pattern verbatim = Pattern.compile(Pattern.quote(start));

        int found = advanceTo(verbatim, withoutComments, linesOfStatement);
        if (found < 0) {
            found = advanceTo(verbatim, written, linesOfStatement);
        }
        if (found < 0) {
            found = advanceTo(firstWordOf(start), withoutComments, linesOfStatement);
        }
        return found < 0 ? fallbackLine : found;
    }

    /**
     * The statement's first word on its own, for a statement whose first
     * line is not in the file as Liquibase reports it, as when a folded YAML
     * scalar joins the lines.
     */
    private static Pattern firstWordOf(String start) {
        Matcher word = FIRST_WORD.matcher(start);
        return word.lookingAt()
            ? Pattern.compile("(?<![\\w$])" + Pattern.quote(word.group()) + "(?![\\w$])")
            : null;
    }

    /**
     * Moves to the first match in texts, the range's lines in one of their
     * two forms, at or after the place the statement before was found, and
     * returns its line, or -1 without moving when there is none.
     */
    private int advanceTo(Pattern sought, List<String> texts, int linesOfStatement) {
        if (sought == null) {
            return -1;
        }
        for (int candidate = line; candidate <= lastLine; candidate++) {
            String text = texts.get(candidate - firstLine);
            Matcher match = sought.matcher(text);
            int from = candidate == line ? Math.min(column, text.length()) : 0;
            if (!match.find(from)) {
                continue;
            }
            if (linesOfStatement <= 1) {
                line = candidate;
                column = match.end();
            } else {
                line = Math.min(candidate + linesOfStatement - 1, lastLine);
                column = 0;
            }
            fallbackLine = line;
            return candidate;
        }
        return -1;
    }

    private static String withSingleSpaces(String text) {
        return text.strip().replaceAll("\\s+", " ");
    }
}
