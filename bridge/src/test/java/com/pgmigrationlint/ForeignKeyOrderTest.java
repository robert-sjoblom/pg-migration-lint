package com.pgmigrationlint;

import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import java.util.stream.Collectors;

import static org.junit.jupiter.api.Assertions.assertEquals;

/**
 * The foreign keys of a createTable come out in the order the changelog
 * lists the columns that carry them. Liquibase keeps them in a hash set of
 * objects without hashCode, so its own order follows identity hashes, which
 * differ between JVMs and machines. Nothing else of the SQL differs from
 * Liquibase's.
 *
 * Twelve foreign keys have 479001600 orders, so a test that passes has not
 * met the listed order by chance.
 */
class ForeignKeyOrderTest {

    /** Neither alphabetical nor reverse alphabetical, as columns or as constraint names. */
    private static final List<String> REFERENCING_COLUMNS = List.of(
        "mast", "anchor", "tiller", "bow", "keel", "stern",
        "rudder", "deck", "hull", "sail", "cabin", "galley");

    private static final Pattern FOREIGN_KEY_COLUMN = Pattern.compile("FOREIGN KEY \\((\\w+)\\)");
    private static final Pattern UNIQUE_COLUMN = Pattern.compile("UNIQUE \\((\\w+)\\)");

    @TempDir
    Path directory;

    @Test
    void foreignKeysOfAnXmlCreateTableFollowItsColumns() throws Exception {
        String sql = sqlOf("master.xml", ChangelogText.XML_HEADER
            + "    <changeSet id=\"ship\" author=\"alice\">\n"
            + "        <createTable tableName=\"ship\">\n"
            + "            <column name=\"id\" type=\"bigint\"><constraints primaryKey=\"true\"/></column>\n"
            + REFERENCING_COLUMNS.stream().map(ForeignKeyOrderTest::xmlColumn).collect(Collectors.joining())
            + "        </createTable>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");

        assertEquals(REFERENCING_COLUMNS, columnsOf(FOREIGN_KEY_COLUMN, sql), sql);
    }

    @Test
    void foreignKeysOfAYamlCreateTableFollowItsColumns() throws Exception {
        String sql = sqlOf("master.yaml", "databaseChangeLog:\n"
            + "  - changeSet:\n"
            + "      id: ship\n"
            + "      author: alice\n"
            + "      changes:\n"
            + "        - createTable:\n"
            + "            tableName: ship\n"
            + "            columns:\n"
            + REFERENCING_COLUMNS.stream().map(ForeignKeyOrderTest::yamlColumn).collect(Collectors.joining()));

        assertEquals(REFERENCING_COLUMNS, columnsOf(FOREIGN_KEY_COLUMN, sql), sql);
    }

    @Test
    void foreignKeysOfEveryTableOfAChangesetFollowItsColumns() throws Exception {
        StringBuilder changelog = new StringBuilder(ChangelogText.XML_HEADER)
            .append("    <changeSet id=\"fleet\" author=\"alice\">\n");
        for (int table = 0; table < 20; table++) {
            changelog.append("        <createTable tableName=\"ship_").append(table).append("\">\n")
                .append(REFERENCING_COLUMNS.stream()
                    .map(ForeignKeyOrderTest::xmlColumn).collect(Collectors.joining()))
                .append("        </createTable>\n");
        }
        changelog.append("    </changeSet>\n</databaseChangeLog>\n");

        List<String> statements = sqlOf("master.xml", changelog.toString()).lines()
            .filter(line -> line.contains("CREATE TABLE"))
            .collect(Collectors.toList());

        assertEquals(20, statements.size());
        for (String statement : statements) {
            assertEquals(REFERENCING_COLUMNS, columnsOf(FOREIGN_KEY_COLUMN, statement), statement);
        }
    }

    @Test
    void uniqueConstraintsStayInLiquibasesOrderUnnamedOnesThenNamedOnesEachByColumn()
            throws Exception {
        List<String> named = List.of("tiller", "keel", "deck", "cabin");
        String sql = sqlOf("master.xml", ChangelogText.XML_HEADER
            + "    <changeSet id=\"ship\" author=\"alice\">\n"
            + "        <createTable tableName=\"ship\">\n"
            + REFERENCING_COLUMNS.stream()
                .map(column -> "            <column name=\"" + column + "\" type=\"bigint\">"
                    + "<constraints unique=\"true\""
                    + (named.contains(column) ? " uniqueConstraintName=\"uq_" + column + "\"" : "")
                    + "/></column>\n")
                .collect(Collectors.joining())
            + "        </createTable>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");

        List<String> unnamedThenNamed = new ArrayList<>(REFERENCING_COLUMNS);
        unnamedThenNamed.removeAll(named);
        unnamedThenNamed.addAll(named);
        assertEquals(unnamedThenNamed, columnsOf(UNIQUE_COLUMN, sql), sql);
    }

