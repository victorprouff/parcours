#!/bin/sh
# Installe Parcours pour l'utilisateur courant (sans droits administrateur).
#   ./install.sh               installe (ou met à jour)
#   ./install.sh --desinstaller supprime l'application (la bibliothèque est conservée)
set -eu

ici=$(cd "$(dirname "$0")" && pwd)
bin_dir="$HOME/.local/bin"
apps_dir="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icon_dir="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/256x256/apps"

if [ "${1:-}" = "--desinstaller" ]; then
    rm -f "$bin_dir/parcours" "$apps_dir/parcours.desktop" "$icon_dir/parcours.png"
    echo "Parcours a été désinstallé."
    echo "Ta bibliothèque d'entraînements est conservée dans ${XDG_DATA_HOME:-$HOME/.local/share}/parcours."
    exit 0
fi

# Archive de publication : tout est à côté du script.
# Dépôt source : on compile, et les fichiers sont ailleurs dans l'arborescence.
if [ -f "$ici/parcours" ]; then
    binaire="$ici/parcours"
    desktop="$ici/parcours.desktop"
    icone="$ici/parcours.png"
else
    racine=$(cd "$ici/../.." && pwd)
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Rust (cargo) est nécessaire pour compiler : https://rustup.rs" >&2
        exit 1
    fi
    echo "Compilation (quelques minutes la première fois)…"
    cargo build --release --manifest-path "$racine/Cargo.toml"
    binaire="$racine/target/release/parcours"
    desktop="$ici/parcours.desktop"
    icone="$racine/assets/icon.png"
fi

mkdir -p "$bin_dir" "$apps_dir" "$icon_dir"
install -m 755 "$binaire" "$bin_dir/parcours"
install -m 644 "$icone" "$icon_dir/parcours.png"
# Chemin absolu : ~/.local/bin n'est pas toujours dans le PATH du bureau.
sed "s|^Exec=.*|Exec=$bin_dir/parcours|" "$desktop" > "$apps_dir/parcours.desktop"
chmod 644 "$apps_dir/parcours.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$apps_dir" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q "${icon_dir%/256x256/apps}" 2>/dev/null || true

echo "Parcours est installé : cherche « Parcours » dans tes applications."
case ":$PATH:" in
    *":$bin_dir:"*) echo "Tu peux aussi le lancer avec la commande : parcours" ;;
esac
