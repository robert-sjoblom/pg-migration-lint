package com.pgmigrationlint;

import liquibase.resource.AbstractResource;
import liquibase.resource.AbstractResourceAccessor;
import liquibase.resource.DirectoryResourceAccessor;
import liquibase.resource.Resource;

import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.FileVisitOption;
import java.nio.file.FileVisitResult;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.SimpleFileVisitor;
import java.nio.file.attribute.BasicFileAttributes;
import java.util.ArrayList;
import java.util.EnumSet;
import java.util.List;
import java.util.Locale;

/**
 * The resource accessor Liquibase reads one resource root through. It
 * finds what a DirectoryResourceAccessor finds, and reads only what
 * ProjectFiles allows.
 *
 * Liquibase reaches a file in three ways, and each ends here:
 *
 * - by a path (an include, a property file, the master changelog): getAll,
 *   whose resources open through ProjectFiles;
 * - by a path relative to another file (relativeToChangelogFile, which may
 *   also be absolute): resolve and resolveSibling of such a resource, whose
 *   results open through ProjectFiles as well;
 * - by walking a directory (includeAll): search, which walks no directory
 *   that ProjectFiles refuses.
 *
 * Nothing is written through it.
 */
final class ProjectResourceAccessor extends AbstractResourceAccessor {

    private final Path root;
    private final DirectoryResourceAccessor directory;
    private final ProjectFiles files;

    ProjectResourceAccessor(Path root, ProjectFiles files) throws FileNotFoundException {
        this.root = root.normalize().toAbsolutePath();
        this.directory = new DirectoryResourceAccessor(this.root);
        this.files = files;
    }

    @Override
    public List<Resource> getAll(String path) throws IOException {
        List<Resource> found = new ArrayList<>();
        for (Resource resource : directory.getAll(path)) {
            found.add(new ProjectResource(resource));
        }
        return found;
    }

    @Override
    public List<Resource> search(String path, boolean recursive) throws IOException {
        SearchOptions options = new SearchOptions();
        options.setRecursive(recursive);
        return search(path, options);
    }

    /**
     * The files Liquibase's own walk of the directory finds, in the order
     * it finds them. A `.git` directory is not walked: it holds no
     * changelog. A directory that ProjectFiles refuses for another reason
     * (a link that leads out of the project) fails the walk, as leaving it
     * out could leave out changelogs.
     */
    @Override
    public List<Resource> search(String path, SearchOptions options) throws IOException {
        if (path == null) {
            throw new IllegalArgumentException("Path must not be null");
        }
        String startPath = path.replaceFirst("^file:/+", "").replaceFirst("^/", "");
        Path start = root.resolve(startPath);
        List<Resource> found = new ArrayList<>();
        if (!Files.exists(start)) {
            return found;
        }
        if (!Files.isDirectory(start)) {
            throw new IOException("'" + startPath + "' is a file, not a directory");
        }

        int minDepth = options.getMinDepth();
        String endsWith = options.endsWithFilterIsSet()
            ? options.getEndsWithFilter().toLowerCase(Locale.ROOT) : null;
        Files.walkFileTree(start, EnumSet.of(FileVisitOption.FOLLOW_LINKS), options.getMaxDepth(),
            new SimpleFileVisitor<Path>() {
                @Override
                public FileVisitResult preVisitDirectory(Path visited, BasicFileAttributes attributes)
                        throws IOException {
                    ProjectFiles.RefusedPlace refusal =
                        files.refusalOfPlace(visited.toRealPath());
                    if (refusal == null) {
                        return FileVisitResult.CONTINUE;
                    }
                    if (refusal.reason == ProjectFiles.Reason.IN_A_GIT_DIRECTORY
                            && !visited.equals(start)) {
                        return FileVisitResult.SKIP_SUBTREE;
                    }
                    throw files.refuse(nameUnderTheRoot(visited), refusal);
                }

                @Override
                public FileVisitResult visitFile(Path file, BasicFileAttributes attributes) {
                    int depth = file.getParent().getNameCount() - start.getNameCount() + 1;
                    boolean hasTheEnding = endsWith == null
                        || file.toString().toLowerCase(Locale.ROOT).endsWith(endsWith);
                    if (attributes.isRegularFile() && depth >= minDepth && hasTheEnding) {
                        found.add(new ProjectResource(nameUnderTheRoot(file), file));
                    }
                    return FileVisitResult.CONTINUE;
                }
            });
        return found;
    }

    private String nameUnderTheRoot(Path file) {
        return root.relativize(file).normalize().toString()
            .replace("\\", "/").replaceFirst("/$", "");
    }

    @Override
    public List<String> describeLocations() {
        return directory.describeLocations();
    }

    @Override
    public void close() {
    }

    @Override
    public String toString() {
        return getClass().getName() + " (" + root + ")";
    }

    /** A file of the root, or a place beside one, that opens only through ProjectFiles. */
    private final class ProjectResource extends AbstractResource {
        private final Path file;

        ProjectResource(String name, Path file) {
            super(name, file.normalize().toUri());
            this.file = file.normalize();
        }

        ProjectResource(Resource found) {
            this(found.getPath(), Path.of(found.getUri()));
        }

        @Override
        public InputStream openInputStream() throws IOException {
            return files.open(file, getPath());
        }

        @Override
        public boolean exists() {
            return Files.exists(file);
        }

        @Override
        public Resource resolve(String other) {
            return new ProjectResource(resolvePath(other), file.resolve(other));
        }

        @Override
        public Resource resolveSibling(String other) {
            return new ProjectResource(resolveSiblingPath(other), file.resolveSibling(other));
        }
    }
}