    @Test
    void theSqlOfACreateTableIsLiquibasesInEveryOtherRespect() throws Exception {
        String sql = sqlOf("master.xml", ChangelogText.XML_HEADER
            + "    <changeSet id=\"ship\" author=\"alice\">\n"
            + "        <createTable tableName=\"ship\" schemaName=\"fleet\">\n"
            + "            <column name=\"id\" type=\"bigint\"><constraints primaryKey=\"true\"/></column>\n"
            + "            <column name=\"port_id\" type=\"bigint\"><constraints nullable=\"false\""
            + " foreignKeyName=\"fk_ship_port\" referencedTableSchemaName=\"harbour\""
            + " referencedTableName=\"port\" referencedColumnNames=\"id\" deleteCascade=\"true\""
            + " deferrable=\"true\" initiallyDeferred=\"true\"/></column>\n"
            + "            <column name=\"owner_id\" type=\"bigint\"><constraints unique=\"true\""
            + " foreignKeyName=\"fk_ship_owner\" references=\"owner(id)\"/></column>\n"
            + "        </createTable>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n");

        assertEquals(
            "CREATE TABLE fleet.ship (id BIGINT NOT NULL, port_id BIGINT NOT NULL, owner_id BIGINT,"
            + " CONSTRAINT ship_pkey PRIMARY KEY (id),"
            + " CONSTRAINT fk_ship_port FOREIGN KEY (port_id) REFERENCES harbour.port(id)"
            + " ON DELETE CASCADE INITIALLY DEFERRED DEFERRABLE,"
            + " CONSTRAINT fk_ship_owner FOREIGN KEY (owner_id) REFERENCES owner(id),"
            + " UNIQUE (owner_id));",
            sql);
    }

    @Test
    void anUnloggedTableCreatedIfNotExistsKeepsBoth() throws Exception {
        assertEquals(
            "CREATE UNLOGGED TABLE IF NOT EXISTS ship (id BIGINT);",
            sqlOf("master.yaml", createTableWith("tableType: UNLOGGED", "ifNotExists: true")));
    }

    @Test
    void aTemporaryTableStaysTemporary() throws Exception {
        assertEquals(
            "CREATE TEMPORARY TABLE ship (id BIGINT);",
            sqlOf("master.yaml", createTableWith("tableType: TEMPORARY")));
    }

    @Test
    void aTableWithoutIfNotExistsIsCreatedWithoutIt() throws Exception {
        assertEquals(
            "CREATE TABLE ship (id BIGINT);",
            sqlOf("master.yaml", createTableWith("ifNotExists: false")));
    }

    private static String createTableWith(String... attributes) {
        StringBuilder changelog = new StringBuilder("databaseChangeLog:\n"
            + "  - changeSet:\n"
            + "      id: ship\n"
            + "      author: alice\n"
            + "      changes:\n"
            + "        - createTable:\n"
            + "            tableName: ship\n");
        for (String attribute : attributes) {
            changelog.append("            ").append(attribute).append("\n");
        }
        return changelog.append("            columns:\n"
            + "              - column:\n"
            + "                  name: id\n"
            + "                  type: bigint\n").toString();
    }

    private static String xmlColumn(String column) {
        return "            <column name=\"" + column + "\" type=\"bigint\">"
            + "<constraints foreignKeyName=\"fk_" + column + "\" references=\"" + column + "(id)\"/>"
            + "</column>\n";
    }

    private static String yamlColumn(String column) {
        return "              - column:\n"
            + "                  name: " + column + "\n"
            + "                  type: bigint\n"
            + "                  constraints:\n"
            + "                    foreignKeyName: fk_" + column + "\n"
            + "                    references: " + column + "(id)\n";
    }

    private String sqlOf(String fileName, String changelog) throws Exception {
        Path file = directory.resolve(fileName);
        Files.writeString(file, changelog);
        List<LiquibaseBridge.ChangesetEntry> entries = LiquibaseBridge.processChangelog(file.toString());
        assertEquals(1, entries.size());
        return entries.get(0).sql.strip();
    }

    private static List<String> columnsOf(Pattern clause, String sql) {
        List<String> columns = new ArrayList<>();
        Matcher matcher = clause.matcher(sql);
        while (matcher.find()) {
            columns.add(matcher.group(1));
        }
        return columns;
    }
}
