#!/usr/bin/env bash
# Build the 0bidii RPM on Fedora and leave it in ./dist-rpm/
#   ./packaging/fedora/build-rpm.sh            build only
#   ./packaging/fedora/build-rpm.sh --install  build, then install with dnf
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
SPEC="$HERE/0bidii.spec"
VERSION="$(sed -n 's/^Version:[[:space:]]*//p' "$SPEC")"
TOP="$(mktemp -d)"
trap 'rm -rf "$TOP"' EXIT

if ! command -v rpmbuild >/dev/null; then
  echo "Installing build tools (needs sudo)..."
  sudo dnf install -y rpm-build pyproject-rpm-macros python3-devel desktop-file-utils libappstream-glib
fi

mkdir -p "$TOP"/{SOURCES,SPECS,BUILD,RPMS,SRPMS}

# Source tarball (skips build leftovers and virtualenvs)
tar -C "$(dirname "$ROOT")" \
    --exclude='.venv' --exclude='__pycache__' --exclude='.pytest_cache' \
    --exclude='build-dir' --exclude='.flatpak-builder' --exclude='repo' \
    --exclude='dist-rpm' --exclude='*.flatpak' --exclude='*.rpm' --exclude='.git' \
    --transform "s,^$(basename "$ROOT"),0bidii-$VERSION," \
    -czf "$TOP/SOURCES/0bidii-$VERSION.tar.gz" "$(basename "$ROOT")"

# Install the build dependencies the spec generates from pyproject.toml
rpmbuild --define "_topdir $TOP" -br "$SPEC" >/dev/null 2>&1 || true
BUILDREQS=$(ls "$TOP"/SRPMS/*.buildreqs.nosrc.rpm 2>/dev/null | head -1 || true)
if [ -n "$BUILDREQS" ]; then
  sudo dnf builddep -y "$BUILDREQS"
else
  sudo dnf builddep -y "$SPEC"
fi

rpmbuild --define "_topdir $TOP" -ba "$SPEC"

mkdir -p "$ROOT/dist-rpm"
cp "$TOP"/RPMS/noarch/*.rpm "$TOP"/SRPMS/*.src.rpm "$ROOT/dist-rpm/" 2>/dev/null || true
rm -f "$ROOT"/dist-rpm/*.buildreqs.nosrc.rpm
echo
ls -1 "$ROOT"/dist-rpm/
RPM=$(ls "$ROOT"/dist-rpm/0bidii-"$VERSION"-*.noarch.rpm | head -1)

if [ "${1:-}" = "--install" ]; then
  sudo dnf install -y "$RPM"
  echo
  echo "Installed. Open 0BIDII from your app grid, or run:  0bidii gauge"
else
  echo
  echo "Install it with:  sudo dnf install $RPM"
fi
