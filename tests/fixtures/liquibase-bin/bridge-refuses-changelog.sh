#!/bin/sh
# Stands in for a `java` running a bridge JAR that refuses the changelog.
echo "Error processing changelog: master.xml: the bridge does not read this changelog" >&2
exit 3
