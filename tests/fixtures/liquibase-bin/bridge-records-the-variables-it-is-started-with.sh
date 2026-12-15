#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release on a changelog
# without a changeset. It is the `bin/java` of a project, or a link from
# there, and writes the names of its environment variables to a file in the
# `started-with` directory of that project: `protocol` when it is asked for
# its protocol, `changelog` otherwise.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
case "$3" in --bridge-protocol) record=protocol ;; *) record=changelog ;; esac
env | sed 's/=.*//' > "$(dirname "$0")/../started-with/$record"
if [ "$record" = protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
echo "[]"
