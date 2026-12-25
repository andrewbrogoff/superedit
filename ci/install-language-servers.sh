#!/usr/bin/env bash
# Installs the six language servers that the tests talk to, each in a fixed version.
#
# Usage: ci/install-language-servers.sh FOLDER
# Run it in the repository. It needs rustup and npm. In CI it puts the servers on the PATH, elsewhere it prints what to add.
set -euo pipefail

case "$(uname -sm)" in
  "Linux x86_64") system=linux-x64 ;;
  "Linux aarch64") system=linux-arm64 ;;
  "Darwin x86_64") system=darwin-x64 ;;
  "Darwin arm64") system=darwin-arm64 ;;
  MINGW*x86_64) system=win32-x64 ;;
  *) echo "there are no fixed versions for $(uname -sm)" >&2; exit 1 ;;
esac

# System, program, address and SHA-256 sum. ZLS needs Zig, which comes from the Python package index because Zig asks
# automated downloads to stay away from its own site. The clangd project has no build for Linux on ARM, but LLVM does.
downloads() {
  cat <<'END'
linux-x64    ty      https://github.com/astral-sh/ty/releases/download/1.5.0/ty-x86_64-unknown-linux-gnu.tar.gz de0fbbcdecc1de7c6afc6f27719e342786113836ee1dc493c998b5a311e95e2e
linux-x64    ruff    https://github.com/astral-sh/ruff/releases/download/0.17.8/ruff-x86_64-unknown-linux-gnu.tar.gz eb8f0373b712c82e328f85665d1db98ca3442c7e3a7bf6ba64bc9cbaaf94d5d5
linux-x64    clangd  https://github.com/clangd/clangd/releases/download/23.1.0/clangd-linux-23.1.0.zip e53b1a96196095faedb7642cf64964f7fb9ad4a0c1f00dd2c172a3d9dcbafdfd
linux-x64    zls     https://builds.zigtools.org/zls-x86_64-linux-0.17.1.tar.xz ea33f60cf1dc01bffd8c3894ebbef1979268b4e3377851fa1beb5366d369c183
linux-x64    zig     https://files.pythonhosted.org/packages/59/e3/2a34676370a11c36b7cd04ffb2439c1089c0530cf4b01408c77cf7f8d9c3/ziglang-0.17.1-py3-none-manylinux_2_12_x86_64.manylinux2010_x86_64.musllinux_1_1_x86_64.whl ea6cc5d87b033cf0aedfbc8f9549a908cae6c50ac31f1698188fa48a74524b54
linux-x64    tsc     https://registry.npmjs.org/@typescript/typescript-linux-x64/-/typescript-linux-x64-7.1.2.tgz aebf2043dea481bfe914e5c5243c3cd988ab3b390a412340de0f96583938e866
linux-arm64  ty      https://github.com/astral-sh/ty/releases/download/1.5.0/ty-aarch64-unknown-linux-gnu.tar.gz c36bc9968dcc9dd8788bd220eef0b3d988e9e160cb4326ef43fb2796466eddd2
linux-arm64  ruff    https://github.com/astral-sh/ruff/releases/download/0.17.8/ruff-aarch64-unknown-linux-gnu.tar.gz 331d7d3e4a1c2f2faf54336f796c5b77f31befd57fab370b9eeec02b29c46e19
linux-arm64  clangd  https://github.com/llvm/llvm-project/releases/download/llvmorg-23.1.8/LLVM-23.1.8-Linux-ARM64.tar.zst 788ba56506544d98bb5a29e59ac1c80055d879faeb5b1c6c74c199a39ad68f38
linux-arm64  zls     https://builds.zigtools.org/zls-aarch64-linux-0.17.1.tar.xz b3db1b59665c43843dd903c8212c325e140892cb61c474b36745e41129ed5ccc
linux-arm64  zig     https://files.pythonhosted.org/packages/91/72/bb7c4f098ba3e535fa2ebefd9f26327ba63fb0672562959255cb5dd37aff/ziglang-0.17.1-py3-none-manylinux_2_17_aarch64.manylinux2014_aarch64.musllinux_1_1_aarch64.whl b7c5f02fccd40f89b999ee16a1f5ddced56e6182370f8affe494bcf8a28cf07e
linux-arm64  tsc     https://registry.npmjs.org/@typescript/typescript-linux-arm64/-/typescript-linux-arm64-7.1.2.tgz 4a04ab4ee5df406b2de7fa09e8c32bdb6992d759cb7d646e176e19bbd8f2d7ea
darwin-x64   ty      https://github.com/astral-sh/ty/releases/download/1.5.0/ty-x86_64-apple-darwin.tar.gz 64919a4531c11e0af258d966fd0f87cb8e9db60d708885be50be695f2dce80ca
darwin-x64   ruff    https://github.com/astral-sh/ruff/releases/download/0.17.8/ruff-x86_64-apple-darwin.tar.gz 5e195932481573e33ff329a081bf115d0f6aa551d81375810e6a23dcdedf6fb4
darwin-x64   clangd  https://github.com/clangd/clangd/releases/download/23.1.0/clangd-mac-23.1.0.zip 1082e6638223b785ca2daf0939f13afcd0bb95c84ee9a4bbaff4745365159253
darwin-x64   zls     https://builds.zigtools.org/zls-x86_64-macos-0.17.1.tar.xz 66e6112111b96595c99798560afae25850eaaa0a8537535446c568e6303940ff
darwin-x64   zig     https://files.pythonhosted.org/packages/17/f6/f4dfc8cf0e510980fda251a8edf99823b9446f5d7a2a6a24801e55e09c28/ziglang-0.17.1-py3-none-macosx_13_0_x86_64.whl 4e0b4b9c02b8d0d220e9948010f860b62ff11d96abb39762eca5fa2ef3f7bc97
darwin-x64   tsc     https://registry.npmjs.org/@typescript/typescript-darwin-x64/-/typescript-darwin-x64-7.1.2.tgz d1765962e9176fda231636bcf6e7b42ac0db538dcf52f01c93786a6cd27a1c60
darwin-arm64 ty      https://github.com/astral-sh/ty/releases/download/1.5.0/ty-aarch64-apple-darwin.tar.gz 96d7d389ffea673a1e5e2c4123a47eb59ea5726af0ffa120f9f7e3925afc2d0b
darwin-arm64 ruff    https://github.com/astral-sh/ruff/releases/download/0.17.8/ruff-aarch64-apple-darwin.tar.gz 4a03725c823daa642e533db3a50b8d76b11149626ec39b0bcc1ad4b356704f5b
darwin-arm64 clangd  https://github.com/clangd/clangd/releases/download/23.1.0/clangd-mac-23.1.0.zip 1082e6638223b785ca2daf0939f13afcd0bb95c84ee9a4bbaff4745365159253
darwin-arm64 zls     https://builds.zigtools.org/zls-aarch64-macos-0.17.1.tar.xz 0ffc17bb6192f510f44d0b3a9422928fce3845cf9160f9a4030bf1ddcc8fb459
darwin-arm64 zig     https://files.pythonhosted.org/packages/ea/e1/4a9a97324fcf2d292c14a2e0121ea0df86c01d0c307ea24fa35aebaccd15/ziglang-0.17.1-py3-none-macosx_13_0_arm64.whl 09953b6af7f64168b915180a42774f520f92d86ef6331b28e33915c7e1f0bb23
darwin-arm64 tsc     https://registry.npmjs.org/@typescript/typescript-darwin-arm64/-/typescript-darwin-arm64-7.1.2.tgz 2b7fe05be9042551561fe37c9e5e9056d2dd44682593e236246a99c45698e673
win32-x64    ty      https://github.com/astral-sh/ty/releases/download/1.5.0/ty-x86_64-pc-windows-msvc.zip 6178f2e7631fff8021a6cdcb89a0720ea5139c73a90c765988e75d6fbba5da41
win32-x64    ruff    https://github.com/astral-sh/ruff/releases/download/0.17.8/ruff-x86_64-pc-windows-msvc.zip ed862f3aa59beac013c20006dc283b2b8db9ffe2eae04d2fbe36e2ada9c2bed0
win32-x64    clangd  https://github.com/clangd/clangd/releases/download/23.1.0/clangd-windows-23.1.0.zip 23412a240756a162e7b98a282f36aa2a23a88db5ce16a0cbc4fef7253768c810
win32-x64    zls     https://builds.zigtools.org/zls-x86_64-windows-0.17.1.zip 4944ca5a49d77f9728ed3e30eb052e91e102daab4f70c8a2399e12fabe86533f
win32-x64    zig     https://files.pythonhosted.org/packages/c8/6c/2013114fa780f0cf490cdc98bdd5bf7dce706a5dbd86e50ec4132cf7d4b1/ziglang-0.17.1-py3-none-win_amd64.whl 69c3dfc3aff6a297ec4017aa904782c0e450eb988982d7f675d83edce27526fb
win32-x64    tsc     https://registry.npmjs.org/@typescript/typescript-win32-x64/-/typescript-win32-x64-7.1.2.tgz 8b337c0f12bdd65c6377bee8a9457e0f9ad5684d738601af0557de550f4b6b66
all          tsc     https://registry.npmjs.org/typescript/-/typescript-7.1.2.tgz 872601793d27fede54afa4842ee90c697f2c7406e08481a67b78ed0e8474a79a
END
}

