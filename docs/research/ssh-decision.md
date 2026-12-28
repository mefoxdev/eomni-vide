# Решение: как устанавливать SSH-соединения

Дата проверки: 28.12.2026. Пометки: **[стенд]** — проверено на этой машине (OpenSSH 10.6p2, Linux, временный sshd на 127.0.0.1); **[вывод]** — моё заключение, а не цитата источника; **[не проверено]** — подтвердить не удалось.

## Рекомендация

1. **MVP на Linux и macOS: системный OpenSSH.** Одно фоновое мастер-соединение на хост без терминала, вкладки — отдельные `ssh` в PTY через ControlPath. Ключи отдаёт наш ssh-agent в демоне.
2. **Не строить продукт вокруг ControlMaster.** В Win32-OpenSSH его нет. Там, где на сервере стоит наш демон, все потоки (вкладки, файлы, события) надо вести внутри одного `ssh хост наш-демон stdio`. ControlMaster при этом не нужен, поэтому подход годится и для Windows **[вывод]**; Zed работает там так же.
3. **russh отложить, но сразу спрятать транспорт за своим интерфейсом** (`exec`, `pty`, `forward`, `sftp`, `state`). Вероятное место для russh — Windows и хосты без нашего демона.
4. **libssh и libssh2 не брать.**

### Что с гипотезой

| Часть гипотезы | Итог |
|---|---|
| Системный `ssh` в PTY | Подтверждена для Linux; для macOS ожидаемо, но **[не проверено]** |
| Мультиплексирование через ControlMaster | Подтверждена для Linux с оговорками ниже; **опровергнута для Windows** |
| Ключи через свой ssh-agent | Для обычных ключей механизм работает **[стенд, со штатным ssh-agent]**; сертификаты — по коду крейтов; **для FIDO/sk не хватает готового кода** |
| Отложить russh | Подтверждена: 45 бюллетеней безопасности за 2026 год и частые ломающие изменения |

### Условия, без которых схема ломается

- **Мастер запускать отдельно:** `ssh -N -o ControlMaster=yes -o ControlPersist=no -o ControlPath=…`, без терминала, с `SSH_ASKPASS_REQUIRE=force`. Так запросы пароля не попадают в терминал вкладки. Так же делает Zed [Z1].
- **Запретить тихий обход мастера.** Если мастер умер или отказал, `ssh` сам открывает новое соединение со своей аутентификацией. С `-o ProxyCommand=false` у вкладки он вместо этого завершается с кодом 255 **[стенд, случай умершего мастера]**.
- **Учитывать MaxSessions.** По умолчанию 10 сессий на соединение [O4]. Одиннадцатая получила `Session open refused by peer` **[стенд]**. Нужен второй мастер.
- **Агент передавать через `SSH_AUTH_SOCK`, а не только `-o IdentityAgent`.** В 10.6 путь из `-o IdentityAgent` доходил и до промежуточного хоста ProxyJump **[стенд]**. В 10.7 это намеренно убрано [O2, O5]. При этом `IdentityAgent` в конфиге пользователя перекрывает `SSH_AUTH_SOCK` [O3]; это надо обнаруживать через `ssh -G`.
- **ControlPath задавать самим, коротким путём в каталоге с правами 0700.** В 10.7 изменился расчёт `%C` и `%j`, старые сокеты не совпадут [O2]. Мастер ещё дописывает к имени 17 символов [O6], а длина пути к Unix-сокету ограничена.
- **Не использовать `ssh -O proxy`** (см. «Уязвимости»).

## Сравнение

