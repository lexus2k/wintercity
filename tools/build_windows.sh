#!/bin/sh
# Build a native Windows version from Linux or WSL, without administrator
# rights. The compiler is downloaded to tools/cache once; set LLVM_MINGW to
# use one that is already there.
set -e
cd "$(dirname "$0")/.."
V=20261215; T=x86_64-pc-windows-gnullvm; M=${LLVM_MINGW:-$PWD/tools/cache/llvm-mingw}
if [ ! -x "$M/bin/x86_64-w64-mingw32-clang" ]; then
  mkdir -p "$M"
  curl -fL "https://github.com/mstorsjo/llvm-mingw/releases/download/$V/llvm-mingw-$V-ucrt-ubuntu-22.04-x86_64.tar.xz" | tar xJ -C "$M" --strip-components=1
fi
rustup target list --installed | grep -q $T || rustup target add $T
PATH="$M/bin:$PATH" CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang \
  RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --target $T
mkdir -p dist
"$M/bin/llvm-strip" target/$T/release/winter-city.exe -o dist/winter-city.exe
echo "Ready: dist/winter-city.exe"
