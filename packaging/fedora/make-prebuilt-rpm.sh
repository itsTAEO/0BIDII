#!/usr/bin/env bash
# Build the single self-contained 0bidii RPM (works on any machine with rpmbuild).
# Output: ./0bidii-<version>-1.noarch.rpm
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
SPEC="$HERE/0bidii-prebuilt.spec"
VERSION="$(sed -n 's/^Version:[[:space:]]*//p' "$SPEC")"
TOP="$(mktemp -d)"
trap 'rm -rf "$TOP"' EXIT
mkdir -p "$TOP"/{SOURCES,BUILD,RPMS,SRPMS}
tar -C "$(dirname "$ROOT")" \
    --exclude='.venv' --exclude='__pycache__' --exclude='.pytest_cache' --exclude='.git' \
    --exclude='build-dir' --exclude='.flatpak-builder' --exclude='repo' --exclude='dist-rpm' \
    --exclude='*.rpm' --exclude='*.flatpak' \
    --transform "s,^$(basename "$ROOT"),0bidii-$VERSION," \
    -czf "$TOP/SOURCES/0bidii-$VERSION.tar.gz" "$(basename "$ROOT")"
rpmbuild --nodeps --define "_topdir $TOP" -bb "$SPEC"
cp "$TOP"/RPMS/noarch/0bidii-"$VERSION"-1.noarch.rpm "$ROOT/"
echo "Built: $ROOT/0bidii-$VERSION-1.noarch.rpm"
