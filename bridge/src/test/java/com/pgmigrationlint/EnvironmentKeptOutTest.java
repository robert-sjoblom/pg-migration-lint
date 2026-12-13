package com.pgmigrationlint;

import com.google.gson.Gson;
import liquibase.GlobalConfiguration;
import liquibase.changelog.ChangeLogParameters;
import liquibase.database.Database;
import liquibase.resource.DirectoryResourceAccessor;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Map;
import java.util.Set;

import static org.junit.jupiter.api.Assertions.assertDoesNotThrow;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/**
 * A changelog reads nothing of the bridge's environment: a `${name}` is
 * filled in from the properties of the changelogs and from the environment
 * variables the caller named, and from no other environment variable and no
 * Java system property.
 */
class EnvironmentKeptOutTest {

    private static final String XML_HEADER =
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
        + "<databaseChangeLog xmlns=\"http://www.liquibase.org/xml/ns/dbchangelog\"\n"
        + "    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n"
        + "    xsi:schemaLocation=\"http://www.liquibase.org/xml/ns/dbchangelog\n"
        + "    http://www.liquibase.org/xml/ns/dbchangelog/dbchangelog-4.20.xsd\">\n";

    private static final String SYSTEM_PROPERTY = "bridge.test.deploy.token";
    private static final String SYSTEM_PROPERTY_VALUE = "value-of-the-system-property";

    /** A variable every environment the tests run in has, with its value. */
    private static final String VARIABLE = "PATH";
    private static final String VARIABLE_VALUE = System.getenv(VARIABLE);

    @BeforeEach
    void setTheSystemProperty() {
        assertNotNull(VARIABLE_VALUE, "the tests need " + VARIABLE + " in their environment");
        assertFalse(VARIABLE_VALUE.isEmpty());
        System.setProperty(SYSTEM_PROPERTY, SYSTEM_PROPERTY_VALUE);
    }

    @AfterEach
    void clearTheSystemProperty() {
        System.clearProperty(SYSTEM_PROPERTY);
    }

    private static Path write(Path directory, String fileName, String content) throws Exception {
        Path file = directory.resolve(fileName);
        Files.writeString(file, content);
        return file;
    }

    private static Path xml(Path directory, String body) throws Exception {
        return write(directory, "changelog.xml", XML_HEADER + body + "</databaseChangeLog>\n");
    }

    private static String commentOnOrders(String remarks) {
        return "    <changeSet id=\"comment\" author=\"alice\">\n"
            + "        <setTableRemarks tableName=\"orders\" remarks=\"" + remarks + "\"/>\n"
            + "    </changeSet>\n";
    }

    private static String sqlOf(Path changelog) throws Exception {
        return sqlOf(changelog, Map.of());
    }

    private static String sqlOf(Path changelog, Map<String, String> passedVariables)
            throws Exception {
        List<LiquibaseBridge.ChangesetEntry> entries =
            LiquibaseBridge.processChangelog(changelog.toString(), List.of(), passedVariables);
        assertEquals(1, entries.size());
        return entries.get(0).sql;
    }

    private static void assertLeftAsWritten(String expression, String value, String sql) {
        assertTrue(sql.contains(expression), sql);
        assertFalse(sql.contains(value), sql);
    }

    @Test
    void environmentVariableIsNotFilledIntoAnXmlChangelog(@TempDir Path directory)
            throws Exception {
        String sql = sqlOf(xml(directory, commentOnOrders("${" + VARIABLE + "}")));

        assertLeftAsWritten("${" + VARIABLE + "}", VARIABLE_VALUE, sql);
    }

    @Test
    void environmentVariableWrittenInAnotherLetterCaseIsNotFilledIn(@TempDir Path directory)
            throws Exception {
        String sql = sqlOf(xml(directory, commentOnOrders("${path}")));

        assertLeftAsWritten("${path}", VARIABLE_VALUE, sql);
    }

    @Test
    void environmentVariableIsNotFilledIntoAYamlChangelog(@TempDir Path directory)
            throws Exception {
        String sql = sqlOf(write(directory, "changelog.yaml",
            "databaseChangeLog:\n"
            + "  - changeSet:\n"
            + "      id: comment\n"
            + "      author: alice\n"
            + "      changes:\n"
            + "        - setTableRemarks:\n"
            + "            tableName: orders\n"
            + "            remarks: '${" + VARIABLE + "} ${" + SYSTEM_PROPERTY + "}'\n"));

        assertLeftAsWritten("${" + VARIABLE + "}", VARIABLE_VALUE, sql);
        assertLeftAsWritten("${" + SYSTEM_PROPERTY + "}", SYSTEM_PROPERTY_VALUE, sql);
    }

