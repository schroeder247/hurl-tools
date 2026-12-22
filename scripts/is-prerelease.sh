#!/usr/bin/env bash
# Prints "true" if a version is a pre-release, else "false": every 0.x is one, and from 1.0
# on an odd minor (1.1.x, 1.3.x), VS Code's convention for extensions.
#
# Usage: scripts/is-prerelease.sh <major.minor.patch>
set -euo pipefail

IFS=. read -r major minor _ <<<"$1"
if [ "$major" -eq 0 ] || [ $((minor % 2)) -eq 1 ]; then echo true; else echo false; fi
