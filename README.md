# JumbleDeck

Лёгкий Rust-демон + встроенный браузерный Web UI для **Xray-core (`26+`)** с нативной поддержкой подписок **Remnawave** (`XRAY_JSON` с балансировщиками и резервными маршрутами, `x-hwid`) и share-ссылок (`vless://`, `hysteria2://`, `trojan://`, `ss://`).

## Возможности

- **Web UI на `http://jdeck.localhost:17890`** (`http://127.0.0.1:17890`), вшитый в один релизный бинарник (0 МБ RAM, когда вкладка закрыта): дизайн **`Aether Prism`** с тёмной и светлой темой, локальные шрифты `IBM Plex Sans` + `IBM Plex Mono` (без внешних запросов), переключение режимов **`Smart` | `Global`**, выбор подписки, график скорости и свёрнутые по умолчанию логи.
- **Интеграция в рабочий стол Linux (KDE Plasma Wayland / StatusNotifierItem):** нативная HiDPI-иконка в системном трее (`ksni 0.4`, левый клик открывает панель в браузере, правый клик — управление подключением и режимом), ярлык меню `JumbleDeck` и команда `jumble-deck open`.
- **Стандарт заголовков Happ + `x-hwid` (`jd-<uuid>`):** `Profile-Title`, `Subscription-Userinfo` (включая безлимит `total=0`), `Profile-Update-Interval` (автообновление), `Support-Url`, `Profile-Web-Page-Url`, `Announce`/`Announce-Url`, `Sub-Info-*`, `Check-Url-Via-Proxy`, `Subscription-Pin`, `Subscription-Always-Hwid-Enable`, `New-Url`.
- **Поддержка шаблонов Remnawave `XRAY_JSON`** (балансировщики `leastPing`, резервные outbounds, VLESS/Hysteria2) + автоматический фолбэк на парсинг `XRAY_BASE64` с локальными правилами `Smart` (`Bypass RU`) / `Global`.
- **Нативный Linux TUN (`jdeck0`)** силами `Xray-core 26+` с автодетектом DNS (`systemd-resolved` или `TUN :53` под NetworkManager) и устойчивым стартом / suspend-resume через `zbus` (`PrepareForSleep`).
- **Живая телеметрия по SSE:** логи, градиентный график скорости RX/TX и HTTP 204 пинг (маскированный активный Xray JSON доступен через `GET /api/config/active`).

---

## Пошаговая установка (Arch Linux / CachyOS / EndeavourOS / Manjaro)

Просто открывайте терминал и копируйте блоки по очереди — от Шага 1 до Шага 4.

### Шаг 1. Установите ядро Xray

```bash
yay -S --needed xray v2ray-domain-list-community v2ray-geoip xdg-utils
```

> Если у вас установлен `paru` вместо `yay`, замените `yay` на `paru`.

### Шаг 2. Скачайте и установите JumbleDeck с GitHub

Команда сама скачает последний релиз, установит программу, иконки, ярлык в меню приложений и добавит автозапуск:

