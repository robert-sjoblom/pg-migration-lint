package com.pgmigrationlint;

import java.io.FilterInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.LinkOption;
import java.nio.file.NoSuchFileException;
import java.nio.file.Path;
import java.nio.file.attribute.BasicFileAttributes;
import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Locale;
import java.util.Objects;
import java.util.zip.GZIPInputStream;

/**
 * Which files the bridge reads when a changelog names them.
 *
 * A changelog may come from a pull request that is not trusted, and a path
 * in it (an include, an includeAll directory, a property file, the SQL
 * file of a sqlFile, createProcedure or createView) or a symbolic link
 * among the changelog files can name any file the process may open. A
 * file is read only when, with its symbolic links resolved, it is a
 * regular file under one of the roots,
 * has no `.git` directory anywhere in its path (in any letter case), is not
 * under /proc, /sys or /dev, and holds no more than the size limit. No read
 * goes past the limit and one byte, also not of the uncompressed content of
 * a `.gz` file, which Liquibase unpacks. A file whose name this JVM does
 * not encode as UTF-8 is not read either (FileNameEncoding).
 *
 * The roots are the directories given with --readable-root, which
 * pg-migration-lint works out from its configuration
 * (src/input/project_files.rs has the rules and the reasons). Without the
 * argument they are the working directory and the resource roots.
 *
 * A refused file is never left out without a word: the first refusal is
 * kept (firstRefusal), and the bridge fails with it whatever Liquibase does
 * with the exception.
 */
final class ProjectFiles {

    /** The largest file that is read, in bytes: 64 MiB. */
    static final long MAX_FILE_BYTES = 64L * 1024 * 1024;

    private static final List<Path> SYSTEM_DIRECTORIES =
        List.of(Path.of("/proc"), Path.of("/sys"), Path.of("/dev"));

    private static final String GIT_DIRECTORY = ".git";

    enum Reason {
        OUTSIDE_THE_PROJECT,
        IN_A_GIT_DIRECTORY,
        IN_A_SYSTEM_DIRECTORY,
        NOT_A_REGULAR_FILE,
        DANGLING_SYMBOLIC_LINK,
        TOO_LARGE,
        REPLACED_WHILE_OPENING,
        NAME_NOT_ENCODED_AS_UTF_8
    }

    /** Thrown for a file the rules refuse; its message is one line. */
    static final class RefusedFileException extends IOException {
        final Reason reason;

        RefusedFileException(String writtenAs, Reason reason, String detail) {
            this("refused to read '" + writtenAs + "': " + detail, reason);
        }

        private RefusedFileException(String message, Reason reason) {
            super(message);
            this.reason = reason;
        }

        /**
         * For an argument or the working directory, which the message does
         * not quote: the JVM does not have the path as it was given.
         *
         * @param whatHoldsWhichCharacters starts with what was given
         */
        static RefusedFileException ofAPathGivenToTheBridge(String whatHoldsWhichCharacters) {
            return new RefusedFileException(
                "refused to read files: " + whatHoldsWhichCharacters,
                Reason.NAME_NOT_ENCODED_AS_UTF_8);
        }
    }

    /** Why a place is refused, before the path that was written is known. */
    static final class RefusedPlace {
        final Reason reason;
        final String detail;

        RefusedPlace(Reason reason, String detail) {
            this.reason = reason;
            this.detail = detail;
        }
    }

    private final List<Path> roots;
    private final long maxFileBytes;
    private RefusedFileException firstRefusal;
    private Path lastOpened;
    private String lastOpenedAs;

    /**
     * Run once a path has passed the rules, before its file is opened, and
     * once the file is open, before the rules are applied again. Nothing
     * happens there; a test swaps the file.
     */
    Runnable betweenCheckAndOpen = () -> { };
    Runnable betweenOpenAndSecondCheck = () -> { };

    private ProjectFiles(List<Path> roots, long maxFileBytes) {
        this.roots = roots;
        this.maxFileBytes = maxFileBytes;
    }

    /** The files under the directories, each taken with its symbolic links resolved. */
    static ProjectFiles under(Collection<Path> directories) {
        List<Path> roots = new ArrayList<>();
        for (Path directory : directories) {
            try {
                Path resolved = directory.toRealPath();
                if (!roots.contains(resolved)) {
                    roots.add(resolved);
                }
            } catch (IOException e) {
                // A directory that does not exist holds no file to read.
            }
        }
        return new ProjectFiles(roots, MAX_FILE_BYTES);
    }

    ProjectFiles withMaxFileBytes(long maxFileBytes) {
        return new ProjectFiles(roots, maxFileBytes);
    }

    /** The first file or directory that was refused, or null. */
    RefusedFileException firstRefusal() {
        return firstRefusal;
    }

