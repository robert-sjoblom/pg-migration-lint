#!/bin/sh
# Stands in for a `liquibase` binary that starts and then rejects the changelog.
cat >&2 <<'STDERR'
Starting Liquibase at 10:00:00 (version 4.29.0)

Unexpected error running Liquibase: Error parsing line 12 column 40 of master.xml

For more information, please use the --log-level flag

STDERR
exit 1
