package com.pgmigrationlint;

import java.net.URISyntaxException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;

/**
 * Finds the fixture repos of the linter's tests, tests/fixtures/repos in the
 * repository root, from where the test classes are and not from the working
 * directory.
 */
final class FixtureRepos {

    private static final String DIRECTORY = "tests/fixtures/repos";

    private FixtureRepos() {
    }

    static Path file(String repo, String file) {
        Path path = directory().resolve(repo).resolve(file);
        if (!Files.exists(path)) {
            throw new AssertionError("The fixture repo " + repo + " has no " + file + ": " + path);
        }
        return path;
    }

    private static Path directory() {
        Path testClasses = testClasses();
        for (Path above = testClasses.getParent(); above != null; above = above.getParent()) {
            Path repos = above.resolve(DIRECTORY);
            if (Files.isDirectory(repos)) {
                return repos;
            }
        }
        throw new AssertionError("No directory above " + testClasses + " has " + DIRECTORY);
    }

    private static Path testClasses() {
        try {
            return Paths.get(
                FixtureRepos.class.getProtectionDomain().getCodeSource().getLocation().toURI());
        } catch (URISyntaxException e) {
            throw new AssertionError("The test classes are not in a directory", e);
        }
    }
}
