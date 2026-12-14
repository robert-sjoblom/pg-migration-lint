#!/bin/sh
# Stands in for a `java` running the bridge JAR of v2.17.0 on a changelog
# with an `output` change that prints a JSON object on stdout and a
# changeset that fails after it, with ${...} in what the failure quotes.
# Like the JAR of v2.17.0 it ignores arguments it does not know and exits
# with its usage when none is --changelog. A run that is given a changelog
# leaves a file beside the JAR.
# The JVM options before -jar are skipped: $2 is the JAR and $3 the first
# argument of the bridge.
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
case " $* " in
  *" --changelog "*) : > "$2.read-a-changelog" ;;
  *) echo "Usage: java -jar liquibase-bridge.jar --changelog <path>" >&2; exit 2 ;;
esac
echo '{"pass_env": []}'
echo "Error processing changelog: Illegal character in path: LEAK-value-an-older-bridge-filled-in" >&2
exit 1
