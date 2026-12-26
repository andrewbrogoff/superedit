#!/usr/bin/env bash
# Puts a finished program into an AppImage and a Flatpak. The release workflow runs it.
# Usage: packaging/linux.sh PROGRAM LICENCES.txt FOLDER
# It runs on Debian and Ubuntu, and needs desktop-file-utils, patchelf, and flatpak with org.freedesktop.Platform//26.08. It
# downloads what makes an AppImage.
set -euo pipefail
program=$1 licences=$2 folder=$3
id=io.github.andrewbrogoff.superedit
here=$(cd "$(dirname "$0")" && pwd)
architecture=$(uname -m)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fetch() { # NAME CHECKSUM ADDRESS
  curl -fsSL --retry 3 -o "$work/$1" "$3"
  echo "$2  $work/$1" | sha256sum --check --quiet
  chmod +x "$work/$1"
}
case $architecture in
  x86_64)
    tool=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
    runtime=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
  aarch64)
    tool=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158
    runtime=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
esac
projects=https://github.com/AppImage
fetch tool "$tool" "$projects/appimagetool/releases/download/1.9.1/appimagetool-$architecture.AppImage"
fetch runtime "$runtime" "$projects/type2-runtime/releases/download/20251108/runtime-$architecture"

# Both packages hold the same files.
tree=$work/tree
install -D "$program" "$tree/bin/superedit"
install -Dm644 "$here/$id.desktop" "$tree/share/applications/$id.desktop"
install -Dm644 "$here/../assets/icon.svg" "$tree/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 -t "$tree/share/licenses/superedit" "$here/../LICENSE" "$here/../crates/ui/fonts/OFL.txt" "$here/../crates/ui/LICENSE-APACHE" "$licences"
# A fresh Ubuntu lacks the first two libraries, so they come along. The third is on every desktop, but the first crashes with any other
# version of it than its own.
libraries=$tree/lib/superedit
mkdir -p "$folder" "$libraries"
for library in libxkbcommon-x11.so.0 libxcb-xkb.so.1 libxkbcommon.so.0; do
  file=$(ldd "$program" | awk -v name="$library" '$1 == name { print $3 }')
  cp -L "$file" "$libraries/$library"
  package=$(dpkg-query --search "*/$library" | sed 's/:.*//')
  cp "/usr/share/doc/$package/copyright" "$tree/share/licenses/superedit/$package.txt"
done
# The first library looks for the others in the same place, which only the older kind of path allows.
patchelf --force-rpath --set-rpath '$ORIGIN/../lib/superedit' "$tree/bin/superedit"

mkdir "$work/AppDir"
cp -r "$tree" "$work/AppDir/usr"
install -m644 -t "$work/AppDir/usr/share/licenses/superedit" "$here/appimage-runtime.txt"
# These are for us alone. With `ARGV0`, zsh would tell every program in our terminal that it is called superedit, and `cargo` fails then.
install /dev/stdin "$work/AppDir/AppRun" <<'END'
#!/bin/sh
program=$APPDIR/usr/bin/superedit
unset APPDIR APPIMAGE ARGV0 OWD
exec "$program" "$@"
END
ln -s "usr/share/applications/$id.desktop" "usr/share/icons/hicolor/scalable/apps/$id.svg" "$work/AppDir"
# The tool is an AppImage too. Unpacked, it needs no FUSE.
ARCH=$architecture APPIMAGE_EXTRACT_AND_RUN=1 "$work/tool" --no-appstream --runtime-file "$work/runtime" \
  "$work/AppDir" "$folder/superedit-$architecture.AppImage"

# The program is built already, so the large Sdk is not needed. Flatpak wants a name in its place.
flatpak build-init "$work/flatpak" "$id" org.freedesktop.Platform org.freedesktop.Platform 26.08
cp -r "$tree/." "$work/flatpak/files"
install "$here/flatpak-start" "$work/flatpak/files/bin/superedit-start"
desktop-file-edit --set-key=Exec --set-value="superedit-start %f" "$work/flatpak/files/share/applications/$id.desktop"
# With the files of the computer in view, it starts in the folder where the user is. `host` lacks the other two.
flatpak build-finish "$work/flatpak" --command=superedit-start --filesystem=host --filesystem=/tmp --filesystem=/var \
  --talk-name=org.freedesktop.Flatpak
flatpak build-export "$work/repository" "$work/flatpak"
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
  "$work/repository" "$folder/superedit-$architecture.flatpak" "$id"
