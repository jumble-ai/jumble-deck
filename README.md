# JumbleDeck

Лёгкий Rust-демон + встроенный браузерный Web UI для **Xray-core (`26+`)** с нативной поддержкой подписок **Remnawave** (`XRAY_JSON` со строгими каскадами `3×3` и `CH-AUTO`, `x-hwid`) и share-ссылок (`vless://`, `hysteria2://`, `trojan://`, `ss://`).

## Возможности

- **Web UI на `http://jdeck.localhost:17890`** (`http://127.0.0.1:17890`), вшитый в один релизный бинарник (0 МБ RAM, когда вкладка закрыта): дизайн **`Aether Prism`** с тёмной и светлой темой, локальные шрифты `IBM Plex Sans` + `IBM Plex Mono` (без внешних запросов), переключение режимов **`Smart` | `Global`**, выбор подписки, график скорости и свёрнутые по умолчанию логи.
- **Интеграция в рабочий стол Linux (KDE Plasma Wayland / StatusNotifierItem):** нативная HiDPI-иконка в системном трее (`ksni 0.4`, левый клик открывает панель в браузере, правый клик — управление подключением и режимом), ярлык меню `JumbleDeck` и команда `jumble-deck open`.
- **Стандарт заголовков Happ + `x-hwid` (`jd-<uuid>`):** `Profile-Title`, `Subscription-Userinfo` (включая безлимит `total=0`), `Profile-Update-Interval` (автообновление), `Support-Url`, `Profile-Web-Page-Url`, `Announce`/`Announce-Url`, `Sub-Info-*`, `Check-Url-Via-Proxy`, `Subscription-Pin`, `Subscription-Always-Hwid-Enable`, `New-Url`.
- **Поддержка шаблонов Remnawave `XRAY_JSON`** (`CH-AUTO` `leastPing`, `CH-CASCADE` failover `3×3`, `vlessRouteId`, Hysteria2) + автоматический фолбэк на парсинг `XRAY_BASE64` с локальными правилами `Smart` (`Bypass RU`) / `Global`.
- **Нативный Linux TUN (`jdeck0`)** силами `Xray-core 26+` с автодетектом DNS (`systemd-resolved` или `TUN :53` под NetworkManager) и устойчивым стартом / suspend-resume через `zbus` (`PrepareForSleep`).
- **Живая телеметрия по SSE:** логи, градиентный график скорости RX/TX и HTTP 204 пинг (маскированный активный Xray JSON доступен через `GET /api/config/active`).

## Установка (Arch Linux / AUR)

Шаблоны `PKGBUILD` и `.install` находятся в `packaging/aur/jumble-deck/` (сборка из исходников) и `packaging/aur/jumble-deck-bin/` (готовый бинарник). В качестве ядра требуется `xray` (или `xray-bin`) из AUR.

Запуск пользовательского сервиса:

```bash
systemctl --user enable --now jumble-deck.service
jumble-deck open
```

Режим `SOCKS` (`127.0.0.1:10808` / HTTP `:10809`) работает сразу без дополнительных прав. Для опционального системного режима `TUN` (`jdeck0`):

```bash
pkexec setcap cap_net_admin,cap_net_raw+ep /usr/bin/xray
```

Примеры правила polkit для `systemd-resolved` и pacman-хука для обновления `xray` устанавливаются в `/usr/share/doc/jumble-deck/examples/`.

## Сборка из исходников

```bash
cargo test
cd web && npm ci && npm run check && npm run build && cd ..
cargo clippy --all-targets -- -D warnings && cargo build --release
./target/release/jumble-deck
```

## Разработчик и проекты

Разработано командой **JumbleAI** ([github.com/jumble-ai](https://github.com/jumble-ai)):

- **JumbleAI:** [@JumbleAI](https://t.me/JumbleAI)
- **Jumble VPN:** [@JumbleVPN_bot](https://t.me/JumbleVPN_bot)

## Лицензия

[MIT](LICENSE) © 2026 JumbleAI
