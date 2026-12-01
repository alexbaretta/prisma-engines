#!/usr/bin/env bash
# Check that a built wasm npm package carries the Prisma Lossless fork
# identity before it is published.
#
# Usage: script/check-lossless-wasm-package.sh <package-dir> <expected-name> <expected-version>
#   e.g. script/check-lossless-wasm-package.sh target/prisma-schema-wasm \
#          @prisma-lossless/prisma-schema-wasm 7.10.1-lossless.1

set -euo pipefail

if [[ $# -ne 3 ]]; then
    echo "usage: $0 <package-dir> <expected-name> <expected-version>" >&2
    exit 2
fi

PACKAGE_DIR="$1"
EXPECTED_NAME="$2"
EXPECTED_VERSION="$3"
EXPECTED_REPOSITORY_URL="https://github.com/alexbaretta/prisma-engines"
PACKAGE_JSON="$PACKAGE_DIR/package.json"

fail() {
    echo "check-lossless-wasm-package: $PACKAGE_DIR: $1" >&2
    exit 1
}

[[ -f "$PACKAGE_JSON" ]] || fail "missing package.json"

name=$(jq -r '.name' "$PACKAGE_JSON")
version=$(jq -r '.version' "$PACKAGE_JSON")
repository_url=$(jq -r '.repository.url' "$PACKAGE_JSON")

[[ "$EXPECTED_NAME" == @prisma-lossless/* ]] || fail "expected name $EXPECTED_NAME is not in the @prisma-lossless scope"
[[ "$name" == "$EXPECTED_NAME" ]] || fail "name is $name, expected $EXPECTED_NAME"
[[ "$version" == "$EXPECTED_VERSION" ]] || fail "version is $version, expected $EXPECTED_VERSION"
[[ "$repository_url" == "$EXPECTED_REPOSITORY_URL" ]] || fail "repository.url is $repository_url, expected $EXPECTED_REPOSITORY_URL"

wasm_count=$(find "$PACKAGE_DIR" -name '*_bg.wasm' -size +0 | wc -l | tr -d ' ')
[[ "$wasm_count" -gt 0 ]] || fail "contains no non-empty *_bg.wasm file"

echo "ok: $name@$version ($wasm_count wasm files)"
