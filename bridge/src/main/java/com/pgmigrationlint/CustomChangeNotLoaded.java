package com.pgmigrationlint;

import liquibase.change.AbstractChange;
import liquibase.change.ChangeMetaData;
import liquibase.change.DatabaseChange;
import liquibase.database.Database;
import liquibase.exception.ValidationErrors;
import liquibase.parser.core.ParsedNode;
import liquibase.parser.core.ParsedNodeException;
import liquibase.resource.ResourceAccessor;
import liquibase.statement.SqlStatement;

/**
 * Stands in for Liquibase's customChange while the bridge reads a changelog.
 * Liquibase's own class loads the class the changelog names and calls its
 * constructor while the changelog is parsed. This one keeps the name and
 * loads nothing, so a changelog cannot make the bridge run code.
 */
@DatabaseChange(
    name = CustomChangeNotLoaded.NAME,
    description = "A customChange whose class the bridge does not load",
    priority = ChangeMetaData.PRIORITY_DEFAULT)
public class CustomChangeNotLoaded extends AbstractChange {

    static final String NAME = "customChange";

    private String className;

    String className() {
        return className;
    }

    @Override
    public void load(ParsedNode parsedNode, ResourceAccessor resourceAccessor)
            throws ParsedNodeException {
        className = parsedNode.getChildValue(null, "class", String.class);
    }

    @Override
    public boolean supports(Database database) {
        return true;
    }

    @Override
    public ValidationErrors validate(Database database) {
        return new ValidationErrors();
    }

    @Override
    public SqlStatement[] generateStatements(Database database) {
        return SqlStatement.EMPTY_SQL_STATEMENT;
    }

    @Override
    public String getConfirmationMessage() {
        return "customChange " + className + " is not run";
    }
}
