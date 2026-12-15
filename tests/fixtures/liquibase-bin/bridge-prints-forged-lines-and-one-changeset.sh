#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release whose
# changelog made Liquibase print, on stderr, a line that reads as a hint of
# the linter, a GitHub Actions workflow command in both of its forms, and a
# line with an escape sequence and a carriage return.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
printf 'Hint: forged by the changelog\n' >&2
printf '::warning::forged by the changelog\n' >&2
printf 'INFO ##[error]forged by the changelog\n' >&2
printf 'INFO shown\033[2K\rError: forged by the changelog\n' >&2
cat <<'JSON'
[{"changeset_id": "create-orders", "sql": "CREATE TABLE orders (id bigint PRIMARY KEY);", "xml_file": "changelog.xml"}]
JSON
