#!/usr/bin/env bash
# Stages one release archive in dist/. It runs on the system it packages for,
# so it keeps to what GNU, BSD and Git for Windows tools all take.
set -euo pipefail

if [ "$#" -lt 4 ] || [ "$#" -gt 5 ]; then
  echo "usage: $0 <version> <linux|macos|windows> <arch> <proofread-bin> [proofread-remote-bin]" >&2
  exit 2
fi

version="$1"
os="$2"
arch="$3"
app_bin="$4"
# The helper is a Linux program whatever the package is for: it runs on the
# remote host.
remote_bin="${5:-}"

root="$(cd "$(dirname "$0")/.." && pwd)"
name="proofread-${version}-${os}-${arch}"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

# Copies the first-party plugins without the type declarations they are written against.
plugins_into() {
  mkdir -p "$1"
  cp -R "$root/plugins/." "$1/"
  find "$1" -name 'gpui-kit.d.ts' -delete
  chmod -R u+rwX,go+rX,go-w "$1"
}

program_into() {
  cp "$1" "$2"
  chmod 755 "$2"
}

mkdir -p "$root/dist"

case "$os" in
  linux)
    prefix="$stage/$name"
    mkdir -p "$prefix/bin" "$prefix/share/proofread" "$prefix/share/applications"
    program_into "$app_bin" "$prefix/bin/proofread"
    if [ -n "$remote_bin" ]; then
      program_into "$remote_bin" "$prefix/bin/proofread-remote"
    fi
    plugins_into "$prefix/share/proofread/plugins"
    cp "$root/LICENSE" "$root/README.md" "$prefix/"
    cat >"$prefix/share/applications/dev.proofread.Proofread.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Proofread
GenericName=Code Review
Comment=Review local Git changes and GitHub pull requests
Exec=proofread %f
Terminal=false
Categories=Development;RevisionControl;
StartupWMClass=dev.proofread.Proofread
EOF
    tar -C "$stage" -czf "$root/dist/${name}.tar.gz" "$name"
    ;;

  macos)
    # Proofread.app: the program in Contents/MacOS, all else in Contents/Resources.
    contents="$stage/Proofread.app/Contents"
    mkdir -p "$contents/MacOS" "$contents/Resources"
    program_into "$app_bin" "$contents/MacOS/proofread"
    if [ -n "$remote_bin" ]; then
      program_into "$remote_bin" "$contents/Resources/proofread-remote"
    fi
    plugins_into "$contents/Resources/plugins"
    cp "$root/LICENSE" "$root/README.md" "$contents/Resources/"
    # macOS takes numbers and dots only: 0.1.0-main.12 is 0.1.0 there.
    plain_version="${version%%-*}"
    cat >"$contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>Proofread</string>
  <key>CFBundleDisplayName</key>
  <string>Proofread</string>
  <key>CFBundleIdentifier</key>
  <string>dev.proofread.Proofread</string>
  <key>CFBundleExecutable</key>
  <string>proofread</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleShortVersionString</key>
  <string>${plain_version}</string>
  <key>CFBundleVersion</key>
  <string>${plain_version}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF
    # Not a signature that names anyone: it seals the bundle, which Apple
    # silicon asks of every program it runs.
    if command -v codesign >/dev/null 2>&1; then
      codesign --force --deep --sign - "$stage/Proofread.app"
    fi
    tar -C "$stage" -czf "$root/dist/${name}.tar.gz" Proofread.app
    ;;

  windows)
    prefix="$stage/$name"
    mkdir -p "$prefix/bin" "$prefix/share/proofread"
    cp "$app_bin" "$prefix/bin/proofread.exe"
    if [ -n "$remote_bin" ]; then
      cp "$remote_bin" "$prefix/bin/proofread-remote"
    fi
    plugins_into "$prefix/share/proofread/plugins"
    cp "$root/LICENSE" "$root/README.md" "$prefix/"
    archive="$root/dist/${name}.zip"
    rm -f "$archive"
    if command -v 7z >/dev/null 2>&1; then
      (cd "$stage" && 7z a -tzip -bso0 -bsp0 "$archive" "$name")
    else
      (cd "$stage" && zip -qr "$archive" "$name")
    fi
    ;;

  *)
    echo "$0: unknown system: $os" >&2
    exit 2
    ;;
esac
