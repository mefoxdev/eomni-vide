# EoMNI ViDE

Коротко **Omni**. Полное имя: *environment of management network infrastructure*.

Платформа для администрирования серверов, инфраструктуры и распределённых систем: терминал, список серверов, редактор, хранилище секретов и агент. Состоит из настольного приложения и демона. Агента можно полностью выключить, всё остальное продолжит работать.

**Состояние:** прототип. Открывается одно окно с терминалом и рабочей оболочкой на Wayland. Вкладок, серверов, хранилища, редактора и агента ещё нет.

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

Нужны Linux, последний стабильный Rust, компилятор C, `pkg-config` и заголовки fontconfig, wayland и libxkbcommon. Окно проверено с Vulkan на видеокарте AMD.

```sh
cargo test --workspace
cargo run --release -p omni-app
```

Шрифт задаётся так: `omni --font "FiraCode Nerd Font" --font-size 15`. Остальные ключи покажет `omni --help`.

Ядро, протокол и демон собираются без библиотек окна: `cargo test -p omni-term -p omni-proto -p omni-daemon`.

## Лицензия

[AGPL-3.0-or-later](LICENSE).
