#!/usr/bin/env bash
# Assemble a publishable @prisma-lossless/schema-engine-<name> npm package
# from a schema-engine binary built by build-lossless-schema-engine.yml.
#
# Usage: script/pack-schema-engine-package.sh <name> <binary> <version> <outdir> [<expected-commit>]
#   <name>     one of the directories in schema-engine/npm/
#   <binary>   the schema-engine binary for that platform
#   <version>  npm version, e.g. 7.10.1-lossless.1
#   <outdir>   output package directory; must not exist or be empty
#   <expected-commit>  optional; when the binary can run on this host,
#              its --version must be "schema-engine-cli <expected-commit>"

set -euo pipefail

if [[ $# -lt 4 || $# -gt 5 ]]; then
    echo "usage: $0 <name> <binary> <version> <outdir> [<expected-commit>]" >&2
    exit 2
fi

NAME="$1"
BINARY="$2"
VERSION="$3"
OUTDIR="$4"
EXPECTED_COMMIT="${5:-}"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TEMPLATE="$REPO_ROOT/schema-engine/npm/$NAME/package.json"

fail() {
    echo "pack-schema-engine-package: $NAME: $1" >&2
    exit 1
}

[[ -f "$TEMPLATE" ]] || fail "no template schema-engine/npm/$NAME/package.json"
[[ -f "$BINARY" && -s "$BINARY" ]] || fail "binary $BINARY is missing or empty"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || fail "version '$VERSION' is not a semver version"
if [[ -n "$EXPECTED_COMMIT" && ! "$EXPECTED_COMMIT" =~ ^[0-9a-f]{40}$ ]]; then
    fail "expected commit '$EXPECTED_COMMIT' is not a full 40-character lowercase hex SHA"
fi
if [[ -e "$OUTDIR" && -n "$(ls -A "$OUTDIR")" ]]; then
    fail "output directory $OUTDIR is not empty"
fi

case "$NAME" in
    darwin-arm64) expected_file='Mach-O 64-bit executable arm64'; host='Darwin arm64' ;;
    linux-x64-openssl-3.0.x) expected_file='ELF 64-bit LSB .*x86-64'; host='Linux x86_64' ;;
    linux-arm64-openssl-3.0.x) expected_file='ELF 64-bit LSB .*ARM aarch64'; host='Linux aarch64' ;;
    *) fail "no binary format rule for this package" ;;
esac

file_description="$(file -b "$BINARY")"
[[ "$file_description" =~ $expected_file ]] || fail "binary is '$file_description', expected /$expected_file/"

version_check="skipped (host is $(uname -s) $(uname -m), binary needs $host)"
if [[ -n "$EXPECTED_COMMIT" && "$(uname -s) $(uname -m)" == "$host" ]]; then
    actual_version="$("$BINARY" --version)"
    [[ "$actual_version" == "schema-engine-cli $EXPECTED_COMMIT" ]] ||
        fail "binary --version is '$actual_version', expected 'schema-engine-cli $EXPECTED_COMMIT'"
    version_check="$actual_version"
elif [[ -z "$EXPECTED_COMMIT" ]]; then
    version_check="skipped (no expected commit given)"
fi

mkdir -p "$OUTDIR"
jq --arg version "$VERSION" '.version = $version' "$TEMPLATE" > "$OUTDIR/package.json"
cp "$BINARY" "$OUTDIR/schema-engine"
chmod 0755 "$OUTDIR/schema-engine"

echo "ok: $(jq -r '.name' "$OUTDIR/package.json")@$VERSION in $OUTDIR"
echo "  binary: $file_description"
echo "  version check: $version_check"
