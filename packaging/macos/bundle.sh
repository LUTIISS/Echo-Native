#!/bin/zsh
# Builds dist/Echo.app, and dist/Echo-macOS.zip to pass on. ffmpeg and whisper-cli travel inside.
#
# macOS remembers permissions by signature. An ad-hoc signature changes with every build, so macOS asks again each
# time. A certificate of your own, even a self-made one, keeps the permissions: create it once in Keychain Access
# (Certificate Assistant, Create a Certificate, type "Code Signing") under the name in ECHO_SIGN_IDENTITY.
set -euo pipefail
cd "${0:A:h}/../.."

identity="${ECHO_SIGN_IDENTITY:-Echo Local Signing}"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app="dist/Echo.app"

cargo build --release -p echo
target="${CARGO_TARGET_DIR:-target}"

rm -rf "dist/Echo.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/models" "$app/Contents/Helpers"
cp "$target/release/echo" "$app/Contents/MacOS/echo"
sed "s/VERSION/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
cp assets/icon.icns "$app/Contents/Resources/icon.icns"
cp assets/models/ggml-silero-v5.1.2.bin "$app/Contents/Resources/models/"
cp THIRD-PARTY.md LICENSE "$app/Contents/Resources/"
./packaging/tools.sh macos "$app/Contents/Helpers"
for language in en ru de fr; do mkdir -p "$app/Contents/Resources/$language.lproj"; done
cat > "$app/Contents/Resources/en.lproj/InfoPlist.strings" <<'STRINGS'
"NSAudioCaptureUsageDescription" = "Echo records the sound of a call to turn it into text on this computer.";
"NSMicrophoneUsageDescription" = "Echo records your voice during a call as a separate track.";
STRINGS

if ! security find-identity -v -p codesigning | grep -qF "\"$identity\""; then
    echo "No certificate named \"$identity\": signing ad hoc. macOS will ask for permissions after every build."
    identity="-"
fi
for helper in "$app"/Contents/Helpers/*; do codesign --force --sign "$identity" "$helper"; done
codesign --force --sign "$identity" --identifier com.echo.native "$app"
codesign --verify --strict --deep "$app"
ditto -c -k --keepParent "$app" dist/Echo-macOS.zip
du -sh "$app" dist/Echo-macOS.zip
