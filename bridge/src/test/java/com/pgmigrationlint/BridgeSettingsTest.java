package com.pgmigrationlint;

import liquibase.GlobalConfiguration;
import liquibase.Scope;
import liquibase.change.Change;
import liquibase.change.ChangeFactory;
import liquibase.database.Database;
import liquibase.executor.Executor;
import liquibase.executor.ExecutorService;
import liquibase.executor.LoggingExecutor;
import liquibase.parser.ChangeLogParser;
import liquibase.parser.ChangeLogParserFactory;
import liquibase.plugin.AbstractPluginFactory;
import liquibase.resource.DirectoryResourceAccessor;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.lang.reflect.Method;
import java.nio.file.Path;
import java.util.Collection;
import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

/** The settings the bridge works under cannot be loosened from outside it. */
class BridgeSettingsTest {

    @Test
    void secureParsingStaysOnWhenASystemPropertyTurnsItOff() throws Exception {
        String key = GlobalConfiguration.SECURE_PARSING.getKey();
        System.setProperty(key, "false");
        try {
            assertFalse(GlobalConfiguration.SECURE_PARSING.getCurrentValue());

            assertTrue(LiquibaseBridge.withNothingRun(
                () -> GlobalConfiguration.SECURE_PARSING.getCurrentValue()));
        } finally {
            System.clearProperty(key);
        }
    }

    @Test
    void sqlIsGeneratedUnderALoggingExecutorAsUpdateSqlGeneratesIt(@TempDir Path directory)
            throws Exception {
        Executor executor = LiquibaseBridge.withNothingRun(() -> {
            Database database =
                LiquibaseBridge.offlineDatabase(new DirectoryResourceAccessor(directory));
            return Scope.getCurrentScope().getSingleton(ExecutorService.class)
                .getExecutor("jdbc", database);
        });

        assertInstanceOf(LoggingExecutor.class, executor);
    }

    @Test
    void changesAreToldNotToExecute() throws Exception {
        assertEquals(Boolean.FALSE, LiquibaseBridge.withNothingRun(
            () -> Scope.getCurrentScope().get(Change.SHOULD_EXECUTE, Boolean.class)));
    }

    @Test
    void customChangeIsTheOneThatLoadsNoClass() throws Exception {
        Change customChange = LiquibaseBridge.withNothingRun(
            () -> Scope.getCurrentScope().getSingleton(ChangeFactory.class)
                .create("customChange"));

        assertEquals(CustomChangeNotLoaded.class, customChange.getClass());
    }

    @Test
    void createTableIsTheOneThatListsForeignKeysInColumnOrder() throws Exception {
        Change createTable = LiquibaseBridge.withNothingRun(
            () -> Scope.getCurrentScope().getSingleton(ChangeFactory.class)
                .create("createTable"));

        assertEquals(CreateTableInColumnOrder.class, createTable.getClass());
    }

    @Test
    void liquibasesOwnCreateTableIsNotLeftRegistered() throws Exception {
        List<String> registered = LiquibaseBridge.withNothingRun(() -> {
            ChangeFactory changeFactory = Scope.getCurrentScope().getSingleton(ChangeFactory.class);
            Method allRegistered =
                AbstractPluginFactory.class.getDeclaredMethod("findAllInstances");
            allRegistered.setAccessible(true);
            Collection<?> changes = (Collection<?>) allRegistered.invoke(changeFactory);
            return changes.stream()
                .map(Change.class::cast)
                .filter(change -> changeFactory.getChangeMetaData(change).getName()
                    .equals("createTable"))
                .map(change -> change.getClass().getName())
                .toList();
        });

        assertEquals(List.of("com.pgmigrationlint.CreateTableInColumnOrder"), registered);
    }

    private static Class<?> parserOf(String changelog) throws Exception {
        ChangeLogParser parser = LiquibaseBridge.withNothingRun(
            () -> ChangeLogParserFactory.getInstance().getParser(changelog, null));
        return parser.getClass();
    }

    @Test
    void xmlYamlAndJsonChangelogsAreParsedByTheParsersThatLoadNoClassOfAnIncludeAll()
            throws Exception {
        assertEquals(ParsersThatLoadNoClass.Xml.class, parserOf("changelog.xml"));
        assertEquals(ParsersThatLoadNoClass.Yaml.class, parserOf("changelog.yaml"));
        assertEquals(ParsersThatLoadNoClass.Yaml.class, parserOf("changelog.yml"));
        assertEquals(ParsersThatLoadNoClass.Json.class, parserOf("changelog.json"));
    }

    @Test
    void noParserOfLiquibaseThatLoadsTheClassOfAnIncludeAllIsLeftRegistered() throws Exception {
        List<String> parsers = LiquibaseBridge.withNothingRun(
            () -> ChangeLogParserFactory.getInstance().getParsers().stream()
                .map(parser -> parser.getClass().getName())
                .sorted()
                .toList());

        assertEquals(
            List.of(
                "com.pgmigrationlint.ParsersThatLoadNoClass$Json",
                "com.pgmigrationlint.ParsersThatLoadNoClass$Xml",
                "com.pgmigrationlint.ParsersThatLoadNoClass$Yaml",
                "liquibase.parser.core.formattedsql.FormattedSqlChangeLogParser",
                "liquibase.parser.core.sql.SqlChangeLogParser"),
            parsers);
    }

    @Test
    void contextClassLoaderLoadsNoClassAndStillServesResources() throws Exception {
        ClassLoader contextClassLoader = LiquibaseBridge.withNothingRun(
            () -> Thread.currentThread().getContextClassLoader());

        assertThrows(ClassNotFoundException.class,
            () -> contextClassLoader.loadClass(ConstructionRecorder.class.getName()));
        assertThrows(ClassNotFoundException.class,
            () -> Class.forName("java.lang.String", true, contextClassLoader));
        assertNotNull(contextClassLoader.getResource(
            "www.liquibase.org/xml/ns/dbchangelog/dbchangelog-latest.xsd"));
    }
}
