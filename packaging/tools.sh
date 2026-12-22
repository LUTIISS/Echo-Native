#!/bin/bash
# Prepares the programs that travel inside a build: whisper-cli and ffmpeg.
#
#   packaging/tools.sh macos|windows <folder>
#
# whisper-cli is built from a pinned commit. Older releases mix up the times of phrases when silence is cut out, and
# a call would come out in the wrong order. ffmpeg is downloaded and checked against its checksum.
#
# On Windows this needs Git Bash, Visual Studio with C++ and, for the graphics card, the Vulkan SDK.
set -euo pipefail
shopt -s inherit_errexit 2> /dev/null || true # the bash of macOS is too old for it

system="$1"
mkdir -p "$2"
target="$(cd "$2" && pwd)"
cd "$(dirname "$0")/.."
cache="$PWD/packaging/cache"

whisper_version="v1.9.6"
whisper_commit="96ec4d9823e9d0211944172da35f9f29134af990"
spirv_headers_commit="3f17b2af6784bfa2c5aa5dbb8e0e74a607dd8b3b" # vulkan-sdk-1.4.304.1
ffmpeg="https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1"

checkout() { # <folder> <repository> <commit>
    if [ ! -d "$1/.git" ]; then git init -q "$1"; fi
    git -C "$1" fetch -q --depth 1 "$2" "$3"
    git -C "$1" checkout -q --force FETCH_HEAD
}

build_whisper() { # prints the folder with the finished program
    local built="$cache/whisper-$whisper_version-$system"
    if [ ! -d "$built" ]; then
        local work="${CARGO_TARGET_DIR:-$PWD/target}/whisper-$whisper_version"
        # CMake on Windows does not know the paths of Git Bash.
        if [ "$system" = windows ]; then work=$(cygpath -m "$work"); fi
        checkout "$work" https://github.com/ggml-org/whisper.cpp "$whisper_commit"

        local options=(-DCMAKE_BUILD_TYPE=Release -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF -DBUILD_SHARED_LIBS=OFF)
        options+=(-DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_SERVER=OFF)
        if [ "$system" = macos ]; then
            options+=(-DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=14.4)
            options+=(-DGGML_METAL=ON -DGGML_METAL_EMBED_LIBRARY=ON)
        else
            options+=(-A x64 -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded)
            if [ -n "${VULKAN_SDK:-}" ]; then
                # The build asks CMake for these headers, and the SDK does not offer them that way.
                local headers="$work-spirv-headers"
                checkout "$headers" https://github.com/KhronosGroup/SPIRV-Headers "$spirv_headers_commit"
                cmake -S "$headers" -B "$headers/build" -DCMAKE_INSTALL_PREFIX="$headers/installed" >&2
                cmake --install "$headers/build" >&2
                options+=(-DGGML_VULKAN=ON "-DSPIRV-Headers_DIR=$headers/installed/share/cmake/SPIRV-Headers")
            fi
        fi
        cmake -S "$work" -B "$work/build" "${options[@]}" >&2
        cmake --build "$work/build" --config Release --target whisper-cli --parallel >&2
        mkdir -p "$built.new"
        find "$work/build/bin" -type f \( -name 'whisper-cli' -o -name 'whisper-cli.exe' \) -exec cp {} "$built.new/" \;
        mv "$built.new" "$built"
    fi
    echo "$built"
}

checksum() {
    if command -v sha256sum > /dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

fetch() { # <url> <sha256>: prints the path of the verified file
    local file="$cache/$(basename "$1")"
    [ -f "$file" ] || curl -fsSL --retry 3 -o "$file" "$1"
    if [ "$(checksum "$file")" != "$2" ]; then
        rm -f "$file"
        echo "wrong checksum: $1" >&2
        exit 1
    fi
    echo "$file"
}

mkdir -p "$cache"
built=$(build_whisper)
cp "$built"/* "$target/"
case "$system" in
macos)
    archive=$(fetch "$ffmpeg/ffmpeg-darwin-arm64.gz" 8923876afa8db5585022d7860ec7e589af192f441c56793971276d450ed3bbfa)
    gzip -dc "$archive" > "$target/ffmpeg"
    chmod +x "$target/ffmpeg" "$target/whisper-cli"
    ;;
windows)
    archive=$(fetch "$ffmpeg/ffmpeg-win32-x64.gz" 8883a3dffbd0a16cf4ef95206ea05283f78908dbfb118f73c83f4951dcc06d77)
    gzip -dc "$archive" > "$target/ffmpeg.exe"
    ;;
esac
