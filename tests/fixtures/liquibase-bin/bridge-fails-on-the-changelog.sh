#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release that fails on
# the changelog.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
echo "Error processing changelog: Error parsing line 12 column 40 of master.xml" >&2
exit 1
