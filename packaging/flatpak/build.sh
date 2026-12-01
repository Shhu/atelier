#!/bin/sh
# Builds atelier.flatpak from the working tree, from source and offline, the
# way Flathub would build it.
# Prerequisites (once): flatpak, flatpak-builder, and the Flathub remote:
#   flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
# After any change to Cargo.lock, regenerate cargo-sources.json with
# flatpak-cargo-generator.py (github.com/flatpak/flatpak-builder-tools, needs
# the Python modules aiohttp and tomlkit):
#   python3 flatpak-cargo-generator.py ../../Cargo.lock -o cargo-sources.json
set -e
cd "$(dirname "$0")"
[ cargo-sources.json -nt ../../Cargo.lock ] ||
    { echo "Cargo.lock changed: regenerate cargo-sources.json (see above)"; exit 1; }
flatpak-builder --user --install-deps-from=flathub --force-clean --disable-rofiles-fuse \
    --repo=repo build io.github.Shhu.Atelier.yml
# The bundle names the shu-app.com repository (and its public signing key) as
# its origin: an install from the bundle then gets its updates from there,
# also from inside the app.
flatpak build-bundle repo atelier.flatpak io.github.Shhu.Atelier \
    --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    --repo-url=https://shu-app.com/flatpak/repo/ --gpg-keys=shu-app.gpg
echo "Package ready: $(pwd)/atelier.flatpak"
