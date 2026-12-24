#!/bin/sh
# Builds the Windows exe and publishes it as a GitHub release, which is where installed copies look for updates.
# Needs cargo-zigbuild, the x86_64-pc-windows-gnu target and a signed-in `gh`. Change the version in Cargo.toml and commit first.
set -eu
cd "$(dirname "$0")"
repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[ -z "$(git status --porcelain)" ] || { echo "Commit your changes first"; exit 1; }
[ "$(git rev-parse HEAD)" = "$(git ls-remote origin refs/heads/main | cut -f1)" ] || { echo "Push main first"; exit 1; }
cargo test --lib --locked
# Error messages contain source paths; this keeps the builder's user name out of a public file.
export RUSTFLAGS="--remap-path-prefix=$HOME=/build"
GITHUB_REPOSITORY=$repo cargo zigbuild --release --locked --target x86_64-pc-windows-gnu
exe=target/x86_64-pc-windows-gnu/release/chrysalis.exe
! grep -qaF "$HOME" "$exe" || { echo "The exe contains your home folder path"; exit 1; }
mkdir -p dist
cp "$exe" dist/ChrysalisSetup.exe
# The updater refuses a release without this file.
(cd dist && sha256sum ChrysalisSetup.exe > ChrysalisSetup.exe.sha256)
gh release create "v$version" dist/ChrysalisSetup.exe dist/ChrysalisSetup.exe.sha256 --target "$(git rev-parse HEAD)" --title "Chrysalis $version" --generate-notes
