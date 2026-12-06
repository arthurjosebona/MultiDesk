#!/usr/bin/env bash
# Gera o AppImage do multidesk a partir de target/release/{multidesk,multidesk-gui}.
# Sem argumentos o AppImage abre a interface gráfica; com argumentos, repassa à CLI
# (ex.: ./multidesk.AppImage server).
# Uso: packaging/linux/build-appimage.sh <versão> <diretório-de-saída>
set -euo pipefail

VERSION="${1:?informe a versão}"
OUT="$(mkdir -p "${2:?informe o diretório de saída}" && cd "$2" && pwd)"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="$(mktemp -d)"
APPDIR="$WORK/multidesk.AppDir"

mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/256x256/apps" "$APPDIR/usr/share/doc/multidesk"

install -m755 "$ROOT/target/release/multidesk" "$APPDIR/usr/bin/multidesk"
install -m755 "$ROOT/target/release/multidesk-gui" "$APPDIR/usr/bin/multidesk-gui"
install -m644 "$ROOT/packaging/linux/appimage/multidesk.desktop" "$APPDIR/usr/share/applications/multidesk.desktop"
install -m644 "$ROOT/packaging/assets/multidesk-256.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/multidesk.png"
install -m644 "$ROOT/README.md" "$ROOT/LICENSE" "$ROOT/config/multidesk.example.toml" "$APPDIR/usr/share/doc/multidesk/"

cp "$APPDIR/usr/share/applications/multidesk.desktop" "$APPDIR/multidesk.desktop"
cp "$APPDIR/usr/share/icons/hicolor/256x256/apps/multidesk.png" "$APPDIR/multidesk.png"
ln -s multidesk.png "$APPDIR/.DirIcon"

cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
if [ "$#" -eq 0 ]; then
  exec "$HERE/usr/bin/multidesk-gui"
fi
exec "$HERE/usr/bin/multidesk" "$@"
APPRUN
chmod 755 "$APPDIR/AppRun"

TOOL="$WORK/appimagetool"
curl -fsSL -o "$TOOL" \
  https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
chmod +x "$TOOL"

ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "$APPDIR" \
  "$OUT/multidesk-$VERSION-x86_64.AppImage"
rm -rf "$WORK"
