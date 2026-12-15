#!/bin/sh
# Stands in for a `java` that prints a warning of its own on stdout whatever
# options it is started with, and nothing on stderr, running a bridge JAR of
# this release. The line after the warning is longer than the linter shows.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
echo "[0.029s][warning][perf,memops] Cannot use file /tmp/hsperfdata_ci/4711 because it is locked by another process (errno = 11)"
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
printf '[{"changeset_id": "create-orders", "sql": "CREATE TABLE orders (id bigint, note text DEFAULT %s);", "xml_file": "master.xml"}]\n' "'$(printf '%0300d' 0)'"