    @Test
    void environmentVariableIsNotFilledIntoAFormattedSqlChangelog(@TempDir Path directory)
            throws Exception {
        String sql = sqlOf(write(directory, "changelog.sql",
            "--liquibase formatted sql\n\n"
            + "--changeset alice:comment\n"
            + "COMMENT ON TABLE orders IS '${" + VARIABLE + "} ${" + SYSTEM_PROPERTY + "}';\n"));

        assertLeftAsWritten("${" + VARIABLE + "}", VARIABLE_VALUE, sql);
        assertLeftAsWritten("${" + SYSTEM_PROPERTY + "}", SYSTEM_PROPERTY_VALUE, sql);
    }

    @Test
    void systemPropertyIsNotFilledIn(@TempDir Path directory) throws Exception {
        String sql = sqlOf(xml(directory, commentOnOrders("${" + SYSTEM_PROPERTY + "}")));

        assertLeftAsWritten("${" + SYSTEM_PROPERTY + "}", SYSTEM_PROPERTY_VALUE, sql);
    }

    @Test
    void systemPropertyOfTheJvmIsNotFilledIn(@TempDir Path directory) throws Exception {
        String sql = sqlOf(xml(directory, commentOnOrders("${java.home} ${user.dir}")));

        assertTrue(sql.contains("'${java.home} ${user.dir}'"), sql);
    }

    @Test
    void systemPropertyInAnIncludedChangelogIsNotFilledIn(@TempDir Path directory)
            throws Exception {
        write(directory, "included.xml",
            XML_HEADER + commentOnOrders("${" + SYSTEM_PROPERTY + "} ${" + VARIABLE + "}")
            + "</databaseChangeLog>\n");

        String sql = sqlOf(xml(directory, "    <include file=\"included.xml\"/>\n"));

        assertLeftAsWritten("${" + SYSTEM_PROPERTY + "}", SYSTEM_PROPERTY_VALUE, sql);
        assertLeftAsWritten("${" + VARIABLE + "}", VARIABLE_VALUE, sql);
    }

    @Test
    void variableTheCallerPassedIsFilledIn(@TempDir Path directory) throws Exception {
        String sql = sqlOf(
            xml(directory, commentOnOrders("${DEPLOY_REGION}")),
            Map.of("DEPLOY_REGION", "north"));

        assertTrue(sql.contains("'north'"), sql);
    }

    @Test
    void variableTheCallerPassedIsFilledInWhateverLetterCaseTheChangelogWritesItIn(
            @TempDir Path directory) throws Exception {
        String sql = sqlOf(
            xml(directory, commentOnOrders("${deploy_region}")),
            Map.of("DEPLOY_REGION", "north"));

        assertTrue(sql.contains("'north'"), sql);
    }

    @Test
    void passingOneVariableDoesNotPassTheOthers(@TempDir Path directory) throws Exception {
        String sql = sqlOf(
            xml(directory, commentOnOrders("${DEPLOY_REGION} ${" + VARIABLE + "}")),
            Map.of("DEPLOY_REGION", "north"));

        assertTrue(sql.contains("'north ${" + VARIABLE + "}'"), sql);
    }

    @Test
    void propertyOfTheChangelogWinsOverAnEnvironmentVariableOfItsName(@TempDir Path directory)
            throws Exception {
        String sql = sqlOf(xml(directory,
            "    <property name=\"" + VARIABLE + "\" value=\"of-the-changelog\"/>\n"
            + commentOnOrders("${" + VARIABLE + "}")));

        assertTrue(sql.contains("'of-the-changelog'"), sql);
    }

    @Test
    void propertyOfTheChangelogWinsOverASystemPropertyOfItsName(@TempDir Path directory)
            throws Exception {
        String sql = sqlOf(xml(directory,
            "    <property name=\"" + SYSTEM_PROPERTY + "\" value=\"of-the-changelog\"/>\n"
            + commentOnOrders("${" + SYSTEM_PROPERTY + "}")));

        assertTrue(sql.contains("'of-the-changelog'"), sql);
    }

