#!/usr/bin/env bash
# Build and install the 0BIDII Flatpak for your user, plus a shareable .flatpak file.
#   ./packaging/flatpak/build.sh
set -euo pipefail

APP_ID=io.github.zerobidii.ZeroBIDII
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
cd "$ROOT"

need() { command -v "$1" >/dev/null 2>&1 || { echo "Missing '$1'. Install it first, e.g.: $2"; exit 1; }; }
need flatpak "sudo apt install flatpak   |   sudo dnf install flatpak   |   sudo pacman -S flatpak"
need flatpak-builder "sudo apt install flatpak-builder   |   sudo dnf install flatpak-builder   |   sudo pacman -S flatpak-builder"
need cargo "install Rust from https://rustup.rs (only used here to vendor the crates)"

# The sandboxed build has no network: hand it every crate up front.
cargo vendor --locked --versioned-dirs vendor > vendor-config.toml

flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo

flatpak-builder --user --install --force-clean \
  --install-deps-from=flathub \
  --repo=repo \
  build-dir "packaging/flatpak/$APP_ID.yml"

flatpak build-bundle repo 0bidii.flatpak "$APP_ID" --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo

echo
echo "Installed. Try it:   flatpak run $APP_ID dash --mock"
echo "Shareable bundle:    $ROOT/0bidii.flatpak"
