#!/bin/bash
# Builds dist/Echo-Windows.zip: a folder with Echo.exe that runs from anywhere. For Git Bash on Windows.
#
# The program is not signed. Windows warns at the first start: "More info", then "Run anyway".
set -euo pipefail
cd "$(dirname "$0")/../.."

cargo build --release -p echo
target="${CARGO_TARGET_DIR:-target}"

rm -rf dist/Echo
mkdir -p dist/Echo/models
cp "$target/release/echo.exe" dist/Echo/Echo.exe
cp assets/models/ggml-silero-v5.1.2.bin dist/Echo/models/
cp THIRD-PARTY.md LICENSE dist/Echo/
./packaging/tools.sh windows dist/Echo/bin
(cd dist && 7z a -bso0 -tzip Echo-Windows.zip Echo)
ls -l dist/Echo-Windows.zip
