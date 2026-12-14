package com.pgmigrationlint;

import liquibase.resource.AbstractResourceAccessor;
import liquibase.resource.Resource;
import liquibase.resource.ResourceAccessor;
import liquibase.util.LiquibaseUtil;

import java.io.IOException;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.regex.Pattern;

/**
 * Answers a changelog schema that the bundled Liquibase does not have with
 * the latest one it has, so that an XML changelog written for a later
 * Liquibase (`dbchangelog-5.0.xsd`) is still read. Without it Liquibase
 * fails on such a header: it looks a schema up among its own files and,
 * with secure parsing, nowhere else.
 *
 * Liquibase asks the resource accessor of its Scope for a schema it does
 * not find on its classpath, and this stands in that place over the
 * accessor that was there, which answers everything else. The changelog is
 * then checked against the bundled schema, so what only a later Liquibase
 * knows is still an error.
 */
final class SchemasOfLaterLiquibase extends AbstractResourceAccessor {

    private static final String DIRECTORY = "www.liquibase.org/xml/ns/dbchangelog/";

    /** The path Liquibase looks a numbered schema up under: lower case, no scheme. */
    private static final Pattern NUMBERED_SCHEMA =
        Pattern.compile(Pattern.quote(DIRECTORY) + "(dbchangelog-\\d+\\.\\d+\\.xsd)");

    private static final String LATEST_SCHEMA = DIRECTORY + "dbchangelog-latest.xsd";

    private final ResourceAccessor bundled;
    private final Set<String> warnedOf = new HashSet<>();

    SchemasOfLaterLiquibase(ResourceAccessor bundled) {
        this.bundled = bundled;
    }

    @Override
    public List<Resource> getAll(String path) throws IOException {
        List<Resource> found = bundled.getAll(path);
        if ((found != null && !found.isEmpty()) || path == null) {
            return found;
        }
        var schema = NUMBERED_SCHEMA.matcher(path);
        if (!schema.matches()) {
            return found;
        }
        if (warnedOf.add(path)) {
            System.err.println("Warning: a changelog names the schema " + schema.group(1)
                + ", which the Liquibase in the bridge (" + LiquibaseUtil.getBuildVersion()
                + ") does not have; the changelog is checked against the schema of that"
                + " Liquibase");
        }
        return bundled.getAll(LATEST_SCHEMA);
    }

    @Override
    public List<Resource> search(String path, boolean recursive) throws IOException {
        return bundled.search(path, recursive);
    }

    @Override
    public List<Resource> search(String path, SearchOptions options) throws IOException {
        return bundled.search(path, options);
    }

    @Override
    public List<String> describeLocations() {
        return bundled.describeLocations();
    }

    @Override
    public void close() {
    }
}
