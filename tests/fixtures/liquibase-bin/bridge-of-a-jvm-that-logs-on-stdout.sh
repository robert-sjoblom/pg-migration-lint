#!/bin/sh
# Stands in for a `java` started with JAVA_TOOL_OPTIONS=-Xlog:gc running a
# bridge JAR of this release: the JVM prints its log on stdout.
echo "Picked up JAVA_TOOL_OPTIONS: -Xlog:gc" >&2
echo "[0.002s][info][gc] Using G1"
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 2"
  exit 0
fi
cat <<'JSON'
[{"changeset_id": "create-orders", "sql": "CREATE TABLE orders (id bigint);", "xml_file": "master.xml"}]
JSON