| Критерий | Системный OpenSSH | russh 0.67.1 | libssh / libssh2 через привязки |
|---|---|---|---|
| `~/.ssh/config` | Полностью, включая `Match`, `Include` | `russh-config` понимает 9 параметров; `Match` и `Include` — нет [R4]. Отдельный `ssh2-config` 0.10.0 (MIT) разбирает `Match` и `Include` [C3] | libssh: да, подмножество. libssh2: нет |
| ProxyJump | Да | Собирать самим: канал `direct-tcpip` и `connect_stream` | libssh: с 0.11 [L1]. libssh2: нет |
| known_hosts | Да, плюс `KnownHostsCommand` | Функции проверки и записи есть; решение принимает наш код, по умолчанию отказ | Да |
| FIDO/sk | Да, через `ssh-sk-helper` | Только через внешний агент; сам с токеном не работает **[вывод по коду]** | libssh: с 0.12, но привязка собирает 0.11.4. libssh2: функции `*_sk()` с 1.11.0 |
| Сертификаты OpenSSH | Да | Да; проверка роли host/user исправлена лишь в 0.66.0 | libssh: да. libssh2: частично |
| GSSAPI | Да (обмен ключами через GSSAPI в апстриме не найден) | Есть метод входа, но сам GSSAPI-механизм подключает приложение | libssh: да. libssh2: не заявлен |
| Agent forwarding | Да | Да | Да |
| Проброс портов | `-L`, `-R`, `-D`, Unix-сокеты | TCP и Unix-сокеты; SOCKS писать самим **[вывод]** | Базовые каналы есть |
| SFTP | `sftp`, либо `ssh -s хост sftp` и крейт `openssh-sftp-client` 0.15.12 (MIT) | `russh-sftp` 4.0.0 (Apache-2.0) | Да |
| Несколько каналов на соединение | ControlMaster | Внутри процесса | Внутри процесса |
| Windows | **ControlMaster нет** | Да; есть Pageant и именованные каналы | Да |
| Состояние и ошибки | Код 255 и текст stderr; `ssh -O check`, с 10.3 ещё `-O conninfo` и `-O channels` | Типизированные ошибки и события | Коды ошибок |
| Пароль в своём окне | Через askpass, запрос приходит текстом | Прямые вызовы | Прямые вызовы |
| Кто выпускает исправления | Дистрибутив или ОС | Мы, новой сборкой | Мы, новой сборкой |
| Лицензия | BSD-подобная, отдельный процесс | Apache-2.0 | libssh LGPL-2.1, привязка MIT; libssh2-sys MIT/Apache-2.0 |

### Windows подробнее

- Wiki Win32-OpenSSH относит «Client ControlMaster» к тому, что не работает [W1]. Запросы #405 (2016) и #1328 (2019) открыты [W2, W3].
- Есть открытый, не принятый PR #863 от 14.07.2026. Автор пишет, что код создан ИИ, и советует осторожность [W4]. Рассчитывать на него нельзя.
- Последний выпуск, 10.4.0.0p1-Preview от 20.10.2026, помечен как не готовый к эксплуатации [W5].
- Zed на Windows обходится без мастера: каждая команда — новое соединение, пароль хранится в памяти [Z1].
- Та же wiki называет неработающей и «Authentication forwarding»; насколько это актуально — **[не проверено]**.

### Пароль и ключ хоста в своём интерфейсе

- `SSH_ASKPASS_REQUIRE=force` (с 8.4) направляет в нашу программу все запросы. Но вопрос о ключе хоста и запрос парольной фразы приходят обычным текстом, `SSH_ASKPASS_PROMPT` в обоих случаях не задан **[стенд]**. Различать их пришлось бы по английским фразам.
- **Для ключа хоста лучше `KnownHostsCommand` (с 8.5).** Наша программа получила причину вызова, имя, тип, ключ и отпечаток отдельными аргументами. Её ответ был принят даже при `StrictHostKeyChecking=yes` **[стенд]**.
- Оговорка: команда вызывается несколько раз. В 10.7 добавились вызовы для поиска отозванных ключей, а её сбой стал фатальным [O2]. Диалог надо показывать один раз и запоминать ответ.

## Уязвимости 2026 года

### OpenSSH

- **10.7 вышла сегодня, 28.12.2026.** Главное для нас: use-after-free в клиенте при `-O proxy`, затронуты версии 7.4–10.6. Режим не включён по умолчанию, обычный ControlMaster не затронут [O1]. Номера CVE на странице нет.
- В 10.5 (11.08.2026) исправлен возможный use-after-free в клиенте при добавлении удалённого проброса **через сокет мультиплексирования** [O2]. На странице security его нет, только в release notes.
- В 10.3 и 10.6 ужесточена проверка имён пользователей и хостов в командной строке. Разработчики прямо не советуют отдавать `ssh` недоверенный ввод [O2]. Значит, имена хостов из инвентаря и от агента надо проверять самим и ставить `--` перед адресом.
- Проект предупредил о более частых выпусках. **На этой машине 10.6p2, её стоит обновить.**

