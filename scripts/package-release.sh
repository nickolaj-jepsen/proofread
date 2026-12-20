#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 3 ] || [ "$#" -gt 4 ]; then
  echo "usage: $0 <version> <arch> <proofread-bin> [proofread-remote-bin]" >&2
  exit 2
fi

version="$1"
arch="$2"
app_bin="$3"
remote_bin="${4:-}"

root="$(cd "$(dirname "$0")/.." && pwd)"
name="proofread-${version}-linux-${arch}"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

prefix="$stage/$name"
mkdir -p \
  "$prefix/bin" \
  "$prefix/share/proofread" \
  "$prefix/share/applications"

install -Dm755 "$app_bin" "$prefix/bin/proofread"
if [ -n "$remote_bin" ]; then
  install -Dm755 "$remote_bin" "$prefix/bin/proofread-remote"
fi

cp -r --no-preserve=mode "$root/plugins" "$prefix/share/proofread/plugins"
find "$prefix/share/proofread/plugins" -name 'gpui-kit.d.ts' -delete
install -Dm644 "$root/LICENSE" "$prefix/LICENSE"
install -Dm644 "$root/README.md" "$prefix/README.md"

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

mkdir -p "$root/dist"
tar -C "$stage" -czf "$root/dist/${name}.tar.gz" "$name"

if [ -n "$remote_bin" ]; then
  install -Dm755 "$remote_bin" "$root/dist/proofread-remote-${version}-linux-${arch}"
fi
