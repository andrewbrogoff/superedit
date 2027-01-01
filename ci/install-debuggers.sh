#!/usr/bin/env bash
# Installs the debuggers that the tests of the `dap` crate need, the compilers of the programs they debug, and pytest.
#
# Usage: ci/install-debuggers.sh FOLDER
#
# It works on GitHub's Ubuntu, macOS and Windows machines, which already have Python, Node and Rust. Every version is fixed,
# and every download must have the known SHA-256 sum. Only macOS uses the lldb-dap and clang that come with its Xcode.
# The later steps of a CI job find the tools by themselves. Elsewhere, set the paths and the variable that this prints.
set -euo pipefail

mkdir -p "$1"
cd "$1"

system="$(uname -s)-$(uname -m)"
zig=https://ziglang.org/download/0.17.1/zig
llvm=https://github.com/llvm/llvm-project/releases/download
js_debug=https://github.com/microsoft/vscode-js-debug/releases/download/v1.151.0/js-debug-dap-v1.151.0.tar.gz

# download URL SUM FILE
download() {
  curl --fail --silent --show-error --location --retry 3 --connect-timeout 20 --speed-limit 1000 --speed-time 30 --output "$3" "$1"
  if [[ $(sha256sum "$3") != "$2 "* ]]; then
    echo "$3 is not the file we expected" >&2
    exit 1
  fi
}

# Makes the programs of a folder available to later steps.
add_path() {
  if [[ $system == MINGW* ]]; then cygpath -w "$PWD/$1"; else echo "$PWD/$1"; fi >> "${GITHUB_PATH:-/dev/stdout}"
}

install_zig() {
  download "$zig-$1-0.17.1.$2" "$3" "zig.$2"
  if [[ $2 == zip ]]; then python -m zipfile -e zig.zip .; else tar -xf "zig.$2"; fi
  add_path "zig-$1-0.17.1"
}

# lldb needs the Python version it was built with. The archive is huge unpacked, so only take what the tests use.
install_llvm_on_linux() {
  sudo apt-get update
  sudo apt-get install -y libncurses6 libpython3.14 zstd
  download "$llvm/llvmorg-23.1.8/LLVM-23.1.8-Linux-$1.tar.zst" "$2" llvm.tar.zst
  mkdir llvm
  zstd --decompress --stdout --long=31 llvm.tar.zst | tar -x -C llvm --strip-components=1 --wildcards \
    '*/bin/clang' '*/bin/clang++' '*/bin/clang-23' '*/bin/lldb-dap' '*/bin/lldb-server' '*/lib/liblldb.so*' '*/lib/clang/*'
  rm llvm.tar.zst
  add_path llvm/bin
}

case $system in
  Linux-x86_64)
    install_zig x86_64-linux tar.xz 3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a
    install_llvm_on_linux X64 d14d3b1a4aa77813d489e79ea27c9dd8f9d560f6be416ece307dffaf8e3a4c0b
    ;;
  Linux-aarch64)
    install_zig aarch64-linux tar.xz a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795
    install_llvm_on_linux ARM64 788ba56506544d98bb5a29e59ac1c80055d879faeb5b1c6c74c199a39ad68f38
    ;;
  Darwin-*)
    if [[ $system == *arm64 ]]
    then install_zig aarch64-macos tar.xz 75f1bc7a1e9852f17ec9a0c1895f767c4ec56d46bc8a834920eece1d0359dd8d
    else install_zig x86_64-macos tar.xz 9af07b20319fbd0c92ee46ad23e81d6a782b1aaea2cfb8dcbff35f1d2c7ddbb7
    fi
    sudo DevToolsSecurity -enable # or macOS asks for a password when a debugger starts
    mkdir xcode
    printf '#!/bin/sh\nexec "%s" "$@"\n' "$(xcrun --find lldb-dap)" > xcode/lldb-dap
    chmod +x xcode/lldb-dap
    add_path xcode
    ;;
  MINGW*)
    install_zig x86_64-windows zip b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e
    # LLVM made no 23.1.8 for Windows on Intel. Its installer is the only Windows download with lldb-dap in it.
    download "$llvm/llvmorg-23.1.7/LLVM-23.1.7-win64.msi" \
      cd0b22824b56c238f1049d87d62e849469b1cc8e8101b594e1d96d66d12ddbac llvm.msi
    # Unpack it without installing. Git Bash would take the options for paths and change them.
    MSYS_NO_PATHCONV=1 msiexec /a llvm.msi /qn "TARGETDIR=$(cygpath -w "$PWD/llvm")"
    add_path "$(dirname "$(find llvm -name lldb-dap.exe)")"
    ;;
  *)
    echo "no debuggers known for $system" >&2
    exit 1
    ;;
