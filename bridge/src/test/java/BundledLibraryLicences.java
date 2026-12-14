import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HexFormat;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.function.Predicate;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;

/**
 * Fails the build of the bridge JAR when a library in it has no licence entry.
 *
 * <p>The JAR's {@code META-INF/LICENSE} is the Apache License 2.0, unchanged,
 * followed by a heading and an index. The libraries of the JAR are the
 * artifacts of {@code META-INF/licenses/bundled-libraries.txt}, the dependency
 * tree that {@code pom.xml} has Maven write into the JAR, and the artifacts
 * whose {@code META-INF/maven/<group>/<artifact>/pom.properties} it holds,
 * which not every library has. The bridge itself is one of them. Each must
 * have an entry in the index: a line that is its {@code group:artifact},
 * followed by indented lines, of which at least one is {@code Text: <path>}
 * and each such path is {@code META-INF/LICENSE} or a file under
 * {@code META-INF/licenses/} that is not empty. An entry for an artifact the
 * JAR does not hold fails too, and so does a JAR without
 * {@code META-INF/NOTICE}.
 *
 * <p>{@code pom.xml} runs this file with {@code java} after it has shaded the
 * JAR, so {@code mvn package} fails for a JAR that does not pass. Its second
 * argument is the class path of the libraries: a licence file that is a copy
 * of one in a library's JAR is compared with it. The file is in the test
 * sources so that {@code BundledLibraryLicencesTest} can call it.
 */
public final class BundledLibraryLicences {
    static final String LICENCE_FILE = "META-INF/LICENSE";
    static final String LICENCE_DIRECTORY = "META-INF/licenses/";
    static final String NOTICE = "META-INF/NOTICE";
    static final String DEPENDENCY_TREE = LICENCE_DIRECTORY + "bundled-libraries.txt";
    static final String INDEX_HEADING = "LICENCES OF THE PARTS OF THIS JAR";
    static final String INDEX_SEPARATOR =
            "\n" + "=".repeat(80) + "\n" + INDEX_HEADING + "\n" + "=".repeat(80) + "\n";
    /** Of https://www.apache.org/licenses/LICENSE-2.0.txt. */
    static final String APACHE_LICENSE_SHA256 =
            "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30";

    private static final Pattern DEPENDENCY_TREE_LINE =
            Pattern.compile("[-+|\\\\ ]*([^:\\s]+):([^:\\s]+):[^:\\s]+:[^:\\s]+(:[^:\\s]+)?");
    private static final Pattern POM_PROPERTIES =
            Pattern.compile("META-INF/maven/([^/]+)/([^/]+)/pom\\.properties");
    private static final Pattern COORDINATES = Pattern.compile("[A-Za-z0-9_.-]+:[A-Za-z0-9_.-]+");
    private static final Pattern TEXT_LINE = Pattern.compile("\\s+Text:\\s+(\\S+)\\s*");

    /** A licence file of the JAR that must be byte for byte a file of a library's own JAR. */
    record CopiedLicence(String inBridgeJar, Pattern libraryJarName, String inLibraryJar) {
    }

    private static final List<CopiedLicence> COPIED_LICENCES = List.of(new CopiedLicence(
            LICENCE_DIRECTORY + "jaxb-api-LICENSE.txt",
            Pattern.compile("jaxb-api-\\d[^/]*\\.jar"),
            "META-INF/LICENSE.txt"));

    private BundledLibraryLicences() {
    }

    public static void main(String[] args) throws IOException {
        if (args.length < 1 || args.length > 2) {
            System.err.println("usage: java BundledLibraryLicences.java <jar> [<class path of the libraries>]");
            System.exit(2);
        }
        List<String> problems;
        try (ZipFile jar = new ZipFile(args[0])) {
            problems = problemsOfJar(jar);
            if (args.length == 2) {
                problems.addAll(licencesThatDifferFromTheLibrarys(jar, args[1]));
            }
        }
        if (!problems.isEmpty()) {
            System.err.println("The licence entries of " + args[0] + " are incomplete:");
            problems.forEach(problem -> System.err.println("  - " + problem));
            System.err.println("Each library needs an entry in the index of src/main/resources/"
                    + LICENCE_FILE + ", and its licence text under src/main/resources/"
                    + LICENCE_DIRECTORY + " unless it is the Apache License 2.0.");
            System.exit(1);
        }
    }

    private static List<String> problemsOfJar(ZipFile jar) throws IOException {
        List<String> problems = new ArrayList<>();
        if (isMissingOrEmpty(jar, NOTICE)) {
            problems.add(NOTICE + " is missing or empty");
        }
        boolean hasWhatTheIndexCheckReads = true;
        for (String required : List.of(LICENCE_FILE, DEPENDENCY_TREE)) {
            if (isMissingOrEmpty(jar, required)) {
                problems.add(required + " is missing or empty");
                hasWhatTheIndexCheckReads = false;
            }
        }
        if (!hasWhatTheIndexCheckReads) {
            return problems;
        }
        Set<String> artifactsWithPomProperties = new TreeSet<>();
        jar.stream().forEach(entry -> {
            Matcher matcher = POM_PROPERTIES.matcher(entry.getName());
            if (matcher.matches()) {
                artifactsWithPomProperties.add(matcher.group(1) + ":" + matcher.group(2));
            }
        });
        problems.addAll(problemsOf(
                textOf(jar, LICENCE_FILE),
                textOf(jar, DEPENDENCY_TREE),
                artifactsWithPomProperties,
                name -> !isMissingOrEmpty(jar, name)));
        return problems;
    }

