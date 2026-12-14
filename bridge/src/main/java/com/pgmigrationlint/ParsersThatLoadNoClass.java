package com.pgmigrationlint;

import liquibase.changelog.ChangeLogParameters;
import liquibase.changelog.DatabaseChangeLog;
import liquibase.exception.ChangeLogParseException;
import liquibase.parser.ChangeLogParser;
import liquibase.parser.ChangeLogParserFactory;
import liquibase.parser.core.ParsedNode;
import liquibase.parser.core.ParsedNodeException;
import liquibase.parser.core.json.JsonChangeLogParser;
import liquibase.parser.core.xml.XMLChangeLogSAXParser;
import liquibase.parser.core.yaml.YamlChangeLogParser;
import liquibase.resource.ResourceAccessor;

import java.util.ArrayList;
import java.util.Collection;
import java.util.Iterator;
import java.util.List;
import java.util.Map;

/**
 * The parsers the bridge reads XML, YAML and JSON changelogs with. They are
 * Liquibase's own, and take the class names out of every includeAll before
 * Liquibase loads the changelog.
 *
 * Liquibase 4 constructs the class an includeAll names as its filter (also
 * written resourceFilter) or its resourceComparator with
 * `Class.forName(name)`, which asks the class loader of Liquibase itself
 * and no loader the bridge could stand in for. So the names never reach it:
 * a filter fails the run (FilterClassNotLoadedException), and a
 * resourceComparator is removed with a warning, which leaves the files in
 * Liquibase's standard order.
 *
 * Liquibase finds the parser of every changelog, included ones too, in its
 * ChangeLogParserFactory, where these stand in place of the stock ones
 * (register). An includeAll is looked for at every depth of a file and its
 * attributes are matched in any letter case, which is at least where and
 * how Liquibase reads them.
 *
 * Each of them also says what to do when the changelog it reads fails for
 * a path written with the `classpath:` prefix (ClasspathPrefix).
 */
final class ParsersThatLoadNoClass {

    private static final String INCLUDE_ALL = "includeAll";
    private static final List<String> FILTERS = List.of("filter", "resourceFilter");
    private static final String RESOURCE_COMPARATOR = "resourceComparator";

    private ParsersThatLoadNoClass() {
    }

    /** Marks a parser of this class, so that a stock one is told from it. */
    private interface LoadsNoClass {
    }

    /**
     * Puts the parsers in place of Liquibase's XML, YAML and JSON parsers,
     * for this JVM. Calling it again changes nothing.
     */
    static void register() {
        ChangeLogParserFactory factory = ChangeLogParserFactory.getInstance();
        boolean isRegistered = false;
        for (ChangeLogParser parser : factory.getParsers()) {
            if (parser instanceof LoadsNoClass) {
                isRegistered = true;
            } else if (parser instanceof XMLChangeLogSAXParser
                    || parser instanceof YamlChangeLogParser) {
                factory.unregister(parser);
            }
        }
        if (!isRegistered) {
            factory.register(new Xml());
            factory.register(new Yaml());
            factory.register(new Json());
        }
    }

    static final class Xml extends XMLChangeLogSAXParser implements LoadsNoClass {
        @Override
        public DatabaseChangeLog parse(
                String physicalChangeLogLocation, ChangeLogParameters changeLogParameters,
                ResourceAccessor resourceAccessor) throws ChangeLogParseException {
            try {
                return super.parse(physicalChangeLogLocation, changeLogParameters, resourceAccessor);
            } catch (ChangeLogParseException e) {
                throw ClasspathPrefix.explained(e, physicalChangeLogLocation, resourceAccessor);
            }
        }

        @Override
        protected ParsedNode parseToNode(
                String physicalChangeLogLocation, ChangeLogParameters changeLogParameters,
                ResourceAccessor resourceAccessor) throws ChangeLogParseException {
            ParsedNode changeLog = super.parseToNode(
                physicalChangeLogLocation, changeLogParameters, resourceAccessor);
            if (changeLog != null) {
                try {
                    takeClassNamesOutOf(changeLog);
                } catch (ParsedNodeException | LiquibaseBridge.FilterClassNotLoadedException e) {
                    throw new ChangeLogParseException(e);
                }
            }
            return changeLog;
        }
    }

    static final class Yaml extends YamlChangeLogParser implements LoadsNoClass {
        @Override
        public DatabaseChangeLog parse(
                String physicalChangeLogLocation, ChangeLogParameters changeLogParameters,
                ResourceAccessor resourceAccessor) throws ChangeLogParseException {
            try {
                return super.parse(physicalChangeLogLocation, changeLogParameters, resourceAccessor);
            } catch (ChangeLogParseException e) {
                throw ClasspathPrefix.explained(e, physicalChangeLogLocation, resourceAccessor);
            }
        }

        @Override
        protected void replaceParameters(
                Object parsed, ChangeLogParameters changeLogParameters, DatabaseChangeLog changeLog)
                throws ChangeLogParseException {
            super.replaceParameters(parsed, changeLogParameters, changeLog);
            takeClassNamesOutOfTheWholeFile(parsed);
        }
    }

