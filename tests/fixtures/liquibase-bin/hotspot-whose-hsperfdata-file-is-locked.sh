#!/bin/sh
# Stands in for a HotSpot `java` that finds its hsperfdata file locked by
# another process, running a bridge JAR of this release. As HotSpot does, it
# prints the warning about the file on stdout, or on stderr when
# -Xlog:all=warning:stderr sends its log there, and never looks at the file
# when it is started with -XX:-UsePerfData.
warning="[0.029s][warning][perf,memops] Cannot use file /tmp/hsperfdata_ci/4711 because it is locked by another process (errno = 11)"
case " $* " in
  *" -XX:-UsePerfData "*) ;;
  *" -Xlog:all=warning:stderr "*) echo "$warning" >&2 ;;
  *) echo "$warning" ;;
esac
while [ $# -gt 0 ] && [ "$1" != -jar ]; do shift; done
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
cat <<'JSON'
[{"changeset_id": "create-orders", "sql": "CREATE TABLE orders (id bigint);", "xml_file": "master.xml"}]
JSON
