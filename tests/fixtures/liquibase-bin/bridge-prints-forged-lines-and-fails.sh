#!/bin/sh
# Stands in for a `java` running a bridge JAR of this release that fails on
# a changelog which made Liquibase print, on stderr, a line that reads as a
# hint of the linter, a GitHub Actions workflow command, and a line with an
# escape sequence and a carriage return.
if [ "$3" = --bridge-protocol ]; then
  echo "pg-migration-lint bridge protocol 3"
  exit 0
fi
printf 'Error processing changelog: why\n' >&2
printf 'Hint: forged by the changelog\n' >&2
printf '::warning::forged by the changelog\n' >&2
printf 'INFO shown\033[2K\rError: forged by the changelog\n' >&2
exit 1
