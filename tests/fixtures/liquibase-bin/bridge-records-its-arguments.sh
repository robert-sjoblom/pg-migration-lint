#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release on a changelog
# without a changeset. It is the `bin/java` of a project, or a link from
# there, and writes the arguments it is given with the changelog to the file
# `arguments` of that project.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
printf '%s\n' "$*" > "$(dirname "$0")/../arguments"
echo "[]"
