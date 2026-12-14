#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release. The sql of its
# one changeset is the arguments it was started with, the JVM options before
# -jar included.
arguments="$*"
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
printf '[{"changeset_id": "arguments", "sql": "%s", "xml_file": "master.xml"}]\n' "$arguments"