### russh

- Последняя версия: **0.67.1 от 22.12.2026**; 0.67.0 отозвана с crates.io [R3].
- За 2026 год в репозитории **45 бюллетеней**: 9 high, 21 medium, 15 low; у 19 нет CVE. Клиентскую сторону затрагивают 22. Все исправлены к 0.67.1. Полный список — в приложении [R1].
- **RustSec покрывает только 6 из 45.** Проверки `cargo audit` недостаточно, нужно следить за GitHub Advisories [R2].
- Для клиента особенно важны: приём сертификата не той роли (исправлено в 0.66.0), отсутствие повторной проверки ключа хоста (0.67.0), вызовы для неоткрытых каналов (0.63.1).
- С апреля вышло больше 30 версий, в 0.66.0 и 0.67.1 есть ломающие изменения. Активная поддержка — плюс, но при таком темпе обновляться пришлось бы раз в одну-две недели.

### libssh и libssh2

- **libssh:** 6 CVE исправлены 10.02.2026 (0.11.4 и 0.12.0), ещё 11 — в июле (0.11.5, 0.12.1; одна доработана в 0.12.2) [L1, L2]. Среди них CVE-2026-59847: незаметная подмена данных при AES-GCM с OpenSSL. Привязка `libssh-rs` 0.3.8 вышла 05.07.2026, до июльских исправлений; в её репозитории вложена 0.11.4 [L3].
- **libssh2:** последний выпуск — 1.11.1 от 16.10.2024. Критическая CVE-2026-55200 и ряд других исправлены только в основной ветке [L4]. В `libssh2-sys` 0.3.4 вложен снимок от 05.11.2026, и четыре проверенных исправления там есть. Но при сборке с системной библиотекой всё зависит от дистрибутива.

## Крейты для ssh-agent

Источники: [C1], [C2].

| Крейт | Версия | Лицензия | Сертификаты | Замечания |
|---|---|---|---|---|
| `ssh-agent-lib` | 0.6.0 (21.05.2026); 0.7.0-rc.0 (21.12.2026) | MIT или Apache-2.0 | Да, есть тесты | Сервер и клиент, Unix-сокеты и именованные каналы Windows, `session-bind`, `restrict-destination`. **Рекомендую** |
| `ssh-key` | 0.7.1 (20.12.2026) | Apache-2.0 или MIT | Разбор, проверка, выпуск | **Подписывать ключами sk не умеет**, только проверяет. В 0.8 снова изменится API |
| `ssh-agent-client-rs` | 1.1.6 (14.12.2026) | MIT или Apache-2.0 | Есть тип в API | Только клиент |
| Агент внутри russh | 0.67.1 | Apache-2.0 | Да | Не советую: в 2026 году подписывал без подтверждения и после блокировки |

- Для управления мастером есть крейт `openssh` 0.11.6 (MIT или Apache-2.0, только Unix): умеет подключаться к готовому сокету. Режим `-O proxy` он не использует. Для вкладок с PTY проще запускать сам `ssh`.
- Протокол агента теперь стандарт: RFC 9987, май 2026 [A1].
- Бюллетеней по `ssh-agent-lib` и `ssh-key` в RustSec и в их репозиториях нет. Но ошибка рекурсии сертификатов, о которой сообщил russh, находилась в `ssh-key` 0.7.0-rc.6 и новее. В исходном коде 0.7.1 вложенные сертификаты уже отклоняются. Стабильный `ssh-agent-lib` 0.6.0 использует ветку `ssh-key` 0.6, для неё russh проблему не подтвердил.
- **FIDO в MVP:** не проводить через наш агент. Оставить `IdentityFile`, тогда OpenSSH сам вызовет `ssh-sk-helper`.
- **Подтверждение подписи:** любая программа пользователя с доступом к сокету может запросить подпись. `ssh` сообщает агенту ключ хоста через `session-bind`; его стоит показывать в запросе подтверждения.

## Подключение к нашему демону без нового порта

**Zed** [Z1, Z2]
1. Запускает системный `ssh`, определяет платформу сервера и ставит туда свой бинарник: скачивает на сервере либо передаёт по sftp/scp.
2. Выполняет через SSH команду `… proxy --identifier …`. Протокол идёт по её stdin и stdout.
3. Эта команда соединяется с фоновым процессом через Unix-сокеты на сервере. Процесс переживает обрыв, клиент возвращается с `--reconnect`.