```bash
bash -c '
set -e
TAG=$(curl -fsSL https://api.github.com/repos/jumble-ai/jumble-deck/releases/latest | grep -m1 "\"tag_name\"" | cut -d\" -f4)
TMP=$(mktemp -d)
trap "rm -rf $TMP" EXIT
curl -fL "https://github.com/jumble-ai/jumble-deck/releases/download/${TAG}/jumble-deck-${TAG}-x86_64-unknown-linux-gnu.tar.gz" | tar -xz -C "$TMP"
DIR="$TMP/jumble-deck-${TAG}-x86_64-unknown-linux-gnu"
install -Dm755 "$DIR/jumble-deck" ~/.local/bin/jumble-deck
sed "s|/usr/bin/jumble-deck|%h/.local/bin/jumble-deck|" "$DIR/deploy/jumble-deck.service" | install -Dm644 /dev/stdin ~/.config/systemd/user/jumble-deck.service
sed "s|^Exec=.*|Exec=$HOME/.local/bin/jumble-deck open|" "$DIR/deploy/jumble-deck.desktop" | install -Dm644 /dev/stdin ~/.local/share/applications/jumble-deck.desktop
install -Dm644 "$DIR/deploy/icons/jumble-deck.png" ~/.local/share/icons/hicolor/512x512/apps/jumble-deck.png
install -Dm644 "$DIR/deploy/icons/jumble-deck-256.png" ~/.local/share/icons/hicolor/256x256/apps/jumble-deck.png
install -Dm644 "$DIR/deploy/icons/jumble-deck-128.png" ~/.local/share/icons/hicolor/128x128/apps/jumble-deck.png
install -Dm644 "$DIR/deploy/icons/jumble-deck-64.png" ~/.local/share/icons/hicolor/64x64/apps/jumble-deck.png
update-desktop-database ~/.local/share/applications 2>/dev/null || true
gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor 2>/dev/null || true
systemctl --user daemon-reload
systemctl --user enable --now jumble-deck.service
echo "Готово! JumbleDeck ${TAG} установлен и запущен."
'
```

### Шаг 3. Разрешите системный VPN (режим TUN)

Введите пароль администратора в появившемся окне:

```bash
pkexec setcap cap_net_admin,cap_net_raw+ep /usr/bin/xray
```

> Если вам нужен только локальный прокси (`SOCKS5 127.0.0.1:10808` / `HTTP 127.0.0.1:10809`), этот шаг можно пропустить. После системного обновления пакета `xray` команду нужно выполнить повторно.

### Шаг 4. Откройте панель и подключитесь

```bash
~/.local/bin/jumble-deck open
```

Также панель открывается кликом по иконке **JumbleDeck** в системном трее, через меню приложений или в браузере по адресу `http://jdeck.localhost:17890`.

В открывшемся окне:
1. Нажмите **«+ Добавить»**, вставьте ссылку подписки и нажмите **«Импорт»**.
2. В блоке **«Система»** выберите **Режим сети → TUN** (для всего трафика системы).
3. Нажмите на нужный сервер — подключение запустится автоматически.

---

## Обновление

Чтобы обновиться до последней версии, просто повторно выполните команду из **Шага 2** и перезапустите сервис:

```bash
systemctl --user restart jumble-deck.service
```

## Удаление

```bash
systemctl --user disable --now jumble-deck.service
rm -f ~/.local/bin/jumble-deck \
      ~/.config/systemd/user/jumble-deck.service \
      ~/.local/share/applications/jumble-deck.desktop \
      ~/.local/share/icons/hicolor/*/apps/jumble-deck.png
systemctl --user daemon-reload
```

*(Ваши подписки и настройки в `~/.config/jumble-deck/` при этом сохранятся; чтобы удалить и их, выполните `rm -rf ~/.config/jumble-deck`.)*

---

## Сборка из исходников и пакет Arch / AUR

Для разработчиков и ручной сборки `makepkg`:

```bash
git clone https://github.com/jumble-ai/jumble-deck.git
cd jumble-deck
cargo test
cd web && npm ci && npm run check && npm run build && cd ..
cargo clippy --all-targets -- -D warnings && cargo build --release
```

Готовые `PKGBUILD` и `.SRCINFO` лежат в `packaging/aur/jumble-deck/` (сборка из исходников) и `packaging/aur/jumble-deck-bin/` (готовый бинарник). Примеры правила polkit для `systemd-resolved` и pacman-хука для `xray` находятся в `deploy/`.

## Разработчик и проекты

Разработано командой **JumbleAI** ([github.com/jumble-ai](https://github.com/jumble-ai)):

- **JumbleAI:** [@JumbleAI](https://t.me/JumbleAI)
- **Jumble VPN:** [@JumbleVPN_bot](https://t.me/JumbleVPN_bot)

## Лицензия

[MIT](LICENSE) © 2026 JumbleAI
