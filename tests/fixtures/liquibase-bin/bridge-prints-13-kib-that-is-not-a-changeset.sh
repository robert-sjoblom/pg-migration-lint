#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release on a changelog
# that makes it print far more than the changesets: 200 lines of 65 bytes on
# stdout, 13000 bytes, and then it exits.
# Asked for its protocol it adds a line to a file beside the JAR.
if [ "$3" = --bridge-protocol ]; then
  echo asked >> "$2.asked-for-its-protocol"
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
line=0
while [ "$line" -lt 200 ]; do
  echo "0123456789012345678901234567890123456789012345678901234567890123"
  line=$((line + 1))
done
