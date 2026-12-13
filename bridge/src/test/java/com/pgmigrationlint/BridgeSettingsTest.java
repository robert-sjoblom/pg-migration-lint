package com.pgmigrationlint;

import liquibase.GlobalConfiguration;
import liquibase.Scope;
import liquibase.change.Change;
import liquibase.change.ChangeFactory;
import liquibase.database.Database;
import liquibase.executor.Executor;
import liquibase.executor.ExecutorService;
import liquibase.executor.LoggingExecutor;
import liquibase.resource.DirectoryResourceAccessor;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.nio.file.Path;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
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
}
