#!/bin/zsh
# Builds dist/Echo.app, and dist/Echo-macOS.zip to pass on. ffmpeg and whisper-cli travel inside.
#
# macOS remembers permissions by signature. An ad-hoc signature is new in every build, so macOS would ask again after
# every update. A certificate of our own keeps them, even though Apple does not know it. It lives outside the
# repository, in $ECHO_SIGNING: `echo.p12`, and its password in the file `password`. Whoever has it can make an app
# that inherits Echo's permissions, so it stays private.
set -euo pipefail
cd "${0:A:h}/../.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
signing="${ECHO_SIGNING:-$HOME/.config/echo-signing}"
app="dist/Echo.app"

cargo build --release -p echo
target="${CARGO_TARGET_DIR:-target}"

rm -rf dist/Echo.app dist/Echo-macOS.zip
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
"NSDocumentsFolderUsageDescription" = "The Documents folder holds Echo's library: recordings and transcripts.";
STRINGS

sign=(codesign --force --sign -)
if [ -f "$signing/echo.p12" ]; then
    # A keychain for the next few seconds only, so that nothing has to be unlocked or trusted by hand.
    keychain="$(mktemp -d)/echo.keychain-db"
    secret=$(uuidgen)
    security create-keychain -p "$secret" "$keychain"
    trap 'security delete-keychain "$keychain"' EXIT
    security unlock-keychain -p "$secret" "$keychain"
    security import "$signing/echo.p12" -k "$keychain" -P "$(cat "$signing/password")" -T /usr/bin/codesign > /dev/null
    security set-key-partition-list -S apple-tool:,apple: -s -k "$secret" "$keychain" > /dev/null
    identity=$(security find-identity -p codesigning "$keychain" | awk '/Echo Local Signing/ { print $2; exit }')
    sign=(codesign --force --keychain "$keychain" --sign "$identity")
else
    echo "No certificate in $signing: signing ad hoc. macOS will ask for all permissions again after this build."
fi
for helper in "$app"/Contents/Helpers/*; do "${sign[@]}" "$helper"; done
"${sign[@]}" --identifier com.echo.native "$app"
codesign --verify --strict --deep "$app"
ditto -c -k --keepParent "$app" dist/Echo-macOS.zip
du -sh "$app" dist/Echo-macOS.zip
