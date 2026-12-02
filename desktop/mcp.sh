#!/usr/bin/env bash
# Speak MCP on stdin/stdout, using the device list written by the Hearth window.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
debug="$root/src-tauri/target/debug/hearth-desktop"
release="$root/src-tauri/target/release/hearth-desktop"
if [[ -x "$debug" ]]; then
  exec "$debug" --mcp
fi
if [[ -x "$release" ]]; then
  exec "$release" --mcp
fi
echo "Hearth has not been built yet. Run npm run tauri dev in desktop/ first." >&2
exit 1
