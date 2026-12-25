# JumbleDeck

Лёгкий Rust-демон + встроенный Web UI для **Xray-core (`26+`)** с нативной поддержкой подписок **Remnawave** (`XRAY_JSON`, `x-hwid`, заголовки Happ) и share-ссылок (`vless://`, `hysteria2://`, `trojan://`, `ss://`).

## Установка (Arch Linux / CachyOS / EndeavourOS / Manjaro)

**1. Установите ядро Xray** *(или `paru` вместо `yay`)*:

```bash
yay -S --needed xray v2ray-domain-list-community v2ray-geoip xdg-utils
```

**2. Установите JumbleDeck:**

```bash
curl -fsSL https://raw.githubusercontent.com/jumble-ai/jumble-deck/main/install.sh | bash
```

**3. Включите системный VPN (режим TUN):**

```bash
pkexec setcap cap_net_admin,cap_net_raw+ep /usr/bin/xray
```

> Для обычного локального прокси (`SOCKS5 :10808` / `HTTP :10809`) шаг 3 не нужен. После обновления пакета `xray` команду нужно повторить.

**4. Откройте панель:** нажмите на иконку **JumbleDeck** в системном трее, в меню приложений или перейдите на `http://jdeck.localhost:17890` → **«+ Добавить»** → вставьте ссылку подписки → выберите **TUN** в карточке «Система» и нужный сервер.

---

## Обновление и удаление

Обновить до последней версии (та же команда):

```bash
curl -fsSL https://raw.githubusercontent.com/jumble-ai/jumble-deck/main/install.sh | bash
```

Удалить программу (настройки и подписки сохранятся в `~/.config/jumble-deck/`):

```bash
curl -fsSL https://raw.githubusercontent.com/jumble-ai/jumble-deck/main/install.sh | bash -s -- uninstall
```

---

## Возможности

- **Один бинарник 12 МБ** без Electron/Qt/GTK — встроенный Web UI (`Aether Prism`, тёмная и светлая темы, локальные шрифты `IBM Plex`) потребляет 0 МБ RAM, когда вкладка закрыта.
- **Трей Linux (Wayland / KDE Plasma / Waybar):** `ksni 0.4` StatusNotifierItem — левый клик открывает панель, правый клик переключает VPN и режим `Smart` / `Global`.
- **Remnawave & Happ:** полная поддержка `XRAY_JSON` (балансировщики, `leastPing`, резервные outbounds), `x-hwid`, `Profile-Title`, `Subscription-Userinfo`, автообновление, `Announce`, `Support-Url`, `Check-Url-Via-Proxy` и фолбэк на `vless://`, `hysteria2://`, `trojan://`, `ss://`.
- **Нативный Linux TUN (`jdeck0`):** автодетект DNS (`systemd-resolved` или `TUN :53`) и автоматическое переподключение после сна (`systemd-logind`).

<details>
<summary>Сборка из исходников и PKGBUILD (для разработчиков)</summary>

```bash
git clone https://github.com/jumble-ai/jumble-deck.git
cd jumble-deck
cargo test
cd web && npm ci && npm run check && npm run build && cd ..
cargo clippy --all-targets -- -D warnings && cargo build --release
```

Шаблоны `PKGBUILD` и `.SRCINFO` лежат в `packaging/aur/jumble-deck/` и `packaging/aur/jumble-deck-bin/`.

</details>

## Разработчик и проекты

Разработано командой **JumbleAI** ([github.com/jumble-ai](https://github.com/jumble-ai)):

- **JumbleAI:** [@JumbleAI](https://t.me/JumbleAI)
- **Jumble VPN:** [@JumbleVPN_bot](https://t.me/JumbleVPN_bot)

## Лицензия

[MIT](LICENSE) © 2026 JumbleAI
