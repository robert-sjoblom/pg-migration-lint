#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release that warns a
# lot: a first line, 200 lines of 65 bytes and a last line on stderr, and one
# changeset on stdout.
# Asked for its protocol it adds a line to a file beside the JAR.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
if [ "$3" = --bridge-protocol ]; then
  echo asked >> "$2.asked-for-its-protocol"
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
echo "first warning" >&2
line=0
while [ "$line" -lt 200 ]; do
  echo "0123456789012345678901234567890123456789012345678901234567890123" >&2
  line=$((line + 1))
done
echo "last warning" >&2
cat <<'JSON'
[{"changeset_id": "create-orders", "sql": "CREATE TABLE orders (id bigint);", "xml_file": "master.xml"}]
JSON
