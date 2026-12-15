#!/bin/sh
# Stands in for a `java` started with _JAVA_OPTIONS=-Xlog:gc running a bridge
# JAR of this release. The JVM reads _JAVA_OPTIONS after its command line, so
# it prints its log on stdout whatever options the command line holds.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
echo "Picked up _JAVA_OPTIONS: -Xlog:gc" >&2
echo "[0.002s][info][gc] Using G1"
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
cat <<'JSON'
[{"changeset_id": "create-orders", "sql": "CREATE TABLE orders (id bigint);", "xml_file": "master.xml"}]
JSON
