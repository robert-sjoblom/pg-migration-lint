#!/bin/sh
# Stands in for a `liquibase` that must not be started. It is the
# `bin/liquibase` of a project, or a link from there, and leaves the file
# `liquibase-was-started` in that project.
touch "$(dirname "$0")/../liquibase-was-started"
