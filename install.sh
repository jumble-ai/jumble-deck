#!/usr/bin/env bash
set -euo pipefail

REPO="jumble-ai/jumble-deck"
ACTION="${1:-install}"
TMP_DIR=""

cleanup() {
  [[ -n "${TMP_DIR:-}" ]] && rm -rf "$TMP_DIR"
}
trap cleanup EXIT

uninstall() {
  echo "==> Stopping and removing JumbleDeck..."
  systemctl --user disable --now jumble-deck.service 2>/dev/null || true
  rm -f \
    "$HOME/.local/bin/jumble-deck" \
    "$HOME/.config/systemd/user/jumble-deck.service" \
    "$HOME/.local/share/applications/jumble-deck.desktop" \
    "$HOME/.local/share/icons/hicolor/512x512/apps/jumble-deck.png" \
    "$HOME/.local/share/icons/hicolor/256x256/apps/jumble-deck.png" \
    "$HOME/.local/share/icons/hicolor/128x128@2/apps/jumble-deck.png" \
    "$HOME/.local/share/icons/hicolor/128x128/apps/jumble-deck.png" \
    "$HOME/.local/share/icons/hicolor/64x64@2/apps/jumble-deck.png" \
    "$HOME/.local/share/icons/hicolor/64x64/apps/jumble-deck.png"
  systemctl --user daemon-reload 2>/dev/null || true
  echo "==> Done. User config was kept in ~/.config/jumble-deck/"
}

install_latest() {
  local arch
  arch="$(uname -m)"
  if [[ "$arch" != "x86_64" ]]; then
    echo "Error: prebuilt release currently supports x86_64 only (detected: $arch)." >&2
    exit 1
  fi

  local tag archive url sums_url dir
  tag="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" | grep -m1 '"tag_name"' | cut -d '"' -f4)"
  if [[ -z "$tag" ]]; then
    echo "Error: could not determine latest release tag from GitHub." >&2
    exit 1
  fi

  archive="jumble-deck-${tag}-x86_64-unknown-linux-gnu.tar.gz"
  url="https://github.com/${REPO}/releases/download/${tag}/${archive}"
  sums_url="https://github.com/${REPO}/releases/download/${tag}/SHA256SUMS.txt"

  TMP_DIR="$(mktemp -d)"

  echo "==> Downloading JumbleDeck ${tag}..."
  curl -fsSL "$url" -o "$TMP_DIR/$archive"
  curl -fsSL "$sums_url" -o "$TMP_DIR/SHA256SUMS.txt"

  echo "==> Verifying SHA256 checksum..."
  (cd "$TMP_DIR" && sha256sum -c --ignore-missing SHA256SUMS.txt)

  tar -xzf "$TMP_DIR/$archive" -C "$TMP_DIR"
  dir="$TMP_DIR/jumble-deck-${tag}-x86_64-unknown-linux-gnu"

  echo "==> Installing binary, desktop entry, icons, and systemd user unit..."
  install -Dm755 "$dir/jumble-deck" "$HOME/.local/bin/jumble-deck"
  sed "s|/usr/bin/jumble-deck|%h/.local/bin/jumble-deck|" "$dir/deploy/jumble-deck.service" \
    | install -Dm644 /dev/stdin "$HOME/.config/systemd/user/jumble-deck.service"
  sed "s|^Exec=.*|Exec=$HOME/.local/bin/jumble-deck open|" "$dir/deploy/jumble-deck.desktop" \
    | install -Dm644 /dev/stdin "$HOME/.local/share/applications/jumble-deck.desktop"

  install -Dm644 "$dir/deploy/icons/jumble-deck.png" "$HOME/.local/share/icons/hicolor/512x512/apps/jumble-deck.png"
  install -Dm644 "$dir/deploy/icons/jumble-deck-256.png" "$HOME/.local/share/icons/hicolor/256x256/apps/jumble-deck.png"
  install -Dm644 "$dir/deploy/icons/jumble-deck-256.png" "$HOME/.local/share/icons/hicolor/128x128@2/apps/jumble-deck.png"
  install -Dm644 "$dir/deploy/icons/jumble-deck-128.png" "$HOME/.local/share/icons/hicolor/128x128/apps/jumble-deck.png"
  install -Dm644 "$dir/deploy/icons/jumble-deck-128.png" "$HOME/.local/share/icons/hicolor/64x64@2/apps/jumble-deck.png"
  install -Dm644 "$dir/deploy/icons/jumble-deck-64.png" "$HOME/.local/share/icons/hicolor/64x64/apps/jumble-deck.png"

  update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
  gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true

  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload || true
    systemctl --user enable jumble-deck.service || true
    systemctl --user restart jumble-deck.service || true
  fi

  echo ""
  echo "JumbleDeck ${tag} установлен и запущен!"
  echo "Откройте панель: http://jdeck.localhost:17890 (или нажмите иконку в трее)"
}

case "$ACTION" in
  install|upgrade) install_latest ;;
  uninstall|remove) uninstall ;;
  *)
    echo "Usage: $0 [install|uninstall]" >&2
    exit 1
    ;;
esac
