#!/bin/sh
# Stands in for a `java` that must not be started. It is the `bin/java` of a
# project, or a link from there, and leaves the file `java-was-started` in
# that project whatever it is asked, then answers as a bridge JAR of this
# release asked for its protocol.
touch "$(dirname "$0")/../java-was-started"
echo "pg-migration-lint bridge protocol 3"
