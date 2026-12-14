#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release. Each time it
# is asked for its protocol it adds a line to a file beside the JAR.
if [ "$3" = --bridge-protocol ]; then
  echo asked >> "$2.asked-for-its-protocol"
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
cat <<'JSON'
[{"changeset_id": "create-orders", "sql": "CREATE TABLE orders (id bigint);", "xml_file": "master.xml"}]
JSON
