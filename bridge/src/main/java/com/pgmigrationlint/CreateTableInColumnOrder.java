package com.pgmigrationlint;

import liquibase.change.ChangeMetaData;
import liquibase.change.DatabaseChange;
import liquibase.change.core.CreateTableChange;
import liquibase.statement.ForeignKeyConstraint;
import liquibase.statement.core.CreateTableStatement;

import java.util.LinkedHashSet;
import java.util.Set;

/**
 * Stands in for Liquibase's createTable while the bridge reads a changelog,
 * so that the foreign keys of the table come out in the order the changelog
 * lists the columns that carry them.
 *
 * Liquibase keeps the foreign keys of a CREATE TABLE in a hash set of
 * objects without hashCode, so the order of the `CONSTRAINT ... FOREIGN KEY`
 * clauses follows identity hashes: it differs between JVM versions, numbers
 * of processors and garbage collectors. The statement here keeps them in
 * the order they are added, which is the order of the columns.
 *
 * Nothing else of the change or its SQL differs from Liquibase's.
 */
@DatabaseChange(
    name = CreateTableInColumnOrder.NAME,
    description = "Creates a table",
    priority = ChangeMetaData.PRIORITY_DEFAULT)
public class CreateTableInColumnOrder extends CreateTableChange {

    static final String NAME = "createTable";

    @Override
    protected CreateTableStatement generateCreateTableStatement() {
        return new ForeignKeysInOrderAdded(super.generateCreateTableStatement());
    }

    /**
     * Liquibase adds to and reads the foreign keys through the getter alone,
     * so the set answered there is the only one in use.
     */
    private static final class ForeignKeysInOrderAdded extends CreateTableStatement {

        private final Set<ForeignKeyConstraint> foreignKeyConstraints = new LinkedHashSet<>();

        ForeignKeysInOrderAdded(CreateTableStatement empty) {
            super(empty.getCatalogName(), empty.getSchemaName(), empty.getTableName(),
                empty.getRemarks(), empty.getTableType(), empty.isIfNotExists(),
                empty.isRowDependencies());
        }

        @Override
        public Set<ForeignKeyConstraint> getForeignKeyConstraints() {
            return foreignKeyConstraints;
        }
    }
}
