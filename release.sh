#!/bin/sh
# Builds the Windows and Linux programs and publishes them as a GitHub release, which is where installed copies look for updates.
# Needs cargo-zigbuild, the x86_64-pc-windows-gnu target, the ALSA headers and a signed-in `gh`. Change the version in Cargo.toml and commit first.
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
# glibc 2.35 is older than SteamOS and Ubuntu 22.04 have. The flag is for this computer's ALSA library, which may be newer; it is not shipped.
RUSTFLAGS="$RUSTFLAGS -Clink-arg=-Wl,--allow-shlib-undefined" PKG_CONFIG_ALLOW_CROSS=1 GITHUB_REPOSITORY=$repo cargo zigbuild --release --locked --target x86_64-unknown-linux-gnu.2.35
linux=target/x86_64-unknown-linux-gnu/release/chrysalis
for f in "$exe" "$linux"; do ! grep -qaF "$HOME" "$f" || { echo "$f contains your home folder path"; exit 1; }; done
mkdir -p dist
cp "$exe" dist/ChrysalisSetup.exe
cp "$linux" dist/ChrysalisSetup
tgz=ChrysalisSetup-linux-x86_64.tar.gz
tar -C dist --owner=0 --group=0 --mode=755 -czf "dist/$tgz" ChrysalisSetup
# The updater refuses a release without these files.
(cd dist && for f in ChrysalisSetup.exe "$tgz"; do sha256sum "$f" > "$f.sha256"; done)
gh release create "v$version" dist/ChrysalisSetup.exe dist/ChrysalisSetup.exe.sha256 "dist/$tgz" "dist/$tgz.sha256" --target "$(git rev-parse HEAD)" --title "Chrysalis $version" --generate-notes
