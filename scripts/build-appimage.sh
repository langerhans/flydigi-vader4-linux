#!/usr/bin/env bash
# Build a local AppImage of vader4-gui (+ vader4ctl via `--cli`), same layout as the release CI.
#
# Needs appimagetool: either on PATH, or point APPIMAGETOOL at the downloaded
# appimagetool-x86_64.AppImage (https://github.com/AppImage/appimagetool/releases).
# Output: target/appimage/vader4-gui-v<version>-x86_64.AppImage
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

TOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [[ -z "$TOOL" || ! -x "$TOOL" ]]; then
  echo "appimagetool not found. Install it (e.g. AUR appimagetool-bin) or set APPIMAGETOOL=/path/to/appimagetool-x86_64.AppImage" >&2
  exit 1
fi

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
OUT_DIR="target/appimage"
APPDIR="$OUT_DIR/AppDir"

cargo build --release -p vader4-gui -p vader4-cli

rm -rf "$APPDIR"
install -Dm755 target/release/vader4-gui "$APPDIR/usr/bin/vader4-gui"
install -Dm755 target/release/vader4ctl "$APPDIR/usr/bin/vader4ctl"
install -Dm644 packaging/vader4-gui.desktop "$APPDIR/vader4-gui.desktop"
install -Dm644 packaging/vader4-gui.svg "$APPDIR/vader4-gui.svg"
ln -sf vader4-gui.svg "$APPDIR/.DirIcon"

cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
export PATH="$HERE/usr/bin:$PATH"
if [ "${1:-}" = "--cli" ]; then
  shift
  exec "$HERE/usr/bin/vader4ctl" "$@"
fi
exec "$HERE/usr/bin/vader4-gui" "$@"
EOF
chmod 0755 "$APPDIR/AppRun"

OUT="$OUT_DIR/vader4-gui-v${VERSION}-x86_64.AppImage"
ARCH=x86_64 "$TOOL" --appimage-extract-and-run "$APPDIR" "$OUT"
chmod 0755 "$OUT"
echo "Built $OUT"
