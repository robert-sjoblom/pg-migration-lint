#!/bin/sh
# Stands in for a `java` running a bridge JAR from before the bridge kept the
# environment out of changelogs, on a changelog it reads without a failure.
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
cat <<'JSON'
[{"changeset_id": "create-orders", "sql": "CREATE TABLE t_value-an-older-bridge-filled-in (id bigint);", "xml_file": "master.xml"}]
JSON
