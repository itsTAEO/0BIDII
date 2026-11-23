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
STAGE="$(mktemp -d)"
trap 'rm -rf "$TOP" "$STAGE"' EXIT

need=()
for tool in rpmbuild:rpm-build cargo:cargo rustc:rust gcc:gcc desktop-file-validate:desktop-file-utils appstream-util:libappstream-glib; do
  command -v "${tool%%:*}" >/dev/null || need+=("${tool#*:}")
done
if [ ${#need[@]} -gt 0 ]; then
  echo "Installing build tools (needs sudo): ${need[*]}"
  sudo dnf install -y "${need[@]}"
fi

mkdir -p "$TOP"/{SOURCES,SPECS,BUILD,RPMS,SRPMS}

# Source tarball: the repo (no build leftovers) plus every Rust crate, so rpmbuild runs offline
SRC="$STAGE/0bidii-$VERSION"
mkdir -p "$SRC"
tar -C "$ROOT" \
    --exclude='./target' --exclude='./vendor' --exclude='./.git' --exclude='./dist' --exclude='./dist-rpm' \
    --exclude='./build-dir' --exclude='./.flatpak-builder' --exclude='./repo' --exclude='*.flatpak' --exclude='*.rpm' \
    -cf - . | tar -C "$SRC" -xf -
(cd "$SRC" && cargo vendor --locked --versioned-dirs vendor > vendor-config.toml)
tar -C "$STAGE" -czf "$TOP/SOURCES/0bidii-$VERSION.tar.gz" "0bidii-$VERSION"

rpmbuild --define "_topdir $TOP" -ba "$SPEC"

mkdir -p "$ROOT/dist-rpm"
cp "$TOP"/RPMS/*/*.rpm "$TOP"/SRPMS/*.src.rpm "$ROOT/dist-rpm/"
echo
ls -1 "$ROOT"/dist-rpm/
RPM=$(ls "$ROOT"/dist-rpm/0bidii-"$VERSION"-*.rpm | grep -v '\.src\.rpm$' | head -1)

if [ "${1:-}" = "--install" ]; then
  sudo dnf install -y "$RPM"
  echo
  echo "Installed. Open 0BIDII from your app grid, or run:  0bidii gauge"
else
  echo
  echo "Install it with:  sudo dnf install $RPM"
fi
