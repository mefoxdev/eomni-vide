# EoMNI ViDE

Коротко **Omni**. Полное имя: *environment of management network infrastructure*.

Платформа для администрирования серверов, инфраструктуры и распределённых систем: терминал, список серверов, хранилище секретов и агент Videops (имя рабочее). Агента можно полностью выключить, всё остальное продолжит работать.

Программы две:

- **omniterm** — терминал, окно для Wayland. Самостоятельный: Omni для него не нужен.
- **omni** — сама платформа, работает в терминале. Лучше всего в omniterm, но и в любом другом с теми же функциями.

**Состояние:** прототип. В omniterm есть вкладки, в omni список сессий, вкладки с несколькими терминалами и место для агента. Оболочки работают в фоновом демоне и переживают закрытие и падение окна. Серверов, хранилища и агента ещё нет. IDE будет отдельной программой.

## Что где

| Путь | Что это |
|---|---|
| `crates/omniterm` | Терминал на GPUI |
| `crates/omni` | Omni в терминале |
| `crates/omni-tui` | Ввод, вывод и виджеты для omni поверх `ratatui-core` |
| `crates/omni-term` | Ядро терминала, общее для обеих программ. Не знает об окнах, PTY и сети |
| `crates/omni-daemon` | Демон `omnid`: держит сессии. Там же клиент к нему |
| `crates/omni-proto` | Протокол демона, набор действий |
| [docs/architecture.md](docs/architecture.md) | Устройство, границы доверия, решения и открытые вопросы |
| [docs/research](docs/research) | Исследования с источниками |

## Сборка

Нужны Linux, последний стабильный Rust, компилятор C, `pkg-config` и заголовки fontconfig, wayland и libxkbcommon. Окно проверено с Vulkan на видеокарте AMD.

```sh
cargo test --workspace
cargo build --release
target/release/omniterm
```

Omni запускается командой `target/release/omni` в любом терминале. Сразу в своём окне: `target/release/omniterm -e "$PWD/target/release/omni"`. В omni все команды собраны в меню на Ctrl+Space, клавишу можно [сменить](docs/architecture.md#клавиша-меню). Команда `term` в его оболочках открывает терминалы рядом, `term --help` расскажет подробнее. Ключ `-c` включает режим для самых простых терминалов.

Шрифт omniterm задаётся так: `omniterm --font "FiraCode Nerd Font" --font-size 15`. Остальные ключи покажет `--help`, сочетания клавиш перечислены в [architecture.md](docs/architecture.md#omniterm).

Чтобы завершить оболочку, выйдите из неё или закройте вкладку omniterm: закрытое окно её не завершает.

Всё, кроме omniterm, собирается без библиотек окна: `cargo test --workspace --exclude omniterm`.

## Лицензия

[AGPL-3.0-or-later](LICENSE).
