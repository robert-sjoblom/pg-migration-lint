#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release. It is the
# `bin/java` of a project, or a link from there, and its changesets are the
# `changesets.json` of that project.
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
cat "$(dirname "$0")/../changesets.json"
