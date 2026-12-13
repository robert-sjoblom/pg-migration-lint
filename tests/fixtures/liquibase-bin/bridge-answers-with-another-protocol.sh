#!/bin/sh
# Stands in for a `java` running a bridge JAR that speaks a protocol this
# release does not know.
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 20"
  exit 0
fi
echo "[]"
