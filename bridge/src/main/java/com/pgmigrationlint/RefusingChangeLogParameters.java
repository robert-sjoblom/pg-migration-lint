package com.pgmigrationlint;

import liquibase.changelog.ChangeLogParameters;
import liquibase.changelog.DatabaseChangeLog;
import liquibase.database.Database;
import liquibase.exception.UnknownChangeLogParameterException;

import java.lang.reflect.Field;
import java.util.Collection;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.function.Function;
import java.util.regex.Pattern;

/**
 * The changelog parameters the bridge parses under. They fill in nothing
 * of the environment that the caller did not name, and they refuse a value
 * that Liquibase would construct a class from.
 *
 * Liquibase's ChangeLogParameters copies every environment variable and
 * every Java system property into a list it looks a `${name}` up in first,
 * before the properties of the changelog, so a changelog could write the
 * value of any of them into its SQL. That list is emptied here
 * (forgetTheEnvironment). What a `${name}` is filled in from, in this
 * order, the name compared without regard to letter case as Liquibase
 * compares it:
 *
 * - Liquibase's own parameters (`database.*`, `LIQUIBASE_EXECUTION_*`) and
 *   the properties the changelogs define;
 * - the environment variables the caller named (--pass-env).
 *
 * Anything else stays as it is written.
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

    /** The field of ChangeLogParameters that holds the environment and the system properties. */
    static final String FIELD_OF_THE_ENVIRONMENT = "systemParameters";

    private final Map<String, String> passedVariables =
        new TreeMap<>(String.CASE_INSENSITIVE_ORDER);

    private final Set<String> systemPropertiesNotFilledIn = new LinkedHashSet<>();

    /** Thrown when Liquibase holds the environment in a way this class does not know. */
    static final class EnvironmentStillReadableException extends IllegalStateException {
        EnvironmentStillReadableException(String detail, Throwable cause) {
            super("the bridge cannot keep environment variables and Java system properties out"
                + " of the changelog with this version of Liquibase (" + detail + "), so it"
                + " reads no changelog", cause);
        }
    }

    /**
     * @param passedVariables the environment variables a changelog may read,
     *     with their values
     */
    RefusingChangeLogParameters(Database database, Map<String, String> passedVariables) {
        super(database);
        forgetTheEnvironment();
        this.passedVariables.putAll(passedVariables);
    }

    /** The named variables that are set, with their values. */
    static Map<String, String> setVariablesOf(List<String> names) {
        Map<String, String> variables = new TreeMap<>();
        for (String name : names) {
            String value = System.getenv(name);
            if (value != null) {
                variables.put(name, value);
            }
        }
        return variables;
    }

    /**
     * Empties the list Liquibase filled from the environment and the system
     * properties, then checks that none of them is still answered. A
     * Liquibase that keeps them elsewhere fails the run here; it is never
     * read with them.
     *
     * At this point the only parameters left are the `database.*` ones the
     * constructor of Liquibase set from the database, so every other name
     * must be unanswered whatever its value. A variable or property that is
     * itself named `database.something` is answered by that parameter and
     * proves nothing either way; it is not looked at.
     */
    private void forgetTheEnvironment() {
        try {
            Field field = ChangeLogParameters.class.getDeclaredField(FIELD_OF_THE_ENVIRONMENT);
            field.setAccessible(true);
            ((Collection<?>) field.get(this)).clear();
        } catch (ReflectiveOperationException | RuntimeException e) {
            throw new EnvironmentStillReadableException(
                "no list '" + FIELD_OF_THE_ENVIRONMENT + "' to empty", e);
        }
        requireTheEnvironmentIsNotAnswered(name -> super.getValue(name, null));
    }

    /**
     * @param answerOf what a `${name}` is filled in with, null for nothing
     * @throws EnvironmentStillReadableException when an environment variable
     *     or a system property of this JVM has an answer
     */
    static void requireTheEnvironmentIsNotAnswered(Function<String, Object> answerOf) {
        System.getenv().keySet().forEach(name -> requireNotAnswered(name, answerOf));
        System.getProperties().stringPropertyNames()
            .forEach(name -> requireNotAnswered(name, answerOf));
    }

    private static final String PREFIX_OF_THE_PARAMETERS_OF_LIQUIBASE = "database.";

    private static void requireNotAnswered(String name, Function<String, Object> answerOf) {
        if (name.toLowerCase(Locale.ROOT).startsWith(PREFIX_OF_THE_PARAMETERS_OF_LIQUIBASE)) {
            return;
        }
        if (answerOf.apply(name) != null) {
            throw new EnvironmentStillReadableException("'" + name + "' is still filled in", null);
        }
    }

    @Override
    public Object getValue(String key, DatabaseChangeLog changeLog) {
        Object own = super.getValue(key, changeLog);
        if (own != null) {
            return own;
        }
        String passed = passedVariables.get(key);
        if (passed == null) {
            noteIfSystemProperty(key);
        }
        return passed;
    }

    @Override
    public boolean hasValue(String key, DatabaseChangeLog changeLog) {
        return super.hasValue(key, changeLog) || passedVariables.containsKey(key);
    }

    private void noteIfSystemProperty(String key) {
        for (String name : System.getProperties().stringPropertyNames()) {
            if (name.equalsIgnoreCase(key)) {
                systemPropertiesNotFilledIn.add(name);
            }
        }
    }

    /**
     * The Java system properties a changelog asked for and did not get, in
     * the order it asked, each once.
     */
    Set<String> systemPropertiesNotFilledIn() {
        return systemPropertiesNotFilledIn;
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
