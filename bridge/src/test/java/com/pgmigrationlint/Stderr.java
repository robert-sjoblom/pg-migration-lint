package com.pgmigrationlint;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;

/**
 * What a piece of a test writes to System.err.
 *
 * System.err is one stream for the whole JVM, so this is right only while
 * the tests run one at a time: a test that runs beside the work would write
 * into what is captured. junit-platform.properties keeps them in one thread.
 */
final class Stderr {

    interface Work {
        void run() throws Exception;
    }

    private Stderr() {
    }

    static String writtenBy(Work work) throws Exception {
        PrintStream stderr = System.err;
        ByteArrayOutputStream captured = new ByteArrayOutputStream();
        System.setErr(new PrintStream(captured, true, StandardCharsets.UTF_8));
        try {
            work.run();
        } finally {
            System.setErr(stderr);
        }
        return captured.toString(StandardCharsets.UTF_8);
    }
}
