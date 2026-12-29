#!/usr/bin/env bash
# Puts a finished program into an app, and the app into a disk image. The release workflow runs it, on a Mac.
# Usage: packaging/macos.sh PROGRAM LICENCES.txt FOLDER
set -euo pipefail
program=$1 licences=$2 folder=$3
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

app=$work/image/superedit.app/Contents
mkdir -p "$app/MacOS" "$app/Resources" "$folder"
cp "$program" "$app/MacOS/superedit"
cp "$here/icon.icns" "$here/../LICENSE" "$here/../crates/ui/fonts/OFL.txt" "$here/../crates/ui/LICENSE-APACHE" "$licences" "$app/Resources"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../Cargo.toml")
sed "s/VERSION/$version/" "$here/Info.plist" > "$app/Info.plist"
plutil -lint "$app/Info.plist"
# Without a certificate from Apple. An ARM Mac starts no program that has no signature at all.
codesign --force --sign - "$work/image/superedit.app"
codesign --verify --strict "$work/image/superedit.app"
ln -s /Applications "$work/image/Applications"
hdiutil create -volname superedit -srcfolder "$work/image" -format UDZO "$folder/superedit-macos.dmg"
