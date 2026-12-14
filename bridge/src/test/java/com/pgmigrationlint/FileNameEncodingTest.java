package com.pgmigrationlint;

import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.ValueSource;

import java.util.List;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

class FileNameEncodingTest {

    private static final String NAME_OUTSIDE_ASCII = "tabeller/smörgås.xml";
    private static final String PATH_THE_JVM_DID_NOT_DECODE = "\uFFFD\uFFFDndringar/huvud.xml";
    private static final String PATH_DECODED_AS_ISO_8859_1 = "Ã¤ndringar/huvud.xml";

    @ParameterizedTest
    @ValueSource(strings = {"UTF-8", "UTF8", "utf8"})
    void everyNameIsReadWhenTheJvmEncodesNamesAsUtf8(String encoding) {
        FileNameEncoding names = new FileNameEncoding(encoding, false);

        assertNull(names.refusalOfName(NAME_OUTSIDE_ASCII, "its name"));
        assertNull(names.refusalOfUndecodedPath(PATH_THE_JVM_DID_NOT_DECODE, "the argument"));
    }

    @ParameterizedTest
    @ValueSource(strings = {"ANSI_X3.4-1968", "ISO-8859-1", "an encoding Java does not have"})
    void asciiNameIsReadWhateverTheEncoding(String encoding) {
        FileNameEncoding names = new FileNameEncoding(encoding, false);

        assertNull(names.refusalOfName("tables/orders-001_v2.xml", "its name"));
    }

    @ParameterizedTest
    @ValueSource(strings = {"ANSI_X3.4-1968", "ISO-8859-1", "an encoding Java does not have"})
    void nameOutsideAsciiIsRefusedWhenTheJvmDoesNotEncodeNamesAsUtf8(String encoding) {
        FileNameEncoding names = new FileNameEncoding(encoding, false);

        assertEquals(
            "its name holds characters outside ASCII, and this JVM encodes file names as "
                + encoding + ", not UTF-8, which the locale it runs under decides"
                + " (LC_ALL, LC_CTYPE, LANG): run it under a UTF-8 locale, such as"
                + " LC_ALL=C.UTF-8",
            names.refusalOfName(NAME_OUTSIDE_ASCII, "its name"));
    }

    @Test
    void nameTheJvmReadAsOtherCharactersIsRefused() {
        FileNameEncoding names = new FileNameEncoding("ISO-8859-1", false);

        assertNotNull(names.refusalOfName("alla/001-fÃ¶rsta.sql", "a file under it"));
    }

    @Test
    void pathTheJvmDidNotDecodeIsRefusedAndTheReasonSaysWhatHasIt() {
        FileNameEncoding names = new FileNameEncoding("ANSI_X3.4-1968", false);

        String refusal =
            names.refusalOfUndecodedPath(PATH_THE_JVM_DID_NOT_DECODE, "the --changelog argument");

        assertNotNull(refusal);
        assertTrue(refusal.startsWith("the --changelog argument holds characters outside ASCII"
            + " that this JVM could not decode, and this JVM encodes file names as"
            + " ANSI_X3.4-1968, not UTF-8"), refusal);
    }

    @Test
    void pathDecodedUnderASingleByteLocaleStillOpensItsFileAndIsUsed() {
        FileNameEncoding names = new FileNameEncoding("ISO-8859-1", false);

        assertNull(names.refusalOfUndecodedPath(PATH_DECODED_AS_ISO_8859_1, "the argument"));
    }

    @Test
    void noNameIsRefusedWhereTheFileSystemKeepsNamesAsCharacters() {
        FileNameEncoding names = new FileNameEncoding("Cp1252", true);

        assertNull(names.refusalOfName(NAME_OUTSIDE_ASCII, "its name"));
        assertNull(names.refusalOfUndecodedPath(PATH_THE_JVM_DID_NOT_DECODE, "the argument"));
    }

    @Test
    void noNameIsRefusedUnderAJvmThatDoesNotSayHowItEncodesNames() {
        FileNameEncoding names = new FileNameEncoding(null, false);

        assertNull(names.refusalOfName(NAME_OUTSIDE_ASCII, "its name"));
        assertNull(names.refusalOfUndecodedPath(PATH_THE_JVM_DID_NOT_DECODE, "the argument"));
    }

    private static final FileNameEncoding UNDER_A_POSIX_LOCALE =
        new FileNameEncoding("ANSI_X3.4-1968", false);
    private static final FileNameEncoding UNDER_AN_ISO_8859_1_LOCALE =
        new FileNameEncoding("ISO-8859-1", false);
    private static final String WHY =
        "this JVM encodes file names as ANSI_X3.4-1968, not UTF-8, which the locale it runs"
        + " under decides (LC_ALL, LC_CTYPE, LANG): run it under a UTF-8 locale, such as"
        + " LC_ALL=C.UTF-8";

    private static String refusalOfArguments(
            String changelog, List<String> searchPaths, List<String> readableRoots,
            String workingDirectory, FileNameEncoding names) {
        ProjectFiles.RefusedFileException refusal = LiquibaseBridge.refusalOfAnArgument(
            changelog, searchPaths, readableRoots, workingDirectory, names);
        return refusal == null ? null : refusal.getMessage();
    }

