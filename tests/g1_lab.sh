#!/bin/bash
set -eu
lab=$(mktemp -d)
trap 'rm -rf -- "$lab"' EXIT
mkdir "$lab/bin"
export LAB="$lab/bin/g1_trial"
cp "${CARGO_TARGET_DIR:-target}/debug/examples/g1_trial" "$LAB"
cp -r skills "$lab/"
python3 -B tests/g1_lab.py "$@"
