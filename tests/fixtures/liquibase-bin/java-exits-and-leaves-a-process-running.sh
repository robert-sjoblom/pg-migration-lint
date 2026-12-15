#!/bin/sh
# Stands in for a `java` that is a wrapper: it prints a line on stderr,
# starts a process that keeps its stdout open for 20 seconds, and exits
# with a failure at once. Asked for its protocol it adds a line to a file
# beside the JAR first.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
if [ "$3" = --bridge-protocol ]; then
  echo asked >> "$2.asked-for-its-protocol"
fi
echo "wrapper: the JVM was started in the background" >&2
sleep 20 2>/dev/null &
exit 1
