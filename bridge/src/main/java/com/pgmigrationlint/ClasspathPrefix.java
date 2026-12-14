package com.pgmigrationlint;

import liquibase.changelog.DatabaseChangeLog;
import liquibase.exception.ChangeLogParseException;
import liquibase.parser.core.yaml.YamlChangeLogParser;
import liquibase.resource.AbstractResourceAccessor;
import liquibase.resource.Resource;
import liquibase.resource.ResourceAccessor;

import java.io.IOException;
import java.util.Collections;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * A path that a changelog writes with the `classpath:` or `classpath*:`
 * prefix. Liquibase takes the prefix off when it reads from a class loader,
 * as inside an application. The bridge reads directories, and there
 * Liquibase asks for the path with its prefix, which no file has: an
 * include, an includeAll or a property file fails the changelog as a file
 * that was not found, and a sqlFile is skipped as one. Liquibase names the
 * path, but not what to do about it, and for an XML changelog not the
 * changelog that holds it.
 *
 * `classpath:` loads in one place: on a path with relativeToChangelogFile
 * in a changelog that lies directly in its resource root, where Liquibase
 * normalizes the prefix away before it asks. Nothing here changes that.
 *
 * So the accessor the changelogs are parsed through (Lookups) remembers the
 * path it found nothing for last, and the parser of the changelog that was
 * being read when the failure came, which is the one that holds the path
 * (ParsersThatLoadNoClass), turns the failure into a refusal that names
 * both and says what to write (explained). A property file with
 * relativeToChangelogFile is the exception: Liquibase resolves it without
 * asking the accessor, and its failure stays Liquibase's own.
 *
 * The path of a refusal is the one Liquibase asked for, which is the path
 * the changelog writes but for a slash at the end of an includeAll path.
 */
final class ClasspathPrefix {

    private static final Pattern PREFIX = Pattern.compile("^classpath\\*?:");

    private static final Pattern LEAVES_ITS_DIRECTORY =
        Pattern.compile("(^|[/\\\\])\\.\\.([/\\\\]|$)");

    private ClasspathPrefix() {
    }

    /** `classpath:` or `classpath*:` when the path a changelog writes starts with it, or null. */
    static String of(String writtenPath) {
        Matcher prefix = PREFIX.matcher(writtenPath);
        return prefix.find() ? prefix.group() : null;
    }

    /**
     * What to do about a path written with the prefix, for a message that
     * has said that the path was not found. The path to write has no slash
     * at its start: one resolves from a resource root as the path without
     * it does, and beside a changelog it does not resolve at all.
     */
    static String whatToWriteInsteadOf(String writtenPath) {
        String prefix = of(writtenPath);
        String withoutThePrefix = writtenPath.substring(prefix.length()).replaceFirst("^/+", "");
        String notResolved = "the bridge does not resolve the " + prefix + " prefix";
        return withoutThePrefix.isEmpty()
            ? notResolved + ", and the path names nothing after it. Write the path of the file or"
                + " directory, without the prefix"
            : notResolved + ". Write the path without the prefix, '"
                + LiquibaseBridge.onOneLine(withoutThePrefix)
                + "', which Liquibase resolves the same way at run time";
    }

    /** Thrown for a path with the prefix that fails its changelog; its message is one line. */
    static final class NotResolvedException extends Exception {
        final String path;

        private NotResolvedException(
                String changelog, String path, boolean isRelativeToTheChangelog, Throwable failure) {
            super(FileNameEncoding.OF_THIS_JVM.shown(changelog) + ": the path '"
                + LiquibaseBridge.onOneLine(path) + "' was not found: " + whatToWriteInsteadOf(path)
                + (isRelativeToTheChangelog ? "" : NAME_THE_ROOT), failure);
            this.path = path;
        }
    }

    private static final String NAME_THE_ROOT =
        ". If the path is relative to a resource root that is not the directory of the master"
        + " changelog, name that root in [liquibase] search_paths";