    @Test
    void argumentsAndWorkingDirectoryInAsciiAreUsedUnderAPosixLocale() {
        assertNull(refusalOfArguments("db/master.xml", List.of("db"), List.of("/project"),
            "/project", UNDER_A_POSIX_LOCALE));
    }

    @Test
    void changelogArgumentTheJvmDidNotDecodeIsRefusedWithoutThePathTheJvmMadeOfIt() {
        assertEquals(
            "refused to read files: the --changelog argument holds characters outside ASCII"
                + " that this JVM could not decode, and " + WHY,
            refusalOfArguments(PATH_THE_JVM_DID_NOT_DECODE, List.of(), List.of(), "/project",
                UNDER_A_POSIX_LOCALE));
    }

    @Test
    void searchPathReadableRootAndWorkingDirectoryTheJvmDidNotDecodeAreRefused() {
        String undecoded = "/srv/\uFFFD\uFFFDsa/project";

        assertEquals(
            "refused to read files: a --search-path argument holds characters outside ASCII"
                + " that this JVM could not decode, and " + WHY,
            refusalOfArguments("master.xml", List.of("db", undecoded), List.of(), "/project",
                UNDER_A_POSIX_LOCALE));
        assertEquals(
            "refused to read files: a --readable-root argument holds characters outside ASCII"
                + " that this JVM could not decode, and " + WHY,
            refusalOfArguments("master.xml", List.of(), List.of("/project", undecoded),
                "/project", UNDER_A_POSIX_LOCALE));
        assertEquals(
            "refused to read files: the working directory holds characters outside ASCII"
                + " that this JVM could not decode, and " + WHY,
            refusalOfArguments("master.xml", List.of(), List.of(), undecoded,
                UNDER_A_POSIX_LOCALE));
    }

    @Test
    void searchPathDecodedUnderASingleByteLocaleIsRefusedAsItIsWrittenToTheOutput() {
        String refusal = refusalOfArguments("master.xml", List.of("Ã¤ndringar"), List.of(),
            "/project", UNDER_AN_ISO_8859_1_LOCALE);

        assertNotNull(refusal);
        assertTrue(refusal.startsWith("refused to read files: a --search-path argument holds"
            + " characters outside ASCII, and this JVM encodes file names as ISO-8859-1"),
            refusal);
    }

    @Test
    void pathsThatAreOnlyOpenedAreUsedWhenDecodedUnderASingleByteLocale() {
        assertNull(refusalOfArguments(PATH_DECODED_AS_ISO_8859_1, List.of(),
            List.of("/srv/Ã¥sa/project"), "/srv/Ã¥sa/project", UNDER_AN_ISO_8859_1_LOCALE));
    }

    @Test
    void argumentsOutsideAsciiAreUsedUnderAUtf8Locale() {
        assertNull(refusalOfArguments("ändringar/huvud.xml", List.of("ändringar"),
            List.of("/srv/åsa"), "/srv/åsa", new FileNameEncoding("UTF-8", false)));
    }

    @Test
    void changelogNamedOutsideAsciiIsRefusedUnderASingleByteLocaleWithoutTheNameTheJvmMadeOfIt() {
        ProjectFiles.RefusedFileException refusal = LiquibaseBridge.refusalOfTheChangelogName(
            "huvud-Ã¶.xml", UNDER_AN_ISO_8859_1_LOCALE);

        assertNotNull(refusal);
        assertEquals(
            "refused to read files: the name of the changelog, in the --changelog argument,"
                + " holds characters outside ASCII, and this JVM encodes file names as"
                + " ISO-8859-1, not UTF-8, which the locale it runs under decides"
                + " (LC_ALL, LC_CTYPE, LANG): run it under a UTF-8 locale, such as"
                + " LC_ALL=C.UTF-8",
            refusal.getMessage());
    }

    @Test
    void changelogNamedInAsciiOrUnderAUtf8LocaleIsNotRefusedForItsName() {
        assertNull(LiquibaseBridge.refusalOfTheChangelogName(
            "db/master.xml", UNDER_AN_ISO_8859_1_LOCALE));
        assertNull(LiquibaseBridge.refusalOfTheChangelogName(
            "huvud-ö.xml", new FileNameEncoding("UTF-8", false)));
    }

    @ParameterizedTest
    @ValueSource(strings = {
        "/srv/\uFFFD\uFFFDsa/project", "/srv/Ã¥sa/project", "alla/001-fÃ¶rsta.sql"})
    void pathOutsideAsciiIsNotShownInAMessageWhenTheJvmDoesNotReadNamesAsUtf8(String path) {
        assertEquals(FileNameEncoding.NOT_SHOWN, UNDER_A_POSIX_LOCALE.shown(path));
        assertEquals(FileNameEncoding.NOT_SHOWN, UNDER_AN_ISO_8859_1_LOCALE.shown(path));
    }

    @Test
    void pathInAsciiIsShownWhateverTheEncodingAndEveryPathUnderAUtf8Locale() {
        assertEquals("/srv/project/db", UNDER_A_POSIX_LOCALE.shown("/srv/project/db"));
        assertEquals("/srv/åsa/project",
            new FileNameEncoding("UTF-8", false).shown("/srv/åsa/project"));
    }
}
