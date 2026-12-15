#!/bin/sh
# Stands in for a `java` running a bridge JAR that speaks a protocol this
# release does not know.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 20"
  exit 0
fi
echo "[]"
