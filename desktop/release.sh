#!/usr/bin/env bash
# Build the deb package and AppImage, the same bundles LINE for Linux builds.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$root"

if [[ -d "$HOME/.cargo/bin" ]]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi

# Same AppImage tools Tauri already downloaded for LINE. This lets linuxdeploy
# run when /dev/fuse is not available.
export APPIMAGE_EXTRACT_AND_RUN=1
export CI=true

npm run tauri -- build --bundles deb,appimage

target_dir="${CARGO_TARGET_DIR:-$root/src-tauri/target}"
out="$root/release"
mkdir -p "$out"

shopt -s nullglob
debs=("$target_dir"/release/bundle/deb/*.deb)
images=("$target_dir"/release/bundle/appimage/*.AppImage)
shopt -u nullglob

if ((${#debs[@]} == 0 || ${#images[@]} == 0)); then
  echo "The build finished, but a deb or AppImage was not found under $target_dir/release/bundle." >&2
  exit 1
fi

rm -f "$out"/*.deb "$out"/*.AppImage
cp -v "${debs[@]}" "$out/"
cp -v "${images[@]}" "$out/"
chmod +x "$out"/*.AppImage

echo
echo "Release files:"
ls -lh "$out"/*.deb "$out"/*.AppImage