    @Test
    void globalPropertyOfTheChangelogWinsOverAPassedVariableOfItsName(@TempDir Path directory)
            throws Exception {
        String sql = sqlOf(
            xml(directory,
                "    <property name=\"DEPLOY_REGION\" value=\"of-the-changelog\"/>\n"
                + commentOnOrders("${DEPLOY_REGION}")),
            Map.of("DEPLOY_REGION", "north"));

        assertTrue(sql.contains("'of-the-changelog'"), sql);
    }

    @Test
    void localPropertyOfTheChangelogWinsOverAPassedVariableOfItsName(@TempDir Path directory)
            throws Exception {
        String sql = sqlOf(
            xml(directory,
                "    <property name=\"DEPLOY_REGION\" value=\"of-the-changelog\""
                + " global=\"false\"/>\n"
                + commentOnOrders("${DEPLOY_REGION}")),
            Map.of("DEPLOY_REGION", "north"));

        assertTrue(sql.contains("'of-the-changelog'"), sql);
    }

    @Test
    void parametersOfLiquibaseItselfAreStillFilledIn(@TempDir Path directory) throws Exception {
        String sql = sqlOf(xml(directory,
            commentOnOrders("${database.typeName} ${LIQUIBASE_EXECUTION_CHANGESET_ID}")));

        assertTrue(sql.contains("'postgresql comment'"), sql);
    }

    private static <T> T withFreshParameters(
            Path directory, Map<String, String> passedVariables,
            ParametersUse<T> use) throws Exception {
        return LiquibaseBridge.withNothingRun(() -> {
            Database database =
                LiquibaseBridge.offlineDatabase(new DirectoryResourceAccessor(directory));
            return use.apply(database, new RefusingChangeLogParameters(database, passedVariables));
        });
    }

    private interface ParametersUse<T> {
        T apply(Database database, RefusingChangeLogParameters parameters) throws Exception;
    }

    @Test
    void noEnvironmentVariableAndNoSystemPropertyIsAnsweredOrSaidToHaveAValue(
            @TempDir Path directory) throws Exception {
        List<String> answered = withFreshParameters(directory, Map.of(), (database, parameters) -> {
            List<String> names = new ArrayList<>(System.getenv().keySet());
            names.addAll(System.getProperties().stringPropertyNames());
            List<String> found = new ArrayList<>();
            for (String name : names) {
                if (parameters.getValue(name, null) != null || parameters.hasValue(name, null)) {
                    found.add(name);
                }
            }
            return found;
        });

        assertEquals(List.of(), answered);
    }

    /**
     * Pins how Liquibase holds the environment. When this fails after a
     * Liquibase upgrade, RefusingChangeLogParameters no longer empties what
     * a `${name}` is looked up in: find where the environment went.
     */
    @Test
    void liquibaseHoldsTheEnvironmentAndTheSystemPropertiesInTheOneListTheBridgeEmpties(
            @TempDir Path directory) throws Exception {
        LiquibaseBridge.withNothingRun(() -> {
            Database database =
                LiquibaseBridge.offlineDatabase(new DirectoryResourceAccessor(directory));
            ChangeLogParameters ofLiquibase = new ChangeLogParameters(database);
            assertEquals(VARIABLE_VALUE, ofLiquibase.getValue(VARIABLE, null));
            assertEquals(SYSTEM_PROPERTY_VALUE, ofLiquibase.getValue(SYSTEM_PROPERTY, null));

            Field field = ChangeLogParameters.class.getDeclaredField(
                RefusingChangeLogParameters.FIELD_OF_THE_ENVIRONMENT);
            field.setAccessible(true);
            Collection<?> held = (Collection<?>) field.get(ofLiquibase);
            assertEquals(System.getenv().size() + System.getProperties().size(), held.size());
            held.clear();

            assertNull(ofLiquibase.getValue(VARIABLE, null));
            assertNull(ofLiquibase.getValue(SYSTEM_PROPERTY, null));
            assertEquals("postgresql", ofLiquibase.getValue("database.typeName", null));
            return null;
        });
    }

    @Test
    void systemPropertyAChangelogAskedForIsNamedOnceAsTheJvmSpellsIt(@TempDir Path directory)
            throws Exception {
        Set<String> notFilledIn = withFreshParameters(directory, Map.of(), (database, parameters) -> {
            parameters.expandExpressions("${USER.DIR} ${user.dir} ${no.such.property}", null);
            return parameters.systemPropertiesNotFilledIn();
        });

        assertEquals(Set.of("user.dir"), notFilledIn);
    }

