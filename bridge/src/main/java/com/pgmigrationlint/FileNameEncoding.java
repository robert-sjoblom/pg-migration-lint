package com.pgmigrationlint;

import java.io.File;
import java.nio.charset.Charset;
import java.nio.charset.StandardCharsets;

/**
 * Whether this JVM names files as the bridge's input and output do, which
 * is in UTF-8.
 *
 * Where file names are bytes (Linux, and every system but Windows), the JVM
 * turns a name into those bytes and back in the encoding of the locale it
 * was started under. It keeps that encoding in sun.jnu.encoding and
 * overrides a value given on the command line, so nothing the bridge or its
 * caller passes to the JVM changes it: only the locale does (LC_ALL,
 * LC_CTYPE, LANG). macOS always uses UTF-8.
 *
 * Under a locale that is not UTF-8, a name outside ASCII is therefore not
 * the file a changelog means: under the POSIX locale the JVM cannot build
 * the path at all and gives a name it reads from a directory or from its
 * arguments with U+FFFD in place of each byte, and under a single-byte
 * locale (ISO-8859-1) it looks for other bytes than the file has and reads
 * a name from a directory as other characters. The bridge cannot open such
 * a file or report its name, so it refuses the name with the reason
 * (ProjectFiles, LiquibaseBridge.refusalOfAnArgument) and never reports a
 * name the JVM made up, in its output or in a message (shown). Nothing but
 * the locale can make such a file readable, so that is what the reason
 * asks for.
 *
 * On Windows file names are UTF-16 and the JVM does not encode them.
 */
final class FileNameEncoding {

    static final FileNameEncoding OF_THIS_JVM = new FileNameEncoding(
        System.getProperty("sun.jnu.encoding"), File.separatorChar == '\\');

    private static final char REPLACEMENT_CHARACTER = '\uFFFD';

    /** Stands in a message for a path that is not shown. */
    static final String NOT_SHOWN = "(a path outside ASCII, which is not shown: this JVM does"
        + " not read file names as UTF-8)";

    private final String encoding;
    private final boolean encodesNamesAsUtf8;

    /**
     * @param encoding the JVM's sun.jnu.encoding, or null for a JVM that
     *     does not say; such a JVM is taken to use UTF-8
     * @param namesAreNotEncoded whether the file system keeps names as
     *     characters, as on Windows
     */
    FileNameEncoding(String encoding, boolean namesAreNotEncoded) {
        this.encoding = encoding;
        this.encodesNamesAsUtf8 = namesAreNotEncoded || encoding == null || isUtf8(encoding);
    }

    private static boolean isUtf8(String encoding) {
        try {
            return Charset.forName(encoding).equals(StandardCharsets.UTF_8);
        } catch (IllegalArgumentException e) {
            return false;
        }
    }

    /** Whether the JVM turns the name into the bytes its UTF-8 form has, and back. */
    boolean isEncodedAsUtf8(String name) {
        return encodesNamesAsUtf8 || name.chars().allMatch(character -> character < 0x80);
    }

    /**
     * The path for a message, when the JVM decoded it (an argument, the
     * working directory, a name read from a directory or a path made of
     * them): itself, or NOT_SHOWN for one that is not the path it was on
     * the way in. A path a changelog writes is what it says and needs no
     * such care.
     */
    String shown(String pathTheJvmDecoded) {
        return isEncodedAsUtf8(pathTheJvmDecoded) ? pathTheJvmDecoded : NOT_SHOWN;
    }

    /**
     * Why a file of this name, as a changelog writes it or as the JVM read
     * it from a directory, is not read, or null when it is: the reason for
     * a name outside ASCII under a JVM that does not encode names as UTF-8.
     *
     * @param whatHasTheName starts the reason: "its name" for the file
     *     itself, or what else holds the characters
     */
    String refusalOfName(String name, String whatHasTheName) {
        if (isEncodedAsUtf8(name)) {
            return null;
        }
        return whatHasTheName + " holds characters outside ASCII, and " + whyTheyAreNotRead();
    }

    /**
     * Why a path the JVM decoded from outside (an argument, the working
     * directory) is not used, or null when it is: the reason for one the
     * JVM could not decode. A path outside ASCII that it did decode, under
     * a single-byte locale, is the bytes it was given and opens the file
     * that was meant, so it is used as long as no name is taken from it.
     */
    String refusalOfUndecodedPath(String path, String whatHasThePath) {
        if (encodesNamesAsUtf8 || path.indexOf(REPLACEMENT_CHARACTER) < 0) {
            return null;
        }
        return whatHasThePath + " holds characters outside ASCII that this JVM could not decode,"
            + " and " + whyTheyAreNotRead();
    }

    private String whyTheyAreNotRead() {
        return "this JVM encodes file names as " + encoding + ", not UTF-8, which the locale"
            + " it runs under decides (LC_ALL, LC_CTYPE, LANG): run it under a UTF-8 locale,"
            + " such as LC_ALL=C.UTF-8";
    }
}
