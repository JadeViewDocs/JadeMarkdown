#!/bin/sh
set -eu
exec "${EMSDK_PYTHON:-python3}" "$(dirname "$0")/compat-link.py" "$@"