#!/bin/sh
# Stands in for a `java` running a bridge JAR that exits on an argument it
# does not know, from before `--bridge-protocol` existed.
echo "Error: unknown argument '$3'" >&2
echo "Usage: java -jar liquibase-bridge.jar --changelog <path> [--search-path <dir>]..." >&2
exit 2
