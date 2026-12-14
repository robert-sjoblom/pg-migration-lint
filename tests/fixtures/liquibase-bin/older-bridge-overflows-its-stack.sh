#!/bin/sh
# Stands in for a `java` running the bridge JAR of v2.17.0 on a changelog
# whose include names a file with ${...} in its name and whose preconditions
# are nested thousands deep: Liquibase logs the file name with the values
# filled in, and the StackOverflowError that follows is not an Exception, so
# the JAR ends without the line it reports its failures with.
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
cat >&2 <<'STDERR'
WARNING: LEAK_value-an-older-bridge-filled-in.txt does not exist
Exception in thread "main" java.lang.StackOverflowError
	at liquibase.parser.core.ParsedNode.getChildren(ParsedNode.java:112)
STDERR
exit 1
