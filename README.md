# EoMNI ViDE

Коротко **Omni**. Полное имя: *environment of management network infrastructure*.

Платформа для администрирования серверов, инфраструктуры и распределённых систем: терминал, список серверов, хранилище секретов и агент Find. Агент ставится отдельно, и всё остальное работает без него.

Приложение одно, команды в нём две:

- **`omni`** — сама платформа, работает в терминале. Лучше всего в omniterm, но и в любом другом с теми же функциями.
- **`term`** — терминал omniterm, окно для Wayland. Если имя `term` уже занято, команда называется `omniterm`. Терминалу omni не нужен.

**Состояние:** прототип. В omniterm есть вкладки, в omni список сессий и вкладки с несколькими терминалами. Оболочки работают в фоновом демоне и переживают закрытие и падение окна. Серверов и хранилища ещё нет, агент [проектируется](https://github.com/mefoxdev/find). IDE будет отдельной программой.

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
| [install.sh](install.sh) | Установка и удаление |
| [dist.sh](dist.sh) | Сборка архивов для выпуска, её же запускает GitHub Actions |

## Установка

Linux на x86_64, sudo не нужен:

```sh
curl -fsSL https://raw.githubusercontent.com/mefoxdev/eomni-vide/main/install.sh | sh
```

Если нет curl:

```sh
wget -qO- https://raw.githubusercontent.com/mefoxdev/eomni-vide/main/install.sh | sh
```

Скрипт скачает последний [выпуск](https://github.com/mefoxdev/eomni-vide/releases), сверит контрольную сумму и поставит `omni`, `omniterm` и `term` в `~/.local/bin`, а omniterm добавит в меню программ. Та же команда обновляет. Чужие файлы и настройки оболочки он не трогает, а `term` добавляет, только если такой команды ещё нет.

Ключи пишут после `sh -s --`, например для сервера, где окно не нужно:

```sh
curl -fsSL https://raw.githubusercontent.com/mefoxdev/eomni-vide/main/install.sh | sh -s -- --only-omni
```

| Ключ | Переменная | Что делает |
|---|---|---|
| `--only-omni` | | Только omni, без терминала omniterm |
| `--version 0.1.0` | `OMNI_VERSION` | Ставит этот выпуск, а не последний |
| `--prefix ПАПКА` | `OMNI_PREFIX` | Ставит в `ПАПКА/bin` вместо `~/.local/bin` |
| `--remove` | | Удаляет установленное |

**Что нужно системе.** omni работает в любом Linux на x86_64. omniterm нужны Wayland, видеокарта с Vulkan, glibc 2.28 или новее, libxkbcommon и fontconfig.

**Чему вы доверяете.** Контрольная сумма лежит в том же выпуске, что и программы. Она защищает от порчи при скачивании, но не от того, кто подменит весь выпуск. Подписи у выпусков пока нет.

Агент ставится отдельно, командой `omni install find`. Его сборок пока нет, и команда об этом скажет.

### Из исходников

Нужны последний стабильный Rust, компиляторы C и C++, `pkg-config` и заголовки fontconfig, wayland и libxkbcommon. Ключи и правила те же.

```sh
git clone https://github.com/mefoxdev/eomni-vide
cd eomni-vide
./install.sh --source
```

## Использование

```sh
term -e omni
```

Так omni откроется в своём окне, а `omni` — в любом терминале, где вы уже работаете. Все команды собраны в меню на Ctrl+Space, клавишу можно [сменить](docs/architecture.md#клавиша-меню). Ключ `-c` включает режим для самых простых терминалов.

Внутри omni `term` открывает терминал рядом, а `term --vdouble` и `term --hdouble` — сразу два. Снаружи это окно терминала. `term --help` расскажет про то место, где вы его вызвали.

Шрифт окна задаётся так: `term --font "FiraCode Nerd Font" --font-size 15`. Сочетания клавиш перечислены в [architecture.md](docs/architecture.md#omniterm).

Чтобы завершить оболочку, выйдите из неё или закройте вкладку omniterm: закрытое окно её не завершает.

## Разработка

```sh
cargo test --workspace
cargo build --release
```

Для всего, кроме omniterm, библиотеки окна не нужны: `cargo test --workspace --exclude omniterm`, `cargo build --release -p omni`.

## Лицензия

[AGPL-3.0-or-later](LICENSE).
