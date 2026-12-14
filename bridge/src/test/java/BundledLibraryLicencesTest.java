import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Set;
import org.junit.jupiter.api.Test;

class BundledLibraryLicencesTest {
    private static final String TREE = String.join("\n",
            "com.pgmigrationlint:liquibase-bridge:jar:1.0.0",
            "+- org.liquibase:liquibase-core:jar:4.33.0:compile",
            "|  \\- javax.xml.bind:jaxb-api:jar:2.3.1:compile",
            "\\- com.google.code.gson:gson:jar:2.15.0:compile",
            "");
    private static final String INDEX = String.join("\n",
            "",
            "com.pgmigrationlint:liquibase-bridge",
            "    Licence: MIT OR Apache-2.0, at your option",
            "    Text: META-INF/licenses/MIT.txt",
            "    Text: META-INF/LICENSE",
            "",
            "org.liquibase:liquibase-core",
            "    Text: META-INF/LICENSE",
            "",
            "com.google.code.gson:gson",
            "    Text: META-INF/LICENSE",
            "",
            "javax.xml.bind:jaxb-api",
            "    Text: META-INF/licenses/jaxb-api-LICENSE.txt",
            "    Source code: https://example.org/",
            "");

    private static String committedLicenceFile() throws IOException {
        return Files.readString(Path.of("src/main/resources/META-INF/LICENSE"), StandardCharsets.UTF_8);
    }

    private static String apacheLicenseText() throws IOException {
        String committed = committedLicenceFile();
        return committed.substring(0, committed.indexOf(BundledLibraryLicences.INDEX_SEPARATOR));
    }

    private static String licenceFileWith(String index) throws IOException {
        return apacheLicenseText() + BundledLibraryLicences.INDEX_SEPARATOR + index;
    }

    private static List<String> problemsOf(String licenceFile, String tree) {
        return BundledLibraryLicences.problemsOf(licenceFile, tree, Set.of(), name -> true);
    }

    @Test
    void theTextAboveTheIndexOfTheCommittedLicenceFileIsTheApacheLicense() throws IOException {
        assertEquals(
                BundledLibraryLicences.APACHE_LICENSE_SHA256,
                BundledLibraryLicences.sha256Of(apacheLicenseText()));
    }

    @Test
    void theCommittedIndexNamesOnlyFilesTheBuildPutsInTheJar() throws IOException {
        String committed = committedLicenceFile();
        String index = committed.substring(
                committed.indexOf(BundledLibraryLicences.INDEX_SEPARATOR)
                        + BundledLibraryLicences.INDEX_SEPARATOR.length());
        BundledLibraryLicences.indexEntries(index).forEach((artifact, texts) -> {
            assertTrue(!texts.isEmpty(), artifact + " has no Text: line");
            for (String text : texts) {
                assertTrue(Files.isRegularFile(Path.of("src/main/resources", text)), artifact + ": " + text);
            }
        });
    }

    @Test
    void anIndexWithAnEntryForEveryArtifactOfTheTreeHasNoProblems() throws IOException {
        assertEquals(List.of(), problemsOf(licenceFileWith(INDEX), TREE));
    }

    @Test
    void anArtifactOfTheTreeWithoutAnEntryIsAProblem() throws IOException {
        String tree = TREE + "\\- org.example:new-library:jar:1.0:runtime\n";
        assertEquals(
                List.of("org.example:new-library is in the JAR and has no entry in META-INF/LICENSE"),
                problemsOf(licenceFileWith(INDEX), tree));
    }

    @Test
    void anArtifactKnownOnlyByItsPomPropertiesWithoutAnEntryIsAProblem() throws IOException {
        assertEquals(
                List.of("org.example:shaded-in is in the JAR and has no entry in META-INF/LICENSE"),
                BundledLibraryLicences.problemsOf(
                        licenceFileWith(INDEX), TREE, Set.of("org.example:shaded-in"), name -> true));
    }

    @Test
    void anEntryForAnArtifactThatIsNotInTheTreeIsAProblem() throws IOException {
        String index = INDEX + "\norg.example:gone\n    Text: META-INF/LICENSE\n";
        assertEquals(
                List.of("org.example:gone has an entry in META-INF/LICENSE and is not in the JAR"),
                problemsOf(licenceFileWith(index), TREE));
    }

    @Test
    void anEntryWithoutATextLineIsAProblem() throws IOException {
        String index = INDEX.replace("com.google.code.gson:gson\n    Text: META-INF/LICENSE\n",
                "com.google.code.gson:gson\n    Licence: Apache License 2.0\n");
        assertEquals(
                List.of("the entry of com.google.code.gson:gson has no 'Text:' line"),
                problemsOf(licenceFileWith(index), TREE));
    }

    @Test
    void aTextThatIsNotInTheJarIsAProblem() throws IOException {
        assertEquals(
                List.of("the entry of javax.xml.bind:jaxb-api names META-INF/licenses/jaxb-api-LICENSE.txt,"
                        + " which is missing or empty"),
                BundledLibraryLicences.problemsOf(licenceFileWith(INDEX), TREE, Set.of(),
                        name -> !name.equals("META-INF/licenses/jaxb-api-LICENSE.txt")));
    }

    @Test
    void aTextOutsideTheLicenceFileAndTheLicenceDirectoryIsAProblem() throws IOException {
        String index = INDEX.replace("META-INF/licenses/jaxb-api-LICENSE.txt", "META-INF/MANIFEST.MF");
        assertEquals(
                List.of("the entry of javax.xml.bind:jaxb-api names META-INF/MANIFEST.MF, which is neither"
                        + " META-INF/LICENSE nor under META-INF/licenses/"),
                problemsOf(licenceFileWith(index), TREE));
    }

    @Test
    void aLicenceFileWithoutTheIndexHeadingIsAProblem() throws IOException {
        List<String> problems = problemsOf(apacheLicenseText() + INDEX, TREE);
        assertEquals(1, problems.size());
        assertTrue(problems.get(0).contains("must have the heading"), problems.get(0));
    }

    @Test
    void aChangedLicenceTextIsAProblem() throws IOException {
        String changed = licenceFileWith(INDEX).replace("submitted to Licensor", "submitted to the Licensor");
        List<String> problems = problemsOf(changed, TREE);
        assertEquals(1, problems.size());
        assertTrue(problems.get(0).contains("is not the Apache License 2.0"), problems.get(0));
    }

    @Test
    void aLineOfTheLicenceTextThatReadsAsAnEntryIsAProblem() throws IOException {
        String withEntryInText = "org.example:in-the-text\n" + licenceFileWith(INDEX);
        List<String> problems = problemsOf(withEntryInText, TREE);
        assertTrue(
                problems.contains("a line of the licence text of META-INF/LICENSE reads as a line of the"
                        + " index: org.example:in-the-text"),
                problems.toString());
    }

    @Test
    void treeLinesWithAClassifierOrAnOptionalMarkAreProblemsThatSayWhatIsNotRead() {
        List<String> problems = new ArrayList<>();
        Set<String> artifacts = BundledLibraryLicences.artifactsOfDependencyTree(String.join("\n",
                "com.pgmigrationlint:liquibase-bridge:jar:1.0.0",
                "+- org.example:with-classifier:jar:linux-x86_64:1.0:compile",
                "\\- org.example:optional:jar:1.0:compile (optional)",
                ""), problems);
        assertEquals(Set.of("com.pgmigrationlint:liquibase-bridge"), artifacts);
        assertEquals(2, problems.size(), problems.toString());
        for (String problem : problems) {
            assertTrue(problem.contains("a classifier or a mark such as '(optional)' is not read"), problem);
        }
    }
}
