#!/bin/sh
# Stands in for a `java` running a bridge JAR that refuses the changelog.
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 2"
  exit 0
fi
echo "Error processing changelog: master.xml: the bridge does not read this changelog" >&2
exit 3