    static List<String> problemsOf(
            String licenceFile,
            String dependencyTree,
            Set<String> artifactsWithPomProperties,
            Predicate<String> isFileOfTheJar) {
        List<String> problems = new ArrayList<>();
        int separator = licenceFile.indexOf(INDEX_SEPARATOR);
        if (separator < 0 || separator != licenceFile.lastIndexOf(INDEX_SEPARATOR)) {
            problems.add(LICENCE_FILE + " must have the heading '" + INDEX_HEADING
                    + "' once, between two lines of 80 '=' and after an empty line");
            return problems;
        }
        String licenceText = licenceFile.substring(0, separator);
        String index = licenceFile.substring(separator + INDEX_SEPARATOR.length());

        if (!APACHE_LICENSE_SHA256.equals(sha256Of(licenceText))) {
            problems.add("the text of " + LICENCE_FILE + " above the heading is not the Apache License 2.0"
                    + " byte for byte as https://www.apache.org/licenses/LICENSE-2.0.txt has it");
        }
        for (String line : licenceText.split("\\R")) {
            if (COORDINATES.matcher(line).matches() || TEXT_LINE.matcher(line).matches()) {
                problems.add("a line of the licence text of " + LICENCE_FILE
                        + " reads as a line of the index: " + line);
            }
        }

        Set<String> bundled = new TreeSet<>(artifactsWithPomProperties);
        bundled.addAll(artifactsOfDependencyTree(dependencyTree, problems));
        Map<String, List<String>> textsByArtifact = indexEntries(index);

        for (String artifact : bundled) {
            if (!textsByArtifact.containsKey(artifact)) {
                problems.add(artifact + " is in the JAR and has no entry in " + LICENCE_FILE);
            }
        }
        textsByArtifact.forEach((artifact, texts) -> {
            if (!bundled.contains(artifact)) {
                problems.add(artifact + " has an entry in " + LICENCE_FILE + " and is not in the JAR");
            }
            if (texts.isEmpty()) {
                problems.add("the entry of " + artifact + " has no 'Text:' line");
            }
            for (String text : texts) {
                if (!text.equals(LICENCE_FILE) && !text.startsWith(LICENCE_DIRECTORY)) {
                    problems.add("the entry of " + artifact + " names " + text + ", which is neither "
                            + LICENCE_FILE + " nor under " + LICENCE_DIRECTORY);
                } else if (!isFileOfTheJar.test(text)) {
                    problems.add("the entry of " + artifact + " names " + text
                            + ", which is missing or empty");
                }
            }
        });
        return problems;
    }

    static Set<String> artifactsOfDependencyTree(String dependencyTree, List<String> problems) {
        Set<String> artifacts = new TreeSet<>();
        for (String line : dependencyTree.split("\\R")) {
            Matcher matcher = DEPENDENCY_TREE_LINE.matcher(line);
            if (matcher.matches()) {
                artifacts.add(matcher.group(1) + ":" + matcher.group(2));
            } else if (!line.isBlank()) {
                problems.add(DEPENDENCY_TREE + " has a line that is not 'group:artifact:type:version:scope'"
                        + " (a classifier or a mark such as '(optional)' is not read; extend"
                        + " BundledLibraryLicences for it): " + line);
            }
        }
        return artifacts;
    }

    static Map<String, List<String>> indexEntries(String index) {
        Map<String, List<String>> textsByArtifact = new LinkedHashMap<>();
        List<String> textsOfCurrentEntry = null;
        for (String line : index.split("\\R")) {
            if (COORDINATES.matcher(line).matches()) {
                textsOfCurrentEntry = textsByArtifact.computeIfAbsent(line, artifact -> new ArrayList<>());
            } else if (line.isBlank()) {
                textsOfCurrentEntry = null;
            } else if (textsOfCurrentEntry != null) {
                Matcher matcher = TEXT_LINE.matcher(line);
                if (matcher.matches()) {
                    textsOfCurrentEntry.add(matcher.group(1));
                }
            }
        }
        return textsByArtifact;
    }

    static String sha256Of(String text) {
        try {
            return HexFormat.of().formatHex(
                    MessageDigest.getInstance("SHA-256").digest(text.getBytes(StandardCharsets.UTF_8)));
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException(e);
        }
    }

    private static List<String> licencesThatDifferFromTheLibrarys(ZipFile jar, String classPath)
            throws IOException {
        List<String> problems = new ArrayList<>();
        for (String element : classPath.split(Pattern.quote(File.pathSeparator))) {
            File file = new File(element);
            for (CopiedLicence copied : COPIED_LICENCES) {
                if (!file.isFile() || !copied.libraryJarName().matcher(file.getName()).matches()) {
                    continue;
                }
                try (ZipFile libraryJar = new ZipFile(file)) {
                    ZipEntry original = libraryJar.getEntry(copied.inLibraryJar());
                    ZipEntry copy = jar.getEntry(copied.inBridgeJar());
                    if (original == null || copy == null || !Arrays.equals(
                            libraryJar.getInputStream(original).readAllBytes(),
                            jar.getInputStream(copy).readAllBytes())) {
                        problems.add(copied.inBridgeJar() + " is not byte for byte "
                                + copied.inLibraryJar() + " of " + file.getName());
                    }
                }
            }
        }
        return problems;
    }

    private static String textOf(ZipFile jar, String name) throws IOException {
        return new String(jar.getInputStream(jar.getEntry(name)).readAllBytes(), StandardCharsets.UTF_8);
    }

    private static boolean isMissingOrEmpty(ZipFile jar, String name) {
        ZipEntry entry = jar.getEntry(name);
        if (entry == null || entry.isDirectory()) {
            return true;
        }
        try {
            return jar.getInputStream(entry).read() == -1;
        } catch (IOException e) {
            return true;
        }
    }
}