# rustup checks its own downloads. This version belongs to the compiler that rust-toolchain.toml names.
rustup component add rust-analyzer rust-src

mkdir -p "$1"
cd "$1"

add_to_path() {
  # Windows programs need the Windows form of a path, which only the bash of Git for Windows can give.
  (cd "$1" && (pwd -W 2>/dev/null || pwd)) >> "${GITHUB_PATH:-/dev/stdout}"
}

while read -r for_system program address sum; do
  [[ $for_system == "$system" || $for_system == all ]] || continue
  archive=${address##*/}
  curl --fail --silent --show-error --location --retry 3 --connect-timeout 20 --speed-limit 1000 --speed-time 30 --output "$archive" "$address"
  if [[ $(sha256sum "$archive") != "$sum "* ]]; then
    echo "$archive is not the file we expected" >&2
    exit 1
  fi
  mkdir -p "$program"
  case $archive in
    *.tgz) continue ;;
    # GitHub's Windows machines have no unzip. Elsewhere Python is no replacement, as it forgets which files are programs.
    *.zip | *.whl) if [[ $system == win32-x64 ]]; then python -m zipfile -e "$archive" "$program"; else unzip -q -o "$archive" -d "$program"; fi ;;
    # All of LLVM would fill the disk. It is packed with a window that zstd accepts only when asked.
    LLVM-*) zstd -dc --long=30 "$archive" | tar -x -C "$program" --wildcards '*/bin/clangd' '*/lib/clang/*' ;;
    *) tar -xf "$archive" -C "$program" ;;
  esac
  rm "$archive"
  add_to_path "$(dirname "$(find "$program" -type f \( -name "$program" -o -name "$program.exe" \) | head -n 1)")"
done < <(downloads)

# npm installs what we downloaded, so that `tsc` starts the way it does for users.
npm install --global --prefix "$PWD/tsc" --ignore-scripts --omit=optional --no-audit --no-fund ./typescript-*.tgz
if [[ $system == win32-x64 ]]; then add_to_path tsc; else add_to_path tsc/bin; fi