esac

mkdir js-debug
download "$js_debug" e106f4b93e28240a6d02587709c9b243b866f0fa4a2db3fc44d6e7f69bef27d4 js-debug.tar.gz
tar -xf js-debug.tar.gz -C js-debug --strip-components=1
script="$PWD/js-debug/src/dapDebugServer.js"
if [[ $system == MINGW* ]]; then script="$(cygpath -w "$script")"; fi
echo "SUPEREDIT_JS_DEBUG=$script" >> "${GITHUB_ENV:-/dev/stdout}"

# These packages work on every system. The first is a debugger, and the others are pytest, whose results the tests of `backend` read.
if [[ $system == MINGW* ]]; then programs=python/Scripts; base=python; else programs=python/bin; base=python3; fi
"$base" -m venv python
cat > packages.txt << 'END'
debugpy==1.8.23 --hash=sha256:3de923cdca73124a59f380cef34fbfd7c04d1b9640128247551959f85a9c9813
pytest==9.2.0 --hash=sha256:07acdcf88ec174f907dc01af70bf52d49b014bbab03faeeade31c96b18c2e588
pytest-cov==7.1.0 --hash=sha256:a0461110b7865f9a271aa1b51e516c9a95de9d696734a2f71e3e78f46e1d4678
pytest-forked==1.7.5 --hash=sha256:e9f3475fa0a42927f5e370d721de9c2d785616a06a4c506712d6cb8055e37c84
pytest-timeout==2.4.0 --hash=sha256:c42667e5cdadb151aeb5b26d114aff6bdf5a907f176a007a30b940d3d865b5c2
pytest-xdist==3.9.0 --hash=sha256:e382b84c0dbd00d6183b03ca2e10a1f39778e0fadc9f36a50096417bbb577186
pytest-rerunfailures==16.7 --hash=sha256:edf1886209c2b7dafe35b5bf1708d6ec40ccf6c6b357f0f02807efcec0204c99
colorama==0.4.6 --hash=sha256:4f1d9991f5acc0ca119f9d443620b77f9d6b33703e51011c16baf57afb285fc6
coverage==7.18.0 --hash=sha256:b4f867fe47373534b6caed43cbe3882a0f14766aa272e448a1cfc78595538185
execnet==2.1.2 --hash=sha256:67fba928dd5a544b783f6056f449e5e3931a5c378b128bc18501f7ea79e296ec
iniconfig==2.3.1 --hash=sha256:9121e2c1fdb355232495be3194c8dfe87ccc2d5dee45947b78e68f499790d7a7
packaging==26.4 --hash=sha256:81383611a09c1bc0b08b76e0fd5829d7c6824c65b27a6aee339da133f4233ea2
pluggy==1.7.0 --hash=sha256:7dd7b0d8832ba3cb632c306926ded123429211b83641b35dc5c41ad2d34f9bec
pygments==2.21.1 --hash=sha256:25abec17e464ad42ce80606a0f2f9d9097c59868e168ec41f28620c1d74f15e6
END
"$programs/python" -m pip install --require-hashes --requirement packages.txt
add_path "$programs"