    /**
     * The failure of a changelog as a refusal, when Liquibase raised it for
     * a path with the prefix that the changelog writes and that was not
     * found; the failure itself otherwise.
     *
     * Three things must hold. The last lookup found nothing, for a path
     * that starts with the prefix or, for one resolved beside the
     * changelog, has it directly after the changelog's directory: Liquibase
     * stops at a missing file without another lookup. The failure names
     * that path, and it was raised where Liquibase loads includes and
     * property files (LOAD_INCLUDES): a missing file that may be missing
     * (errorIfMissing) is passed over, and a later failure of the changelog
     * is not about it.
     *
     * A path without relativeToChangelogFile that has the prefix after the
     * very directory of its changelog (`db/classpath:x` in `db/master.xml`)
     * is taken for one resolved beside the changelog. The accessor is asked
     * for the same path in both cases.
     *
     * @param changelog the changelog whose parse failed, as Liquibase opened it
     * @param accessor the accessor it was parsed through
     */
    static ChangeLogParseException explained(
            ChangeLogParseException failure, String changelog, ResourceAccessor accessor) {
        if (!(accessor instanceof Lookups)) {
            return failure;
        }
        String lookedUp = ((Lookups) accessor).takePathNotFoundLast();
        if (lookedUp == null) {
            return failure;
        }
        String asked = lookedUp.replaceFirst("/$", "");
        String besideTheChangelog = directoryOf(changelog) + "/";
        boolean isRelativeToTheChangelog =
            of(asked) == null && asked.startsWith(besideTheChangelog);
        String path =
            isRelativeToTheChangelog ? asked.substring(besideTheChangelog.length()) : asked;
        if (of(path) == null || !names(failure, path) || !wasRaisedWhereIncludesAreLoaded(failure)) {
            return failure;
        }
        return new ChangeLogParseException(
            new NotResolvedException(changelog, path, isRelativeToTheChangelog, failure));
    }

    private static String directoryOf(String changelog) {
        String normalized = DatabaseChangeLog.normalizePath(changelog);
        int end = normalized == null ? -1 : normalized.lastIndexOf('/');
        return end < 0 ? "" : normalized.substring(0, end);
    }

    private static boolean names(Throwable failure, String path) {
        Set<Throwable> seen = Collections.newSetFromMap(new IdentityHashMap<>());
        for (Throwable cause = failure; cause != null && seen.add(cause); cause = cause.getCause()) {
            if (cause.getMessage() != null && cause.getMessage().contains(path)) {
                return true;
            }
        }
        return false;
    }

    private static boolean wasRaisedWhereIncludesAreLoaded(Throwable failure) {
        StackTraceElement[] raisedAt = LiquibaseBridge.firstCauseOf(failure).getStackTrace();
        return raisedAt.length > 0 && LOAD_INCLUDES.contains(raisedAt[0].getClassName());
    }

    /** DatabaseChangeLog loads includes, and the YAML parser the property files of YAML and JSON. */
    private static final Set<String> LOAD_INCLUDES =
        Set.of(DatabaseChangeLog.class.getName(), YamlChangeLogParser.class.getName());

    /**
     * Finds what the accessor it stands in front of finds, and remembers
     * the path of the last lookup when nothing is at that path.
     */
    static final class Lookups extends AbstractResourceAccessor {

        private final ResourceAccessor resources;
        private String pathNotFoundLast;

        Lookups(ResourceAccessor resources) {
            this.resources = resources;
        }

        /** The remembered path, as Liquibase asked for it; it is forgotten. */
        String takePathNotFoundLast() {
            String path = pathNotFoundLast;
            pathNotFoundLast = null;
            return path;
        }

        private static boolean isEmpty(List<Resource> found) {
            return found == null || found.isEmpty();
        }

        @Override
        public List<Resource> getAll(String path) throws IOException {
            List<Resource> found = resources.getAll(path);
            pathNotFoundLast = isEmpty(found) ? path : null;
            return found;
        }

        /**
         * A directory that exists and has no file for the search is not a
         * missing path. Whether it exists is asked only for a path without
         * a `..` segment: Liquibase's getAll takes such segments out before
         * it looks, so `classpath:x/../../outside` would be looked for
         * outside the resource root, where nothing may tell whether a path
         * exists. The search itself resolves no segment, and finds nothing
         * at such a path whatever is outside.
         */
        private List<Resource> searched(String path, List<Resource> found) throws IOException {
            boolean isMissing = isEmpty(found)
                && (LEAVES_ITS_DIRECTORY.matcher(path).find() || isEmpty(resources.getAll(path)));
            pathNotFoundLast = isMissing ? path : null;
            return found;
        }

        @Override
        public List<Resource> search(String path, boolean recursive) throws IOException {
            return searched(path, resources.search(path, recursive));
        }

        @Override
        public List<Resource> search(String path, SearchOptions options) throws IOException {
            return searched(path, resources.search(path, options));
        }

        @Override
        public List<String> describeLocations() {
            return resources.describeLocations();
        }

        @Override
        public void close() throws Exception {
            resources.close();
        }

        @Override
        public String toString() {
            return resources.toString();
        }
    }
}
