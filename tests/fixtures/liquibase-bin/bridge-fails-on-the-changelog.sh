#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release that fails on
# the changelog.
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 2"
  exit 0
fi
echo "Error processing changelog: Error parsing line 12 column 40 of master.xml" >&2
exit 1