    /**
     * Opens the file when the rules allow it. The stream fails with a
     * RefusedFileException once more than the size limit has been read.
     *
     * @param writtenAs the path as the changelog names the file, for the message
     * @throws RefusedFileException when the rules refuse the file; the refusal is kept
     * @throws IOException when the file does not exist or cannot be opened
     */
    InputStream open(Path file, String writtenAs) throws IOException {
        try {
            InputStream stream = opened(file, writtenAs);
            lastOpened = file;
            lastOpenedAs = writtenAs;
            return stream;
        } catch (RefusedFileException refusal) {
            throw kept(refusal);
        }
    }

    /**
     * The file the last open that the rules allowed was asked for, as it
     * was named there (its links not resolved), or null when none was
     * opened since the last call. The bridge asks around the one change it
     * has Liquibase read a file for, to learn which file Liquibase's own
     * lookup ended at.
     */
    Path takeLastOpened() {
        Path opened = lastOpened;
        lastOpened = null;
        return opened;
    }

    /**
     * The path the changelog names the last opened file by, or null when
     * none was opened. Liquibase reads one changelog file at a time, so
     * when it fails to parse, this is the file it was reading or the last
     * one it had read.
     */
    String lastOpenedAs() {
        return lastOpenedAs;
    }

    /**
     * The content of a file the bridge reads for itself, to find the lines
     * of changesets, or null with one line on stderr when the rules refuse
     * it. Such a refusal does not fail the run: the SQL of the changesets
     * is known, only their lines are not.
     */
    byte[] readForLines(Path file) throws IOException {
        try (InputStream stream = opened(file, shown(file))) {
            return stream.readAllBytes();
        } catch (RefusedFileException refusal) {
            System.err.println("Warning: " + refusal.getMessage()
                + "; the lines of its changesets are not known");
            return null;
        }
    }

    /**
     * Why no file is read from the place, a path without symbolic links,
     * or null when one may be.
     */
    RefusedPlace refusalOfPlace(Path resolved) {
        for (Path directory : SYSTEM_DIRECTORIES) {
            if (resolved.startsWith(directory)) {
                return new RefusedPlace(Reason.IN_A_SYSTEM_DIRECTORY,
                    "it is " + shown(resolved) + ", which is under " + directory);
            }
        }

        if (roots.stream().noneMatch(resolved::startsWith)) {
            return new RefusedPlace(Reason.OUTSIDE_THE_PROJECT,
                "it is " + shown(resolved)
                + ", which is outside the project: a file is read only under"
                + " the working directory, the directory of the config file when it holds the working"
                + " directory, migrations.paths and liquibase.search_paths");
        }
        if (passesAGitDirectory(resolved)) {
            return new RefusedPlace(Reason.IN_A_GIT_DIRECTORY,
                "it is " + shown(resolved) + ", which is inside a .git directory");
        }
        return null;
    }

    /** The path for a message: never one the JVM decoded in another encoding than UTF-8. */
    private static String shown(Path path) {
        return FileNameEncoding.OF_THIS_JVM.shown(path.toString());
    }

    /** Whether a name the JVM read from a directory is the name the file has. */
    boolean isANameTheJvmDecodedAsUtf8(String nameAsTheJvmReadIt) {
        return FileNameEncoding.OF_THIS_JVM.isEncodedAsUtf8(nameAsTheJvmReadIt);
    }

    /**
     * Fails for a name that this JVM would not turn into the file the
     * changelog means, before a path is made of it. The refusal is kept.
     *
     * @param name the path as the changelog names the file
     */
    void requireANameTheJvmEncodesAsUtf8(String name) throws RefusedFileException {
        String reason = FileNameEncoding.OF_THIS_JVM.refusalOfName(name, "its name");
        if (reason != null) {
            throw kept(new RefusedFileException(name, Reason.NAME_NOT_ENCODED_AS_UTF_8, reason));
        }
    }

    /**
     * Fails for a file found under a directory whose name this JVM read as
     * other characters than it has. The refusal is kept, and names the
     * directory as the changelog writes it, never the name the JVM read.
     *
     * @param nameAsTheJvmReadIt the path of the file under its resource root
     */
    void requireAFoundNameTheJvmDecodedAsUtf8(String nameAsTheJvmReadIt, String directory)
            throws RefusedFileException {
        String reason = FileNameEncoding.OF_THIS_JVM.refusalOfName(
            nameAsTheJvmReadIt, "the name of a file under it");
        if (reason != null) {
            throw kept(new RefusedFileException(
                directory, Reason.NAME_NOT_ENCODED_AS_UTF_8, reason));
        }
    }

    /** Keeps the refusal of a place for firstRefusal and returns it as an exception. */
    RefusedFileException refuse(String writtenAs, RefusedPlace place) {
        return kept(new RefusedFileException(writtenAs, place.reason, place.detail));
    }

    private RefusedFileException kept(RefusedFileException refusal) {
        if (firstRefusal == null) {
            firstRefusal = refusal;
        }
        return refusal;
    }

