#!/usr/bin/env bash
# Install the pinned upstream File Browser Quantum binary for LAN sharing.
set -euo pipefail
case "$(uname -m)" in
  x86_64) platform=linux-amd64-filebrowser; digest=d63373fdb96c0b466f28a06a87bf4694c78c59cbe1830f8b36b091c9e367687a ;;
  aarch64) platform=linux-arm64-filebrowser; digest=069259f5b8e2f01c721bbe24a49286866c35d4f3868389a491d73b991d2edffa ;;
  *) printf 'Unsupported architecture for the pinned File Browser binary.\n' >&2; exit 1 ;;
esac
tmp_dir=$(mktemp -d)
trap 'rm -rf -- "$tmp_dir"' EXIT
curl -fLsS "https://github.com/gtsteffaniak/filebrowser/releases/download/v2.1.0-stable/${platform}" -o "$tmp_dir/filebrowser"
printf '%s  %s\n' "$digest" "$tmp_dir/filebrowser" | sha256sum -c -
install -d -m 755 "$HOME/.local/libexec/omarchy-files"
install -m 755 "$tmp_dir/filebrowser" "$HOME/.local/libexec/omarchy-files/filebrowser"

case "$(uname -m)" in
  x86_64) rclone_arch=amd64; rclone_digest=349ac8fba6ff65d6247043f1750cdcb518ec5d500ef91463a10d37c0ccdf3702 ;;
  aarch64) rclone_arch=arm64; rclone_digest=7e1e8d69654941b7b7df84ee74c5f7fb09cce7d5496947fb7bf16b55ff427d10 ;;
esac
rclone_package="rclone-v1.75.2-linux-${rclone_arch}"
curl -fLsS "https://downloads.rclone.org/v1.75.2/${rclone_package}.zip" -o "$tmp_dir/rclone.zip"
printf '%s  %s\n' "$rclone_digest" "$tmp_dir/rclone.zip" | sha256sum -c -
unzip -p "$tmp_dir/rclone.zip" "$rclone_package/rclone" > "$tmp_dir/rclone"
install -m 755 "$tmp_dir/rclone" "$HOME/.local/libexec/omarchy-files/rclone"
