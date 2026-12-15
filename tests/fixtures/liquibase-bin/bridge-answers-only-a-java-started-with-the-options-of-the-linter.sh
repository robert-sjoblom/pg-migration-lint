#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release that is of use
# only when it is started as the linter starts every `java`: with the
# options that keep the JVM's own messages off stdout, in their order,
# directly before -jar. Started any other way it fails, when it is asked
# for its protocol as well as on a changelog.
if [ "$1 $2 $3 $4 $5" != "-XX:-UsePerfData -Xlog:disable -Xlog:all=warning:stderr -XX:+DisplayVMOutputToStderr -jar" ]; then
  echo "started without the JVM options of the linter: $*" >&2
  exit 1
fi
if [ "$7" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
cat <<'JSON'
[{"changeset_id": "create-orders", "sql": "CREATE TABLE orders (id bigint);", "xml_file": "master.xml"}]
JSON