    /** Whether a .git directory is anywhere in the path, also above its root. */
    private static boolean passesAGitDirectory(Path resolved) {
        for (Path name : resolved) {
            if (name.toString().toLowerCase(Locale.ROOT).equals(GIT_DIRECTORY)) {
                return true;
            }
        }
        return false;
    }

    /**
     * The rules are applied to the path before the file is opened and
     * again after, and the file is opened without following a link in its
     * last name, so that a file swapped in between is not read. The second
     * look sees a directory above the file that became a link, the first
     * that the last name became one. Java cannot ask the open file where it
     * is, so a swap of a directory above the file that is undone before the
     * second look is not seen.
     */
    private InputStream opened(Path file, String writtenAs) throws IOException {
        Path resolved;
        try {
            resolved = file.toRealPath();
        } catch (IOException e) {
            if (Files.isSymbolicLink(file)) {
                throw new RefusedFileException(writtenAs, Reason.DANGLING_SYMBOLIC_LINK,
                    "it is a symbolic link that leads to no file");
            }
            throw e;
        }
        RefusedPlace place = refusalOfPlace(resolved);
        if (place != null) {
            throw new RefusedFileException(writtenAs, place.reason, place.detail);
        }

        BasicFileAttributes checked = attributesOf(resolved);
        if (!checked.isRegularFile()) {
            throw new RefusedFileException(writtenAs, Reason.NOT_A_REGULAR_FILE,
                "it is not a regular file");
        }

        betweenCheckAndOpen.run();

        InputStream stream;
        try {
            stream = Files.newInputStream(resolved, LinkOption.NOFOLLOW_LINKS);
        } catch (IOException e) {
            if (Files.isSymbolicLink(resolved)) {
                throw new RefusedFileException(writtenAs, Reason.REPLACED_WHILE_OPENING,
                    "it was replaced by another file while it was being opened");
            }
            throw e;
        }
        try {
            betweenOpenAndSecondCheck.run();
            BasicFileAttributes opened = attributesOf(resolved);
            if (!opened.isRegularFile()
                    || !Objects.equals(checked.fileKey(), opened.fileKey())
                    || !resolved.toRealPath().equals(resolved)) {
                throw new RefusedFileException(writtenAs, Reason.REPLACED_WHILE_OPENING,
                    "it was replaced by another file while it was being opened");
            }
            InputStream limited = new UpToTheLimit(stream, writtenAs);
            if (resolved.getFileName().toString().toLowerCase(Locale.ROOT).endsWith(".gz")) {
                return new UpToTheLimit(new GZIPInputStream(limited), writtenAs);
            }
            return limited;
        } catch (IOException | RuntimeException e) {
            stream.close();
            throw e;
        }
    }

    private static BasicFileAttributes attributesOf(Path resolved) throws IOException {
        try {
            return Files.readAttributes(
                resolved, BasicFileAttributes.class, LinkOption.NOFOLLOW_LINKS);
        } catch (NoSuchFileException e) {
            throw new NoSuchFileException(resolved + " does not exist");
        }
    }

    /** The stream, which fails once more than the size limit has been read from it. */
    InputStream upToTheLimit(InputStream stream, String writtenAs) {
        return new UpToTheLimit(stream, writtenAs);
    }

    /**
     * Fails once more than the size limit has been read from the stream,
     * and asks the stream for no more than the limit and one byte.
     */
    private final class UpToTheLimit extends FilterInputStream {
        private final String writtenAs;
        private long byteCount;

        UpToTheLimit(InputStream stream, String writtenAs) {
            super(stream);
            this.writtenAs = writtenAs;
        }

        @Override
        public int read() throws IOException {
            int value = super.read();
            if (value >= 0) {
                count(1);
            }
            return value;
        }

        @Override
        public int read(byte[] buffer, int offset, int length) throws IOException {
            int count = super.read(buffer, offset, (int) Math.min(length, leftToTheLimit()));
            if (count > 0) {
                count(count);
            }
            return count;
        }

        @Override
        public long skip(long length) throws IOException {
            long count = super.skip(Math.min(length, leftToTheLimit()));
            count(count);
            return count;
        }

        /** The bytes that may still be asked for: up to the limit and one more. */
        private long leftToTheLimit() throws RefusedFileException {
            if (byteCount > maxFileBytes) {
                throw tooLarge();
            }
            return maxFileBytes - byteCount + 1;
        }

        private RefusedFileException tooLarge() {
            return kept(new RefusedFileException(writtenAs, Reason.TOO_LARGE,
                "it is larger than " + sizeLimitInWords()));
        }

        @Override
        public boolean markSupported() {
            return false;
        }

        private void count(long readNow) throws RefusedFileException {
            byteCount += readNow;
            if (byteCount > maxFileBytes) {
                throw tooLarge();
            }
        }
    }

    private String sizeLimitInWords() {
        long mebibyte = 1024 * 1024;
        return maxFileBytes % mebibyte == 0
            ? (maxFileBytes / mebibyte) + " MiB"
            : maxFileBytes + " bytes";
    }
}
