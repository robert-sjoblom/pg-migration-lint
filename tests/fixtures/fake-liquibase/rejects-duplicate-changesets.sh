#!/bin/sh
echo "Unexpected error running Liquibase: found 2 duplicate changesets in changelog.xml" >&2
exit 1
