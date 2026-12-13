package com.pgmigrationlint;

import java.util.concurrent.atomic.AtomicInteger;

/** A class a test changelog names: it counts how often it is constructed. */
public class ConstructionRecorder {

    static final AtomicInteger CONSTRUCTED = new AtomicInteger();

    public ConstructionRecorder() {
        CONSTRUCTED.incrementAndGet();
    }

    public ConstructionRecorder(String text) {
        CONSTRUCTED.incrementAndGet();
    }
}
