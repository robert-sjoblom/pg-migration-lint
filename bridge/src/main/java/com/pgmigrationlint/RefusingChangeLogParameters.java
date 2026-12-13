package com.pgmigrationlint;

import liquibase.changelog.ChangeLogParameters;
import liquibase.changelog.DatabaseChangeLog;
import liquibase.database.Database;
import liquibase.exception.UnknownChangeLogParameterException;

import java.util.Locale;
import java.util.regex.Pattern;

/**
 * The changelog parameters the bridge parses under. They refuse a value
 * that Liquibase would construct a class from.
 *
 * Liquibase turns a value written `text!{some.Class}` into
 * `new some.Class("text")` when it loads a precondition, a column or any
 * other object of a changelog (AbstractLiquibaseSerializable.convertEscaped;
 * the form is the one its snapshot files use). Before it does, every string
 * of an XML, YAML or JSON changelog passes through expandExpressions, in its
 * final form, with its properties filled in: Liquibase calls it for each
 * node value, also for one that holds no property. That is where the value
 * is refused, for every node of every changelog the parse reaches.
 *
 * A formatted SQL changelog is exempt: its statements pass through here as
 * well, and nothing in it is ever converted.
 */
final class RefusingChangeLogParameters extends ChangeLogParameters {

    /** Liquibase's own test for the form, in convertEscaped. */
    private static final Pattern CONSTRUCTS_A_CLASS = Pattern.compile("(.*)!\\{(.*)\\}");

    /** Thrown for a value the bridge refuses; its message is one line. */
    static final class RefusedValueException extends RuntimeException {
        RefusedValueException(String message) {
            super(message);
        }
    }

    RefusingChangeLogParameters(Database database) {
        super(database);
    }

    @Override
    public String expandExpressions(String string, DatabaseChangeLog changeLog)
            throws UnknownChangeLogParameterException {
        String expanded = super.expandExpressions(string, changeLog);
        if (expanded != null && !isFormattedSql(changeLog)
                && CONSTRUCTS_A_CLASS.matcher(expanded).matches()) {
            throw new RefusedValueException(fileOf(changeLog) + ": the value '" + expanded
                + "' has the form 'text!{class}', from which Liquibase constructs an object of"
                + " that class; the bridge does not read a changelog that holds one. If the value"
                + " is data, write its change as a sql change of two or more lines, or in a"
                + " formatted SQL changelog");
        }
        return expanded;
    }

    /** Text of a changelog file with its properties filled in, for the bridge's own use. */
    String filledIn(String text, DatabaseChangeLog changeLog)
            throws UnknownChangeLogParameterException {
        return super.expandExpressions(text, changeLog);
    }

    private static boolean isFormattedSql(DatabaseChangeLog changeLog) {
        String file = changeLog == null ? null : changeLog.getPhysicalFilePath();
        return file != null && file.toLowerCase(Locale.ROOT).endsWith(".sql");
    }

    private static String fileOf(DatabaseChangeLog changeLog) {
        String file = changeLog == null ? null : changeLog.getPhysicalFilePath();
        return file == null ? "changelog" : file;
    }
}