    static final class Json extends JsonChangeLogParser implements LoadsNoClass {
        @Override
        public DatabaseChangeLog parse(
                String physicalChangeLogLocation, ChangeLogParameters changeLogParameters,
                ResourceAccessor resourceAccessor) throws ChangeLogParseException {
            try {
                return super.parse(physicalChangeLogLocation, changeLogParameters, resourceAccessor);
            } catch (ChangeLogParseException e) {
                throw ClasspathPrefix.explained(e, physicalChangeLogLocation, resourceAccessor);
            }
        }

        @Override
        protected void replaceParameters(
                Object parsed, ChangeLogParameters changeLogParameters, DatabaseChangeLog changeLog)
                throws ChangeLogParseException {
            super.replaceParameters(parsed, changeLogParameters, changeLog);
            takeClassNamesOutOfTheWholeFile(parsed);
        }
    }

    /**
     * Liquibase calls replaceParameters on the parsed file, which is a map
     * that holds databaseChangeLog, and then on everything inside it.
     */
    private static void takeClassNamesOutOfTheWholeFile(Object parsed)
            throws ChangeLogParseException {
        if (parsed instanceof Map
                && ((Map<?, ?>) parsed).containsKey(ChangeLogParser.DATABASE_CHANGE_LOG)) {
            try {
                takeClassNamesOutOfYaml(parsed);
            } catch (LiquibaseBridge.FilterClassNotLoadedException e) {
                throw new ChangeLogParseException(e);
            }
        }
    }

    /** An XML changelog: the attributes of an element are children of its node. */
    private static void takeClassNamesOutOf(ParsedNode node)
            throws ParsedNodeException, LiquibaseBridge.FilterClassNotLoadedException {
        if (INCLUDE_ALL.equalsIgnoreCase(node.getName())) {
            for (ParsedNode attribute : new ArrayList<>(node.getChildren())) {
                if (isAFilter(attribute.getName()) && attribute.getValue() != null) {
                    throw new LiquibaseBridge.FilterClassNotLoadedException(
                        String.valueOf(attribute.getValue()));
                }
                if (RESOURCE_COMPARATOR.equalsIgnoreCase(attribute.getName())) {
                    node.removeChild(attribute.getNamespace(), attribute.getName());
                    warnOfAComparator(attribute.getValue());
                }
            }
        }
        for (ParsedNode child : node.getChildren()) {
            takeClassNamesOutOf(child);
        }
    }

    /**
     * A YAML or JSON changelog as SnakeYAML reads it: maps and lists. The
     * attributes of an includeAll are the entries of its map, or of the
     * maps of its list.
     */
    private static void takeClassNamesOutOfYaml(Object parsed)
            throws LiquibaseBridge.FilterClassNotLoadedException {
        if (parsed instanceof Map) {
            for (Map.Entry<?, ?> entry : ((Map<?, ?>) parsed).entrySet()) {
                if (isNamed(entry.getKey(), INCLUDE_ALL)) {
                    for (Map<?, ?> attributes : mapsOf(entry.getValue())) {
                        takeClassNamesOutOfTheAttributes(attributes);
                    }
                }
                takeClassNamesOutOfYaml(entry.getValue());
            }
        } else if (parsed instanceof Collection) {
            for (Object item : (Collection<?>) parsed) {
                takeClassNamesOutOfYaml(item);
            }
        }
    }

    private static List<Map<?, ?>> mapsOf(Object value) {
        List<Map<?, ?>> maps = new ArrayList<>();
        if (value instanceof Map) {
            maps.add((Map<?, ?>) value);
        } else if (value instanceof Collection) {
            for (Object item : (Collection<?>) value) {
                if (item instanceof Map) {
                    maps.add((Map<?, ?>) item);
                }
            }
        }
        return maps;
    }

    private static void takeClassNamesOutOfTheAttributes(Map<?, ?> attributes)
            throws LiquibaseBridge.FilterClassNotLoadedException {
        for (Iterator<? extends Map.Entry<?, ?>> entries = attributes.entrySet().iterator();
                entries.hasNext();) {
            Map.Entry<?, ?> attribute = entries.next();
            if (!(attribute.getKey() instanceof String)) {
                continue;
            }
            if (isAFilter((String) attribute.getKey()) && attribute.getValue() != null) {
                throw new LiquibaseBridge.FilterClassNotLoadedException(
                    String.valueOf(attribute.getValue()));
            }
            if (RESOURCE_COMPARATOR.equalsIgnoreCase((String) attribute.getKey())) {
                Object className = attribute.getValue();
                entries.remove();
                warnOfAComparator(className);
            }
        }
    }

    private static boolean isNamed(Object key, String name) {
        return key instanceof String && name.equalsIgnoreCase((String) key);
    }

    private static boolean isAFilter(String attribute) {
        return FILTERS.stream().anyMatch(filter -> filter.equalsIgnoreCase(attribute));
    }

    private static void warnOfAComparator(Object className) {
        if (className != null) {
            System.err.println("Warning: the bridge does not load the class '" + className
                + "' that an includeAll names as its resourceComparator; the files are"
                + " read in Liquibase's standard order");
        }
    }
}
