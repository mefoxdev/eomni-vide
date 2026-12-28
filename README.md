# EoMNI ViDE

Коротко **Omni**. Полное имя: *environment of management network infrastructure*.

Платформа для администрирования серверов, инфраструктуры и распределённых систем: терминал, список серверов, редактор, хранилище секретов и агент. Состоит из настольного приложения и демона. Агента можно полностью выключить, всё остальное продолжит работать.

**Состояние:** начало разработки, пользоваться пока нечем. Есть каркас и описание устройства. Код ещё ни разу не собирался.

## Что где

| Путь | Что это |
|---|---|
| `crates/omni-term` | Ядро терминала. Не знает об окнах, PTY и сети |
| `crates/omni-proto` | Протокол между приложением и демоном, набор действий |
| `crates/omni-daemon` | Демон `omnid` |
| `crates/omni-app` | Приложение `omni` на GPUI |
| [docs/architecture.md](docs/architecture.md) | Устройство, границы доверия, решения и открытые вопросы |
| [docs/research](docs/research) | Исследования с источниками |

## Сборка

Нужны Linux, последний стабильный Rust, компилятор C, `pkg-config` и заголовки fontconfig, wayland и libxkbcommon.

```sh
cargo test --workspace
cargo run -p omni-app
```

Ядро, протокол и демон собираются без библиотек окна: `cargo test -p omni-term -p omni-proto -p omni-daemon`.

## Лицензия

[AGPL-3.0-or-later](LICENSE).
