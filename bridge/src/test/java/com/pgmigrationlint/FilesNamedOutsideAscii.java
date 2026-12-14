package com.pgmigrationlint;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

/**
 * Writes changelogs whose file and directory names hold characters outside
 * ASCII. It is a program of its own because only a JVM under a UTF-8 locale
 * can create such files: Utf8UnderEveryLocaleTest starts it under one,
 * whatever locale the tests themselves run under.
 */
final class FilesNamedOutsideAscii {

    static final String INCLUDED_CHANGELOG = "tabeller/smörgås.xml";
    static final String SQL_FILE = "sql/blåbär.sql";
    static final String DIRECTORY_OF_AN_INCLUDE_ALL = "alla";
    static final String CHANGELOG_OF_THE_INCLUDE_ALL = "alla/001-första.sql";
    static final String DIRECTORY_WITH_A_CHANGELOG_AND_A_README = "mixed";
    static final String DIRECTORY_WITH_ONLY_A_README = "readme-only";
    static final String README = "LÄSMIG.md";
    static final List<String> CHANGELOGS_BESIDE_ONE_NAMED_IN_ASCII =
        List.of("002-första.sql", "002-första.xml", "002-första.myxml", "002-förstaxml");
    static final String DIRECTORY_NAMED_OUTSIDE_ASCII = "ändringar";
    static final String CHANGELOG_IN_THAT_DIRECTORY = "huvud.xml";
    static final String CHANGELOG_NAMED_OUTSIDE_ASCII = "huvud-ö.xml";

    private FilesNamedOutsideAscii() {
    }

    public static void main(String[] args) throws IOException {
        Path directory = Path.of(args[0]);
        write(directory.resolve(INCLUDED_CHANGELOG), xmlThatCreates("included"));
        write(directory.resolve(SQL_FILE), "CREATE TABLE from_a_sql_file (id bigint);\n");
        write(directory.resolve(CHANGELOG_OF_THE_INCLUDE_ALL),
            formattedSqlThatCreates("found_by_include_all"));
        write(directory.resolve(DIRECTORY_WITH_A_CHANGELOG_AND_A_README).resolve(README),
            "Not a changelog.\n");
        write(directory.resolve(DIRECTORY_WITH_A_CHANGELOG_AND_A_README).resolve("001-orders.sql"),
            formattedSqlThatCreates("beside_a_readme"));
        for (String changelog : CHANGELOGS_BESIDE_ONE_NAMED_IN_ASCII) {
            Path besideOneInAscii = directory.resolve(directoryWithOneInAsciiAnd(changelog));
            write(besideOneInAscii.resolve("001-orders.sql"),
                formattedSqlThatCreates("named_in_ascii"));
            write(besideOneInAscii.resolve(changelog), changelog.endsWith(".sql")
                ? formattedSqlThatCreates("named_outside_ascii")
                : xmlThatCreates("named_outside_ascii"));
        }
        write(directory.resolve(DIRECTORY_WITH_ONLY_A_README).resolve(README),
            "Not a changelog.\n");
        write(directory.resolve(DIRECTORY_NAMED_OUTSIDE_ASCII).resolve(CHANGELOG_IN_THAT_DIRECTORY),
            xmlThatCreates("in_a_directory_named_outside_ascii"));
        write(directory.resolve(CHANGELOG_NAMED_OUTSIDE_ASCII),
            xmlThatCreates("in_a_changelog_named_outside_ascii"));
    }

    static String directoryWithOneInAsciiAnd(String changelog) {
        return "beside-" + CHANGELOGS_BESIDE_ONE_NAMED_IN_ASCII.indexOf(changelog);
    }

    private static String xmlThatCreates(String table) {
        return ChangelogText.XML_HEADER
            + "    <changeSet id=\"" + table + "\" author=\"dev\">\n"
            + "        <createTable tableName=\"" + table + "\">"
            + "<column name=\"id\" type=\"bigint\"/></createTable>\n"
            + "    </changeSet>\n"
            + "</databaseChangeLog>\n";
    }

    private static String formattedSqlThatCreates(String table) {
        return "--liquibase formatted sql\n\n--changeset dev:" + table + "\n"
            + "CREATE TABLE " + table + " (id bigint);\n";
    }

    private static void write(Path file, String content) throws IOException {
        Files.createDirectories(file.getParent());
        Files.write(file, content.getBytes(StandardCharsets.UTF_8));
    }
}