**VS Code** [V1, V2]
1. Ставит сервер от имени вошедшего пользователя.
2. Сервер слушает случайный TCP-порт на localhost, порт пробрасывается через SSH. На Linux и macOS можно перейти на Unix-сокет.
3. Нужен `AllowTcpForwarding yes`.

**Нам подходит вариант Zed** **[вывод]**:
- Демон слушает только Unix-сокет и проверяет пользователя по учётным данным сокета.
- Клиент запускает `ssh -T хост наш-демон stdio`; эта команда лишь соединяет stdio с сокетом.
- Внутри — свой протокол с кадрами, номерами потоков, версией и переподключением.
- Проброс портов на сервере не требуется. TCP на localhost хуже: к нему могут подключиться другие пользователи сервера.
- Запасной путь: проброс Unix-сокета через `ssh -L` работает **[стенд]**, но его может запретить `AllowStreamLocalForwarding`.
- Не сработает при `ForceCommand` и на сетевом оборудовании. Там остаётся обычный терминал.

## Лицензии

- Apache-2.0 совместима с GPLv3 [G1]; условия AGPLv3 по существу те же с дополнением в разделе 13. Код russh можно включать в проект AGPL-3.0-or-later с сохранением уведомлений **[вывод]**.
- MIT, BSD и ISC (в том числе `ring`, `aws-lc-rs`) препятствий не создают. LGPL-2.1 совместима с GPLv3 [G1].
- Запуск системного `ssh` отдельным процессом обязательств не добавляет. Это не юридическая консультация.

## Риски

| Риск | Последствие | Что делать |
|---|---|---|
| Нет ControlMaster на Windows | Каждая вкладка — новый вход и новый 2FA | Потоки внутри одного `ssh` к демону; для остальных хостов — russh |
| Умер мастер | Закрываются все вкладки: 10 из 10 **[стенд]** | Держать сеансы в демоне на сервере; keepalive |
| Поведение OpenSSH меняется между версиями | Ломаются агент, сокеты, проверка ключа | Тесты на нескольких версиях; минимум 8.5; проверка `ssh -V` |
| Тексты запросов меняются | Неверный диалог | `KnownHostsCommand`; неизвестный запрос показывать дословно |
| FIDO через свой агент | Ключ не работает | `IdentityFile`; позже libfido2 или `ssh-sk-helper` |
| Утечка доступа к сокету агента или мастера | Вход от имени пользователя | Каталог 0700, подтверждение, срок жизни ключей, без agent forwarding по умолчанию |
| Подстановка опций через имя хоста | Запуск чужой команды | Строгая проверка, `--`, запуск без оболочки |

**Когда пересмотреть решение:** Windows переезжает в MVP; основная масса хостов — без нашего демона и с 2FA; требуется работа без установленного `ssh`; russh несколько месяцев подряд обходится без серьёзных бюллетеней.

## Что не проверено

- macOS и Windows на практике; какая версия OpenSSH идёт в составе этих систем.
- Поведение 10.7: выводы сделаны по release notes и исходному коду, стенд был на 10.6p2.
- FIDO-токен, GSSAPI, сертификаты и SFTP через мастер на стенде.
- Крейты не собирались: Rust на машине не установлен.
- Подробности части CVE libssh2: страница NVD не открылась, использованы oss-security, Ubuntu и история репозитория.

## Источники