    @Test
    void passedVariablesAreTheNamedOnesThatAreSet() {
        Map<String, String> variables = RefusingChangeLogParameters.setVariablesOf(
            List.of(VARIABLE, "BRIDGE_TEST_VARIABLE_THAT_IS_NOT_SET"));

        assertEquals(Map.of(VARIABLE, VARIABLE_VALUE), variables);
    }

    /** A variable of the tests' environment other than VARIABLE, whose value is long enough to look for. */
    private static Map.Entry<String, String> anotherVariable() {
        return System.getenv().entrySet().stream()
            .filter(variable -> !variable.getKey().equalsIgnoreCase(VARIABLE)
                && variable.getKey().matches("[A-Za-z_][A-Za-z0-9_]*")
                && variable.getValue().length() >= 4
                && !VARIABLE_VALUE.contains(variable.getValue())
                && !variable.getValue().contains("'"))
            .findFirst()
            .orElseThrow(() -> new AssertionError(
                "the tests need a second variable in their environment"));
    }

    @Test
    void runWithAPassEnvArgumentFillsInThatVariableAndNoOtherOneOfItsEnvironment(
            @TempDir Path directory) throws Exception {
        Map.Entry<String, String> other = anotherVariable();
        Path changelog = xml(directory,
            commentOnOrders("${" + VARIABLE + "} ${" + other.getKey() + "}"));

        String json = LiquibaseBridge.outputFor(LiquibaseBridge.Arguments.parse(
            new String[] {"--changelog", changelog.toString(), "--pass-env", VARIABLE}));

        LiquibaseBridge.ChangesetEntry[] changesets =
            new Gson().fromJson(json, LiquibaseBridge.ChangesetEntry[].class);
        assertEquals(1, changesets.length);
        String sql = changesets[0].sql;
        assertTrue(sql.contains("'" + VARIABLE_VALUE + " ${" + other.getKey() + "}'"), sql);
        assertFalse(sql.contains(other.getValue()), sql);
    }

    @Test
    void mainAnswersTheProtocolArgumentWithTheProtocolLineAndPrintsNothingElse() {
        PrintStream stdout = System.out;
        PrintStream stderr = System.err;
        ByteArrayOutputStream printed = new ByteArrayOutputStream();
        ByteArrayOutputStream reported = new ByteArrayOutputStream();
        System.setOut(new PrintStream(printed, true, StandardCharsets.UTF_8));
        System.setErr(new PrintStream(reported, true, StandardCharsets.UTF_8));
        try {
            LiquibaseBridge.main(new String[] {"--bridge-protocol"});
        } finally {
            System.setOut(stdout);
            System.setErr(stderr);
        }

        assertEquals(
            "pg-migration-lint bridge protocol 2" + System.lineSeparator(),
            printed.toString(StandardCharsets.UTF_8));
        assertEquals("", reported.toString(StandardCharsets.UTF_8));
    }

    @Test
    void protocolArgumentNextToAnotherArgumentIsNotAQuestionForTheProtocol() {
        assertFalse(LiquibaseBridge.asksForTheProtocol(
            new String[] {"--bridge-protocol", "--changelog", "master.xml"}));
        assertThrows(IllegalArgumentException.class, () -> LiquibaseBridge.Arguments.parse(
            new String[] {"--changelog", "master.xml", "--bridge-protocol"}));
    }

    @Test
    void passedVariableIsSaidToHaveAValueInAnyLetterCase(@TempDir Path directory)
            throws Exception {
        List<Boolean> said = withFreshParameters(
            directory, Map.of("DEPLOY_REGION", "north"), (database, parameters) -> List.of(
                parameters.hasValue("DEPLOY_REGION", null),
                parameters.hasValue("deploy_region", null),
                parameters.hasValue("TENANT_OF_NO_ONE", null)));

        assertEquals(List.of(true, true, false), said);
    }

    @Test
    void liquibaseThatStillAnswersTheEnvironmentIsFoundByTheCheck(@TempDir Path directory)
            throws Exception {
        LiquibaseBridge.withNothingRun(() -> {
            Database database =
                LiquibaseBridge.offlineDatabase(new DirectoryResourceAccessor(directory));
            ChangeLogParameters withTheEnvironment = new ChangeLogParameters(database);

            assertThrows(
                RefusingChangeLogParameters.EnvironmentStillReadableException.class,
                () -> RefusingChangeLogParameters.requireTheEnvironmentIsNotAnswered(
                    name -> withTheEnvironment.getValue(name, null)));
            return null;
        });
    }

