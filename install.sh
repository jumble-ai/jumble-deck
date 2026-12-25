#!/usr/bin/env bash
set -euo pipefail

readonly REPO="jumble-ai/jumble-deck"
TMP_DIR=""

log() {
  printf '==> %s\n' "$1"
}

die() {
  printf 'Error: %s\n' "$1" >&2
  exit 1
}

cleanup() {
  if [[ -n "${TMP_DIR:-}" && -d "$TMP_DIR" ]]; then
    rm -rf "$TMP_DIR"
  fi
}

require_cmds() {
  local cmd
  for cmd in "$@"; do
    command -v "$cmd" >/dev/null 2>&1 || die "required command not found: $cmd"
  done
}

resolve_latest_tag() {
  local final_url tag
  final_url=$(curl --proto '=https' --tlsv1.2 -fsSL -o /dev/null -w '%{url_effective}' \
    "https://github.com/${REPO}/releases/latest")
  tag="${final_url##*/}"
  [[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$ ]] \
    || die "unexpected release tag: ${tag:-<empty>}"
  printf '%s' "$tag"
}

install_latest() {
  require_cmds curl tar sha256sum install sed uname mktemp

  local arch
  arch=$(uname -m)
  [[ "$arch" == "x86_64" ]] || die "prebuilt releases support x86_64 only (detected: $arch)"

  local bin_dir config_dir data_dir
  bin_dir="${HOME}/.local/bin"
  config_dir="${XDG_CONFIG_HOME:-${HOME}/.config}"
  data_dir="${XDG_DATA_HOME:-${HOME}/.local/share}"

  local tag archive base_url dir
  tag=$(resolve_latest_tag)
  archive="jumble-deck-${tag}-x86_64-unknown-linux-gnu.tar.gz"
  base_url="https://github.com/${REPO}/releases/download/${tag}"

  TMP_DIR=$(mktemp -d)
  trap 'cleanup' EXIT

  log "Downloading JumbleDeck ${tag}..."
  curl --proto '=https' --tlsv1.2 -fsSL "${base_url}/${archive}" -o "${TMP_DIR}/${archive}"
  curl --proto '=https' --tlsv1.2 -fsSL "${base_url}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt"

  log "Verifying SHA256 checksum..."
  (cd "$TMP_DIR" && sha256sum -c --ignore-missing SHA256SUMS.txt)

  tar -xzf "${TMP_DIR}/${archive}" -C "$TMP_DIR"
  dir="${TMP_DIR}/jumble-deck-${tag}-x86_64-unknown-linux-gnu"

  log "Installing binary, icons, desktop entry, and systemd user unit..."
  install -Dm755 "${dir}/jumble-deck" "${bin_dir}/jumble-deck"

  sed 's|/usr/bin/jumble-deck|%h/.local/bin/jumble-deck|' \
    "${dir}/deploy/jumble-deck.service" \
    | install -Dm644 /dev/stdin "${config_dir}/systemd/user/jumble-deck.service"

  local bin_escaped
  bin_escaped="${bin_dir//|/\\|}/jumble-deck"
  sed "s|^Exec=.*|Exec=${bin_escaped} open|" \
    "${dir}/deploy/jumble-deck.desktop" \
    | install -Dm644 /dev/stdin "${data_dir}/applications/jumble-deck.desktop"

  local icon_specs=(
    "jumble-deck.png:512x512"
    "jumble-deck-256.png:256x256"
    "jumble-deck-256.png:128x128@2"
    "jumble-deck-128.png:128x128"
    "jumble-deck-128.png:64x64@2"
    "jumble-deck-64.png:64x64"
  )
  local spec src size
  for spec in "${icon_specs[@]}"; do
    src="${spec%%:*}"
    size="${spec##*:}"
    install -Dm644 "${dir}/deploy/icons/${src}" \
      "${data_dir}/icons/hicolor/${size}/apps/jumble-deck.png"
  done

  update-desktop-database "${data_dir}/applications" 2>/dev/null || true
  gtk-update-icon-cache -f -t "${data_dir}/icons/hicolor" 2>/dev/null || true

  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload || true
    systemctl --user enable jumble-deck.service || true
    systemctl --user restart jumble-deck.service || true
  fi

  printf '\nJumbleDeck %s установлен и запущен!\n' "$tag"
  printf 'Откройте панель: http://jdeck.localhost:17890 (или кликните иконку в трее)\n'
}

uninstall() {
  local bin_dir config_dir data_dir
  bin_dir="${HOME}/.local/bin"
  config_dir="${XDG_CONFIG_HOME:-${HOME}/.config}"
  data_dir="${XDG_DATA_HOME:-${HOME}/.local/share}"

  log "Stopping and removing JumbleDeck..."
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user disable --now jumble-deck.service 2>/dev/null || true
  fi

  rm -f \
    "${bin_dir}/jumble-deck" \
    "${config_dir}/systemd/user/jumble-deck.service" \
    "${data_dir}/applications/jumble-deck.desktop" \
    "${data_dir}/icons/hicolor/512x512/apps/jumble-deck.png" \
    "${data_dir}/icons/hicolor/256x256/apps/jumble-deck.png" \
    "${data_dir}/icons/hicolor/128x128@2/apps/jumble-deck.png" \
    "${data_dir}/icons/hicolor/128x128/apps/jumble-deck.png" \
    "${data_dir}/icons/hicolor/64x64@2/apps/jumble-deck.png" \
    "${data_dir}/icons/hicolor/64x64/apps/jumble-deck.png"

  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload 2>/dev/null || true
  fi

  log "Done. User config was kept in ${config_dir}/jumble-deck/"
}

main() {
  local action="${1:-install}"
  case "$action" in
    install|upgrade) install_latest ;;
    uninstall|remove) uninstall ;;
    -h|--help) printf 'Usage: %s [install|uninstall]\n' "$0" ;;
    *) die "unknown command: ${action} (use install or uninstall)" ;;
  esac
}

main "$@"