- [O1] https://www.openssh.com/security.html
- [O2] https://www.openssh.com/releasenotes.html (10.3–10.7)
- [O3] https://man.openbsd.org/ssh_config, https://man.openbsd.org/ssh (читал исходники страниц в openssh-portable)
- [O4] https://man.openbsd.org/sshd_config
- [O5] https://github.com/openssh/openssh-portable/blob/master/ssh.c (сравнил с тегом V_10_6_P1)
- [O6] https://github.com/openssh/openssh-portable/blob/master/mux.c, https://github.com/openssh/openssh-portable/blob/master/PROTOCOL.mux
- [W1] https://github.com/PowerShell/Win32-OpenSSH/wiki/Project-Scope
- [W2] https://github.com/PowerShell/Win32-OpenSSH/issues/405
- [W3] https://github.com/PowerShell/Win32-OpenSSH/issues/1328
- [W4] https://github.com/PowerShell/openssh-portable/pull/863
- [W5] https://github.com/PowerShell/Win32-OpenSSH/releases
- [R1] https://github.com/Eugeny/russh/security/advisories
- [R2] https://github.com/rustsec/advisory-db/tree/main/crates/russh
- [R3] https://crates.io/crates/russh, https://github.com/Eugeny/russh/releases
- [R4] https://github.com/Eugeny/russh/blob/main/russh-config/src/lib.rs
- [C1] https://crates.io/crates/ssh-agent-lib, https://github.com/wiktor-k/ssh-agent-lib
- [C2] https://crates.io/crates/ssh-key, https://github.com/RustCrypto/SSH
- [C3] https://github.com/veeso/ssh2-config
- [A1] https://www.rfc-editor.org/rfc/rfc9987.html
- [L1] https://gitlab.com/libssh/libssh-mirror/-/blob/master/CHANGELOG
- [L2] https://www.libssh.org/security/advisories/, https://www.libssh.org/
- [L3] https://github.com/wez/libssh-rs
- [L4] https://openwall.com/lists/oss-security/2026/06/23/10, https://github.com/libssh2/libssh2/releases, https://ubuntu.com/security/notices/USN-8799-1
- [Z1] https://github.com/zed-industries/zed/blob/main/crates/remote/src/transport/ssh.rs
- [Z2] https://github.com/zed-industries/zed/blob/main/docs/src/remote-development.md, https://github.com/zed-industries/zed/blob/main/crates/remote_server/src/server.rs
- [V1] https://code.visualstudio.com/docs/remote/troubleshooting
- [V2] https://code.visualstudio.com/docs/remote/faq
- [G1] https://www.gnu.org/licenses/license-list.html

## Приложение: бюллетени russh

Диапазоны приведены так, как их опубликовал проект; местами они противоречивы (например, 0.63.0 указана и затронутой, и исправленной). Исправления «0.67.0» брать в 0.67.1. «Агент» — сервер ssh-agent внутри russh.

