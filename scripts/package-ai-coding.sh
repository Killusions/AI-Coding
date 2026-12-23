#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
profile=${1:-release}
case "$profile" in
    debug) flags=() ;;
    release) flags=(--release --locked) ;;
    *) echo 'Use debug or release' >&2; exit 1 ;;
esac
OPENCODE_RUNE_EMBED_PLUGINS=1 cargo build -p opencode-desktop ${flags[@]+"${flags[@]}"}
app="target/$profile/AI Coding (Beta).app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/$profile/opencode-desktop" "$app/Contents/MacOS/ai-coding"
cp AI-Coding.icns "$app/Contents/Resources/icon.icns"
cp LICENSE THIRD_PARTY_NOTICES.md "$app/Contents/Resources/"
helpers="$app/Contents/Helpers"
mkdir -p "$helpers"
swiftc -O scripts/computer-use/ComputerUseApproval.swift -o "$helpers/computer-use-approval"
cp scripts/computer-use/computer-use.mjs "$app/Contents/Resources/"
if [[ -n ${T3CODE_BUNDLE_CUA_DRIVER:-} ]]; then
    cp -L "$T3CODE_BUNDLE_CUA_DRIVER" "$helpers/cua-driver"
fi
node_bin=$(node -p process.execPath)
cp -L "$node_bin" "$helpers/node"
node_license="$(dirname "$node_bin")/../LICENSE"
if [[ -f "$node_license" ]]; then
    cp "$node_license" "$app/Contents/Resources/Node-LICENSE.txt"
else
    curl -fsSL "https://raw.githubusercontent.com/nodejs/node/$(node -v)/LICENSE" -o "$app/Contents/Resources/Node-LICENSE.txt"
fi
for helper in "$helpers"/*; do
    codesign --verify "$helper" 2>/dev/null || codesign --force --sign - "$helper"
done
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
    <key>CFBundleExecutable</key><string>ai-coding</string>
    <key>CFBundleName</key><string>AI Coding (Beta)</string>
    <key>CFBundleDisplayName</key><string>AI Coding (Beta)</string>
    <key>CFBundleIdentifier</key><string>local.aicoding.rune</string>
    <key>CFBundleIconFile</key><string>icon.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Dictate a message in AI Coding.</string>
    <key>CFBundleURLTypes</key><array><dict><key>CFBundleURLSchemes</key><array><string>ai-coding-rune</string></array></dict></array>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
