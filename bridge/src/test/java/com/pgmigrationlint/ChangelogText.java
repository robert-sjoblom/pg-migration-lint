package com.pgmigrationlint;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.stream.Collectors;

/**
 * Writes one changelog in each format that has elements which take a path:
 * XML, YAML and JSON. A formatted SQL changelog has none.
 */
enum ChangelogText {
    XML("master.xml"),
    YAML("master.yaml"),
    JSON("master.json");

    static final String XML_HEADER =
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
        + "<databaseChangeLog xmlns=\"http://www.liquibase.org/xml/ns/dbchangelog\"\n"
        + "    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n"
        + "    xsi:schemaLocation=\"http://www.liquibase.org/xml/ns/dbchangelog\n"
        + "    http://www.liquibase.org/xml/ns/dbchangelog/dbchangelog-4.20.xsd\">\n";

    /** The property a property file of the tests defines. */
    static final String PROPERTY = "leaked";

    final String fileName;

    ChangelogText(String fileName) {
        this.fileName = fileName;
    }

    /** An element of a changelog: one that takes a path, or a changeset. */
    static final class Element {
        final String name;
        final String pathAttribute;
        final String path;
        final Boolean relativeToChangelogFile;
        final Boolean errorIfMissing;
        final String sql;

        private Element(String name, String pathAttribute, String path,
                Boolean relativeToChangelogFile, Boolean errorIfMissing, String sql) {
            this.name = name;
            this.pathAttribute = pathAttribute;
            this.path = path;
            this.relativeToChangelogFile = relativeToChangelogFile;
            this.errorIfMissing = errorIfMissing;
            this.sql = sql;
        }

        Element withPath(String otherPath) {
            return new Element(
                name, pathAttribute, otherPath, relativeToChangelogFile, errorIfMissing, sql);
        }

        Element withErrorIfMissing(boolean otherErrorIfMissing) {
            return new Element(
                name, pathAttribute, path, relativeToChangelogFile, otherErrorIfMissing, sql);
        }

        @Override
        public String toString() {
            return String.valueOf(relativeToChangelogFile);
        }
    }

    static Element propertyFile(String path, boolean relativeToChangelogFile) {
        return new Element("property", "file", path, relativeToChangelogFile, null, null);
    }

    static Element include(String path, boolean relativeToChangelogFile) {
        return new Element("include", "file", path, relativeToChangelogFile, null, null);
    }

    static Element includeAll(String path, boolean relativeToChangelogFile) {
        return new Element("includeAll", "path", path, relativeToChangelogFile, null, null);
    }

    /** A changeset whose SQL holds the value of PROPERTY. */
    static Element selectTheProperty() {
        return new Element("changeSet", null, null, null, null,
            "SELECT '${" + PROPERTY + "}'");
    }

    static Element createTable(String table) {
        return new Element("changeSet", null, null, null, null,
            "CREATE TABLE " + table + " (id integer)");
    }

    Path write(Path directory, List<Element> elements) throws Exception {
        Path file = directory.resolve(fileName);
        Files.writeString(file, of(elements));
        return file;
    }

    String of(List<Element> elements) {
        switch (this) {
            case XML:
                return XML_HEADER
                    + elements.stream().map(ChangelogText::xml).collect(Collectors.joining())
                    + "</databaseChangeLog>\n";
            case YAML:
                return "databaseChangeLog:\n"
                    + elements.stream().map(ChangelogText::yaml).collect(Collectors.joining());
            default:
                return "{\"databaseChangeLog\": [\n"
                    + elements.stream().map(ChangelogText::json).collect(Collectors.joining(",\n"))
                    + "\n]}\n";
        }
    }

    private static String idOf(Element changeSet) {
        return "changeset-" + Integer.toHexString(changeSet.sql.hashCode());
    }

    private static String xml(Element element) {
        if (element.sql != null) {
            return "    <changeSet id=\"" + idOf(element) + "\" author=\"alice\">\n"
                + "        <sql>" + element.sql + "</sql>\n"
                + "    </changeSet>\n";
        }
        return "    <" + element.name + " " + element.pathAttribute + "=\"" + element.path + "\""
            + " relativeToChangelogFile=\"" + element.relativeToChangelogFile + "\""
            + (element.errorIfMissing == null ? ""
                : " errorIfMissing=\"" + element.errorIfMissing + "\"")
            + "/>\n";
    }

    private static String yaml(Element element) {
        if (element.sql != null) {
            return "  - changeSet:\n"
                + "      id: " + idOf(element) + "\n"
                + "      author: alice\n"
                + "      changes:\n"
                + "        - sql:\n"
                + "            sql: \"" + element.sql + "\"\n";
        }
        return "  - " + element.name + ":\n"
            + "      " + element.pathAttribute + ": \"" + element.path + "\"\n"
            + "      relativeToChangelogFile: " + element.relativeToChangelogFile + "\n"
            + (element.errorIfMissing == null ? ""
                : "      errorIfMissing: " + element.errorIfMissing + "\n");
    }

    private static String json(Element element) {
        if (element.sql != null) {
            return "  {\"changeSet\": {\"id\": \"" + idOf(element) + "\", \"author\": \"alice\","
                + " \"changes\": [{\"sql\": {\"sql\": \"" + element.sql + "\"}}]}}";
        }
        return "  {\"" + element.name + "\": {\"" + element.pathAttribute + "\": \""
            + element.path + "\", \"relativeToChangelogFile\": " + element.relativeToChangelogFile
            + (element.errorIfMissing == null ? ""
                : ", \"errorIfMissing\": " + element.errorIfMissing)
            + "}}";
    }
}
