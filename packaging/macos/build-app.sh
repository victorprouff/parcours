#!/bin/sh
# Construit Parcours.app (dans target/macos/).
#   ./build-app.sh            pour le processeur de ce Mac
#   ./build-app.sh --universel  pour les Mac Intel et Apple Silicon (publication)
# Pour l'installer ensuite : glisse target/macos/Parcours.app dans /Applications.
set -eu

ici=$(cd "$(dirname "$0")" && pwd)
racine=$(cd "$ici/../.." && pwd)
cd "$racine"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

if [ "${1:-}" = "--universel" ]; then
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --target aarch64-apple-darwin
    cargo build --release --target x86_64-apple-darwin
    mkdir -p target/universel
    lipo -create -output target/universel/parcours \
        target/aarch64-apple-darwin/release/parcours \
        target/x86_64-apple-darwin/release/parcours
    binaire=target/universel/parcours
else
    cargo build --release
    binaire=target/release/parcours
fi

app=target/macos/Parcours.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binaire" "$app/Contents/MacOS/parcours"
cp assets/icon.icns "$app/Contents/Resources/icon.icns"
sed "s/VERSION/$version/g" "$ici/Info.plist" > "$app/Contents/Info.plist"
# Signature « ad hoc » : obligatoire pour lancer un binaire sur Apple Silicon.
codesign --force --deep --sign - "$app"

echo "Application construite : $app"