| Опубликовано | CVE | GHSA | Важность | Сторона | Суть | Затронуты | Исправлено | RustSec |
|---|---|---|---|---|---|---|---|---|
| 2023-03-16 | CVE-2023-28113 | [cqvm-j2r2-hwpg](https://github.com/Eugeny/russh/security/advisories/GHSA-cqvm-j2r2-hwpg) | medium | клиент и сервер | небезопасные ключи Диффи — Хеллмана | `0.34.0,0.36.1` | `0.36.2,0.37.1` | — |
| 2023-12-18 | CVE-2023-48795 | [45x7-px36-x8w8](https://github.com/Eugeny/russh/security/advisories/GHSA-45x7-px36-x8w8) | medium | клиент и сервер | Terrapin | `<=0.40.1` | `0.40.2` | — |
| 2024-08-14 | CVE-2024-43410 | [vgvv-x7xg-6cqg](https://github.com/Eugeny/russh/security/advisories/GHSA-vgvv-x7xg-6cqg) | high | сервер | выделение памяти по длине пакета | `<=0.44.0` | `0.44.1` | 2024-0450 |
| 2025-08-04 | CVE-2025-54804 | [h5rc-j5f5-3gcm](https://github.com/Eugeny/russh/security/advisories/GHSA-h5rc-j5f5-3gcm) | medium | клиент и сервер | переполнение окна канала | `<0.54.1` | `0.54.1` | — |
| 2026-04-20 | CVE-2026-42189 | [f5v4-2wr6-hqmg](https://github.com/Eugeny/russh/security/advisories/GHSA-f5v4-2wr6-hqmg) | high | сервер | память: число ответов keyboard-interactive, до входа | `<=0.58.0` | `0.60.1` | 2026-0496 |
| 2026-05-15 | CVE-2026-46673 | [g9f8-wqj9-fjw5](https://github.com/Eugeny/russh/security/advisories/GHSA-g9f8-wqj9-fjw5) | high | агент; до 0.58 и сеть | непроверенное выделение в CryptoVec | russh-cryptovec `<=0.60.2`; russh `<=0.60.2` | russh-cryptovec `0.60.3`; russh `0.60.3` | 2026-0153, 2026-0154 |
| 2026-05-20 | CVE-2026-46705 | [hpv4-5h6f-wqr3](https://github.com/Eugeny/russh/security/advisories/GHSA-hpv4-5h6f-wqr3) | medium | сервер | состояние входа не сбрасывается при смене пользователя | `>=0.34.0-beta.1,<0.61.0` | `0.61.0` | — |
| 2026-05-20 | CVE-2026-48107 | [g9g7-5cgw-6v28](https://github.com/Eugeny/russh/security/advisories/GHSA-g9g7-5cgw-6v28) | medium | клиент | число запросов keyboard-interactive | `>=0.37.0,<0.61.0` | `0.61.0` | — |
| 2026-05-20 | CVE-2026-48108 | [76r6-x97p-67vr](https://github.com/Eugeny/russh/security/advisories/GHSA-76r6-x97p-67vr) | medium | сервер | разбор строки идентификации без лимита | `>=0.34.0-beta.1,0.61.0` | `0.61.0` | — |
| 2026-05-20 | CVE-2026-48110 | [4r3c-5hpg-58qr](https://github.com/Eugeny/russh/security/advisories/GHSA-4r3c-5hpg-58qr) | high | клиент и сервер | память выделяется до проверки размера полей | `>=0.34.0,<0.61.0` | `0.61.0` | 2026-0494 |
| 2026-05-23 | CVE-2026-46702 | [wwx6-x28x-8259](https://github.com/Eugeny/russh/security/advisories/GHSA-wwx6-x28x-8259) | high | клиент и сервер | распакованный пакет без лимита, при сжатии | `>=0.34.0,<0.61.1` | `0.61.1` | 2026-0493 |
| 2026-07-22 | CVE-2026-73430 | [5xvq-cp9x-6p6r](https://github.com/Eugeny/russh/security/advisories/GHSA-5xvq-cp9x-6p6r) | medium | сервер | паника до входа: нулевой ключ Curve25519 | `<=0.62.3` | `0.62.4` | — |
| 2026-07-22 | CVE-2026-73489 | [cqjc-rmpq-xprq](https://github.com/Eugeny/russh/security/advisories/GHSA-cqjc-rmpq-xprq) | medium | сервер | паника после входа: длинный pty-req | `<=0.62.3` | `0.62.4` | — |
| 2026-07-22 | CVE-2026-73429 | [g9hv-x236-4qp3](https://github.com/Eugeny/russh/security/advisories/GHSA-g9hv-x236-4qp3) | medium | клиент | паника до входа: длина ключа X25519 | `<=0.62.3` | `0.62.4` | — |
| 2026-07-31 | CVE-2026-68930 | [m65r-rprj-r5rg](https://github.com/Eugeny/russh/security/advisories/GHSA-m65r-rprj-r5rg) | medium | сервер | обработчики канала без открытого канала | `<=0.62.4` | `0.62.5` | — |
| 2026-08-11 | CVE-2026-102825 | [g6xm-f9xp-qq35](https://github.com/Eugeny/russh/security/advisories/GHSA-g6xm-f9xp-qq35) | low | сервер | не действует лимит попыток входа | `<=0.62.5` | `0.62.6` | — |
| 2026-08-21 | CVE-2026-102824 | [w3jg-pjxf-73p4](https://github.com/Eugeny/russh/security/advisories/GHSA-w3jg-pjxf-73p4) | medium | клиент и сервер | нет проверки нулевой точки в гибриде ML-KEM | `<=0.63.0` | `0.63.0` | — |
| 2026-08-23 | CVE-2026-102823 | [47hw-gvq5-r2gm](https://github.com/Eugeny/russh/security/advisories/GHSA-47hw-gvq5-r2gm) | high | клиент | обработчики для каналов, которые клиент не открывал | `<=0.63.0` | `0.63.1` | 2026-0492 |
| 2026-08-23 | CVE-2026-102822 | [p8qx-h547-fjw9](https://github.com/Eugeny/russh/security/advisories/GHSA-p8qx-h547-fjw9) | low | клиент и сервер | паника при mac=none с CTR/CBC | `<=0.63.0` | `0.63.1` | — |
| 2026-09-03 | CVE-2026-102820 | [g4mp-vgx3-xrvm](https://github.com/Eugeny/russh/security/advisories/GHSA-g4mp-vgx3-xrvm) | medium | клиент, Windows | чтение за границей из Pageant | pageant `<=0.2.2` | pageant `0.2.3` | — |
| 2026-09-03 | CVE-2026-102821 | [35g8-35p8-c8fw](https://github.com/Eugeny/russh/security/advisories/GHSA-35g8-35p8-c8fw) | medium | сервер | память: поток CHANNEL_OPEN при смене ключей | `<=0.63.1` | `0.63.2` | — |
| 2026-10-04 | CVE-2026-111062 | [j7h2-66j4-ghjf](https://github.com/Eugeny/russh/security/advisories/GHSA-j7h2-66j4-ghjf) | low | сервер | алгоритм подписи не совпадает с заявленным | `>0.34.0-beta.1,<0.64.0` | `0.64.0` | — |
| 2026-10-05 | CVE-2026-111061 | [4wc5-f2rc-q74m](https://github.com/Eugeny/russh/security/advisories/GHSA-4wc5-f2rc-q74m) | medium | агент | память: записи ограничений | `<=0.64.0` | `0.64.1` | — |
| 2026-10-25 | CVE-2026-116696 | [9wfm-jcj8-jfv9](https://github.com/Eugeny/russh/security/advisories/GHSA-9wfm-jcj8-jfv9) | low | агент | память: повтор CONSTRAIN_CONFIRM | `<0.65` | `0.65` | — |
| 2026-10-25 | CVE-2026-116773 | [4p9f-7p9m-5vfg](https://github.com/Eugeny/russh/security/advisories/GHSA-4p9f-7p9m-5vfg) | medium | клиент | память: пакеты EXT_INFO | `<0.65` | `0.65` | — |
| 2026-10-25 | CVE-2026-116774 | [fw5c-8223-6h42](https://github.com/Eugeny/russh/security/advisories/GHSA-fw5c-8223-6h42) | medium | клиент и сервер | вечное зависание записи при размере пакета 0 | `>=0.60.0,<=0.64.1` | `0.65` | — |
| 2026-10-25 | CVE-2026-116775 | [662x-8wvj-2276](https://github.com/Eugeny/russh/security/advisories/GHSA-662x-8wvj-2276) | low | клиент, Windows | память: длина кадра Pageant | pageant `>=0.2.0,<=0.2.4` | pageant `0.2.5` | — |
| 2026-10-25 | CVE-2026-116794 | [vp5q-ff62-jwqv](https://github.com/Eugeny/russh/security/advisories/GHSA-vp5q-ff62-jwqv) | high | агент | подпись без требуемого подтверждения | `<0.65` | `0.65` | 2026-0495 |
| 2026-10-25 | нет | [3hm4-p7h4-rvwp](https://github.com/Eugeny/russh/security/advisories/GHSA-3hm4-p7h4-rvwp) | high | клиент и сервер | переполнение стека вложенными сертификатами | `<0.65` | `0.65` | — |
| 2026-11-03 | CVE-2026-128087 | [9264-jvgf-6w2f](https://github.com/Eugeny/russh/security/advisories/GHSA-9264-jvgf-6w2f) | low | клиент | kex_done вызывается до проверки ключа хоста | `>=0.55.0,<0.65.1` | `0.65.1` | — |
| 2026-11-03 | CVE-2026-128088 | [736f-c93q-9fwx](https://github.com/Eugeny/russh/security/advisories/GHSA-736f-c93q-9fwx) | low | агент | подпись после блокировки | `0.65.0` | `0.65.1` | — |
| 2026-11-21 | нет | [xm3f-jwj9-3x8m](https://github.com/Eugeny/russh/security/advisories/GHSA-xm3f-jwj9-3x8m) | medium | клиент (russh-config) | инъекция через имя хоста в ProxyCommand | russh-config `<=0.58.0` | russh-config `0.65.3` | — |
| 2026-11-21 | нет | [vfx7-2c3m-7fq5](https://github.com/Eugeny/russh/security/advisories/GHSA-vfx7-2c3m-7fq5) | low | агент | утечка таймеров | `<=0.65.2` | `0.65.3` | — |
| 2026-11-21 | нет | [ppq4-8rhp-9xrq](https://github.com/Eugeny/russh/security/advisories/GHSA-ppq4-8rhp-9xrq) | medium | клиент | неограниченная очередь ответов | `<=0.65.2` | `0.65.3` | — |
| 2026-11-21 | нет | [66vf-xq4p-pg7q](https://github.com/Eugeny/russh/security/advisories/GHSA-66vf-xq4p-pg7q) | low | клиент | ключ хоста не того алгоритма | `<=0.65.2` | `0.65.3` | — |
| 2026-11-21 | нет | [v3vc-7662-5hv7](https://github.com/Eugeny/russh/security/advisories/GHSA-v3vc-7662-5hv7) | low | агент | подпись после блокировки, неполное исправление | `<=0.65.2` | `0.65.3` | — |
| 2026-11-21 | нет | [m6v5-wqxv-mffh](https://github.com/Eugeny/russh/security/advisories/GHSA-m6v5-wqxv-mffh) | medium | сервер | обработчики после закрытия канала | `<=0.65.3` | `0.65.4` | — |
| 2026-11-21 | нет | [7qgr-cjxw-6vjf](https://github.com/Eugeny/russh/security/advisories/GHSA-7qgr-cjxw-6vjf) | low | клиент | подтверждение неожидаемых каналов | `<=0.65.3` | `0.65.4` | — |
| 2026-12-04 | нет | [x28r-6p66-v6mv](https://github.com/Eugeny/russh/security/advisories/GHSA-x28r-6p66-v6mv) | low | агент | LOCK с пустым паролем не блокирует | `<=0.65.4` | `0.66.0` | — |
| 2026-12-04 | нет | [x27v-4rm5-89m6](https://github.com/Eugeny/russh/security/advisories/GHSA-x27v-4rm5-89m6) | high | клиент и сервер | не проверяется роль сертификата | `<=0.65.4` | `0.66.0` | — |
| 2026-12-22 | нет | [3fp6-2rcf-ph5j](https://github.com/Eugeny/russh/security/advisories/GHSA-3fp6-2rcf-ph5j) | low | сервер | нет лимита каналов | `<0.67.0` | `0.67.0` | — |
| 2026-12-22 | нет | [p6g7-g6hw-gpm6](https://github.com/Eugeny/russh/security/advisories/GHSA-p6g7-g6hw-gpm6) | medium | сервер | нагрузка на CPU от групп DH до входа | `<0.67.0` | `0.67.0` | — |
| 2026-12-22 | нет | [2g9f-8rqf-xc75](https://github.com/Eugeny/russh/security/advisories/GHSA-2g9f-8rqf-xc75) | low | клиент | ключ хоста не перепроверяется при смене ключей | `<0.67.0` | `0.67.0` | — |
| 2026-12-22 | нет | [h769-3ghw-f874](https://github.com/Eugeny/russh/security/advisories/GHSA-h769-3ghw-f874) | medium | сервер | смена ключей до входа без лимита | `<0.67.0` | `0.67.0` | — |
| 2026-12-22 | нет | [q782-5534-g9rm](https://github.com/Eugeny/russh/security/advisories/GHSA-q782-5534-g9rm) | low | клиент (russh-config) | повторная подстановка в ProxyCommand | russh-config `<=0.67.0` | russh-config `0.67.0` | — |
| 2026-12-22 | нет | [c6fw-gjqj-hgrh](https://github.com/Eugeny/russh/security/advisories/GHSA-c6fw-gjqj-hgrh) | high | сервер | падение accept() без дескрипторов | `<0.67.0` | `0.67.0` | — |
| 2026-12-22 | нет | [hh72-x7wx-rm77](https://github.com/Eugeny/russh/security/advisories/GHSA-hh72-x7wx-rm77) | medium | сервер | CHANNEL_OPEN при смене ключей, неполное исправление | `>=0.63.2,<=0.66.0` | `0.67.0` | — |
| 2026-12-22 | нет | [m769-ww2m-fh88](https://github.com/Eugeny/russh/security/advisories/GHSA-m769-ww2m-fh88) | medium | клиент | память: сервер открывает каналы | `<=0.66.0` | `0.67.0` | — |
| 2026-12-22 | нет | [m368-c43x-645j](https://github.com/Eugeny/russh/security/advisories/GHSA-m368-c43x-645j) | medium | клиент | очередь ответов GSSAPI | `>=0.62.7,<0.67.0` | `0.67.0` | — |
