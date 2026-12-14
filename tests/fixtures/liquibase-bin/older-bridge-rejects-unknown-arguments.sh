#!/bin/sh
# Stands in for a `java` running a bridge JAR that exits on an argument it
# does not know, from before `--bridge-protocol` existed.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
echo "Error: unknown argument '$3'" >&2
echo "Usage: java -jar liquibase-bridge.jar --changelog <path> [--search-path <dir>]..." >&2
exit 2
