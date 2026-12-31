#!/bin/sh
# Construit le .deb et l'AppImage dans target/paquets/, à partir de target/release/parcours
# (compilé au besoin).
#   ./build-paquets.sh
# L'AppImage demande appimagetool (https://github.com/AppImage/appimagetool) : dans le PATH,
# ou indiqué par APPIMAGETOOL=/chemin. Sans lui, seul le .deb est construit.
# RUNTIME=/chemin fixe le lanceur AppImage, sinon appimagetool télécharge le dernier.
set -eu

ici=$(cd "$(dirname "$0")" && pwd)
racine=$(cd "$ici/../.." && pwd)
cd "$racine"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cargo build --release

sortie=target/paquets
rm -rf "$sortie"
mkdir -p "$sortie"

# Fichiers communs aux deux paquets, sous $1/usr.
installer() {
    install -Dm755 target/release/parcours "$1/usr/bin/parcours"
    install -Dm644 packaging/linux/parcours.desktop "$1/usr/share/applications/parcours.desktop"
    install -Dm644 assets/icon.png "$1/usr/share/icons/hicolor/256x256/apps/parcours.png"
    install -Dm644 assets/icon.svg "$1/usr/share/icons/hicolor/scalable/apps/parcours.svg"
}

# --- .deb ---
deb=$sortie/deb
installer "$deb"
install -d "$deb/usr/share/doc/parcours"
cat > "$deb/usr/share/doc/parcours/copyright" <<FIN
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: Parcours
Source: https://github.com/victorprouff/parcours

Files: *
Copyright: 2026 Victor Prouff
License: GPL-3+
 Le texte complet de la licence se trouve dans /usr/share/common-licenses/GPL-3.
FIN
chmod 644 "$deb/usr/share/doc/parcours/copyright"

# Bibliothèques liées au binaire (glibc et sa version minimale).
mkdir -p "$sortie/shlibs/debian"
printf 'Source: parcours\n\nPackage: parcours\nArchitecture: any\n' > "$sortie/shlibs/debian/control"
liees=$(cd "$sortie/shlibs" && dpkg-shlibdeps -O "$racine/target/release/parcours" | sed -n 's/^shlibs:Depends=//p')
[ -n "$liees" ] || { echo "Dépendances du binaire introuvables." >&2; exit 1; }
# Bibliothèques ouvertes à l'exécution, que dpkg-shlibdeps ne voit pas.
chargees="libdbus-1-3, libegl1, libgl1, libwayland-client0, libwayland-cursor0, libwayland-egl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libxrandr2"

arch=$(dpkg --print-architecture)
mkdir "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<FIN
Package: parcours
Version: $version
Architecture: $arch
Maintainer: Victor Prouff <victorprouff@users.noreply.github.com>
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: $liees, $chargees
Recommends: xdg-desktop-portal, xdg-utils
Section: utils
Priority: optional
Homepage: https://github.com/victorprouff/parcours
Description: Entraînements et tracés pour montres Garmin
 Crée des entraînements de course à pied et de musculation et les dépose sur
 une montre Garmin branchée en USB, sans passer par Garmin Connect. Dessine
 aussi des tracés sur une carte, avec leur dénivelé, et les exporte en GPX.
FIN
dpkg-deb --root-owner-group --build "$deb" "$sortie/parcours_${version}_$arch.deb"

# --- AppImage ---
outil=${APPIMAGETOOL:-$(command -v appimagetool || true)}
if [ -z "$outil" ]; then
    echo "appimagetool est absent : AppImage non construite." >&2
else
    app=$sortie/Parcours.AppDir
    installer "$app"
    install -Dm644 LICENSE "$app/usr/share/licenses/parcours/LICENSE"
    ln -s usr/bin/parcours "$app/AppRun"
    ln -s usr/share/applications/parcours.desktop "$app/parcours.desktop"
    ln -s usr/share/icons/hicolor/256x256/apps/parcours.png "$app/parcours.png"
    ln -s parcours.png "$app/.DirIcon"
    # --appimage-extract-and-run : appimagetool est lui-même une AppImage, et les
    # machines de GitHub n'ont pas FUSE.
    ARCH=$(uname -m) "$outil" --appimage-extract-and-run --no-appstream \
        ${RUNTIME:+--runtime-file "$RUNTIME"} \
        "$app" "$sortie/Parcours-$version-$(uname -m).AppImage"
fi

echo "Paquets construits dans $sortie/"