    private static final List<String> PARAMETERS_OF_LIQUIBASE = List.of(
        "database.autoIncrementClause", "database.currentDateTimeFunction",
        "database.databaseChangeLogLockTableName", "database.databaseChangeLogTableName",
        "database.databaseMajorVersion", "database.databaseMinorVersion",
        "database.databaseProductName", "database.databaseProductVersion",
        "database.defaultCatalogName", "database.defaultSchemaName",
        "database.defaultSchemaNamePrefix", "database.lineComment",
        "database.liquibaseSchemaName", "database.typeName", "database.isSafeToRunUpdate",
        "database.requiresPassword", "database.requiresUsername",
        "database.supportsForeignKeyDisable", "database.supportsInitiallyDeferrableColumns",
        "database.supportsRestrictForeignKeys", "database.supportsSchemas",
        "database.supportsSequences", "database.supportsTablespaces",
        "database.supportsNotNullConstraintNames");

    @Test
    void parametersOfLiquibaseDoNotEchoItsConfigurationFromSystemProperties(
            @TempDir Path directory) throws Exception {
        List<String> settings = List.of(
            GlobalConfiguration.DATABASECHANGELOG_TABLE_NAME.getKey(),
            GlobalConfiguration.DATABASECHANGELOGLOCK_TABLE_NAME.getKey(),
            GlobalConfiguration.LIQUIBASE_SCHEMA_NAME.getKey(),
            GlobalConfiguration.LIQUIBASE_CATALOG_NAME.getKey(),
            "liquibase.command.defaultSchemaName", "liquibase.command.defaultCatalogName",
            "liquibase.defaultSchemaName", "liquibase.defaultCatalogName");
        settings.forEach(setting -> System.setProperty(setting, "echoed_setting"));
        try {
            StringBuilder remarks = new StringBuilder();
            PARAMETERS_OF_LIQUIBASE.forEach(name -> remarks.append("${").append(name).append("} "));

            String sql = sqlOf(xml(directory, commentOnOrders(remarks.toString())));

            assertFalse(sql.toLowerCase().contains("echoed_setting"), sql);
        } finally {
            settings.forEach(System::clearProperty);
        }
    }

    @Test
    void namesOfTheTablesAndTheSchemaOfLiquibaseAreItsDefaults(@TempDir Path directory)
            throws Exception {
        String sql = sqlOf(xml(directory, commentOnOrders(
            "${database.databaseChangeLogTableName} ${database.databaseChangeLogLockTableName}"
            + " ${database.liquibaseSchemaName}")));

        assertTrue(sql.contains("'databasechangelog databasechangeloglock public'"), sql);
    }

    @Test
    void systemPropertyNamedAndValuedLikeAParameterOfLiquibaseDoesNotFailTheRun(
            @TempDir Path directory) throws Exception {
        System.setProperty("database.typeName", "postgresql");
        try {
            assertDoesNotThrow(() -> withFreshParameters(directory, Map.of(),
                (database, parameters) -> parameters.getValue("database.typeName", null)));
        } finally {
            System.clearProperty("database.typeName");
        }
    }

    @Test
    void systemPropertyNamedLikeAParameterOfLiquibaseIsNotFilledInForIt(@TempDir Path directory)
            throws Exception {
        System.setProperty("database.typeName", "of-the-system-property");
        try {
            String sql = sqlOf(xml(directory, commentOnOrders("${database.typeName}")));

            assertTrue(sql.contains("'postgresql'"), sql);
        } finally {
            System.clearProperty("database.typeName");
        }
    }

    @Test
    void passEnvArgumentsNameThePassedVariables() {
        LiquibaseBridge.Arguments arguments = LiquibaseBridge.Arguments.parse(new String[] {
            "--pass-env", "DEPLOY_REGION", "--changelog", "master.xml", "--pass-env", "TENANT"});

        assertEquals(List.of("DEPLOY_REGION", "TENANT"), arguments.passedVariables);
    }

    @Test
    void passEnvArgumentWithoutANameIsRejected() {
        IllegalArgumentException failure = assertThrows(IllegalArgumentException.class,
            () -> LiquibaseBridge.Arguments.parse(
                new String[] {"--changelog", "master.xml", "--pass-env"}));

        assertEquals("--pass-env needs a value", failure.getMessage());
    }
}
