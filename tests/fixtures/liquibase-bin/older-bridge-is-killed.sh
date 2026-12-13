#!/bin/sh
# Stands in for a `java` running the bridge JAR of v2.17.0 on a changelog
# with an `output` change that prints ${...} on stderr and an
# `executeCommand` that kills the JVM.
# Like the JAR of v2.17.0 it ignores arguments it does not know and exits
# with its usage when none is --changelog. A run that is given a changelog
# leaves a file beside the JAR.
case " $* " in
  *" --changelog "*) : > "$2.read-a-changelog" ;;
  *) echo "Usage: java -jar liquibase-bridge.jar --changelog <path>" >&2; exit 2 ;;
esac
echo "LEAK HOME=value-an-older-bridge-filled-in" >&2
kill -9 $$
