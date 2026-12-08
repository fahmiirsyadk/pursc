#!/bin/sh
set -eu

os=$(uname -s)
arch=$(uname -m)

case "${os}:${arch}" in
  Linux:x86_64|Linux:amd64)     target="x86_64-unknown-linux-gnu" ;;
  Linux:aarch64|Linux:arm64)    target="aarch64-unknown-linux-gnu" ;;
  Darwin:arm64|Darwin:aarch64)  target="aarch64-apple-darwin" ;;
  *)
    echo "pursc: unsupported platform ${os} ${arch} (supported: Linux x86_64/aarch64, macOS arm64)" >&2
    exit 1
    ;;
esac

if [ -n "${PURSC_DOWNLOAD_URL:-}" ]; then
  base_url=${PURSC_DOWNLOAD_URL%/}
elif [ -n "${PURSC_VERSION:-}" ]; then
  base_url="https://github.com/fahmiirsyadk/pursc/releases/download/${PURSC_VERSION}"
else
  base_url="https://github.com/fahmiirsyadk/pursc/releases/latest/download"
fi

archive="pursc-${target}.tar.gz"
install_dir=${PURSC_INSTALL_DIR:-"$HOME/.local/bin"}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading ${archive}..."
curl -fsSL "${base_url}/${archive}" -o "${tmp}/${archive}"
curl -fsSL "${base_url}/${archive}.sha256" -o "${tmp}/${archive}.sha256"

expected=$(awk '{print $1}' "${tmp}/${archive}.sha256")
if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum "${tmp}/${archive}" | awk '{print $1}')
elif command -v shasum >/dev/null 2>&1; then
  actual=$(shasum -a 256 "${tmp}/${archive}" | awk '{print $1}')
else
  echo "pursc: neither sha256sum nor shasum found to verify download" >&2
  exit 1
fi

if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
  echo "pursc: checksum mismatch for ${archive} (expected ${expected}, got ${actual})" >&2
  exit 1
fi

tar -xzf "${tmp}/${archive}" -C "$tmp"
mkdir -p "$install_dir"
cp "${tmp}/pursc" "${install_dir}/.pursc.tmp.$$"
chmod 755 "${install_dir}/.pursc.tmp.$$"
mv -f "${install_dir}/.pursc.tmp.$$" "${install_dir}/pursc"

echo "Installed pursc to ${install_dir}/pursc"
case ":${PATH}:" in
  *":${install_dir}:"*) ;;
  *) echo "Add ${install_dir} to your PATH: export PATH=\"${install_dir}:\$PATH\"" ;;
esac
