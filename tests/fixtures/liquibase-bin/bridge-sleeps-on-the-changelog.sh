#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release on a changelog
# that makes Liquibase hang: it sleeps 20 seconds without printing JSON.
# Asked for its protocol it adds a line to a file beside the JAR.
if [ "$3" = --bridge-protocol ]; then
  echo asked >> "$2.asked-for-its-protocol"
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
echo "INFO: reading the changelog" >&2
exec sleep 20
