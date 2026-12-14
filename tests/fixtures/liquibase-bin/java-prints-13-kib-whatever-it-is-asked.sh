#!/bin/sh
# Stands in for a `java` that prints without regard to what it is asked,
# also for its protocol: 200 lines of 65 bytes on stdout, 13000 bytes, and
# then it exits.
line=0
while [ "$line" -lt 200 ]; do
  echo "0123456789012345678901234567890123456789012345678901234567890123"
  line=$((line + 1))
done
