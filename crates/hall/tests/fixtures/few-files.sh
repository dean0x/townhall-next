#!/bin/bash
# Start a program with the small limit of open files that a plain terminal has.
ulimit -S -n 256
exec "$@"
