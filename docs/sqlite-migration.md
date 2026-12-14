# Переход на SQLite перед Windows-релизом

Пользователь согласовал SQLite вместо PostgreSQL. Цель — отдельный файл БД рядом с `ainbox.exe`, без отдельного сервера БД. База не встраивается в исполняемый файл. Это **не означает**, что уже работающий процесс или все адаптеры переведены на SQLite.

Путь будущего runtime определяется каталогом исполняемого файла, не текущим рабочим каталогом. Каталог приложения должен быть доступен пользователю на запись без запуска от администратора, в том числе для создания WAL/SHM. Установщик должен учитывать это размещение; удаление приложения не должно удалять БД. Секреты остаются в защищённом хранилище ОС и не становятся переносимыми вместе с файлом БД. Это требование к будущему runtime/установщику, а не уже реализованный выбор пути.

## Первый шаг: файловая основа

`src/sqlite.rs` открывает только абсолютный локальный путь. Сначала проверяется `application_id` и отсутствие чужой схемы; неподходящий файл не переводится в WAL и не мигрируется. Новый файл получает идентификатор AInbox, миграции применяются под внешней `BEGIN IMMEDIATE` транзакцией. Проверяются migration checksums, более новая неизвестная migration не игнорируется.

SQLx 0.9.1 использует bundled SQLite: отдельные SQLite CLI/DLL/сервер для этой основы не требуются. Настройки соединений — WAL, `synchronous=FULL`, foreign keys, busy timeout 5 сек. Требуется SQLite >=3.51.3 с исправлением WAL-reset corruption bug. `INTEGER PRIMARY KEY AUTOINCREMENT` не допускает повторного использования удалённого максимального ID за курсором.

Первая SQLite migration содержит consumers, notifications и notification_outbox с FK и проверками типов. Исходная migration не переписывается; следующая расширяет существующий файл без сброса данных.

## Второй шаг: прикладной Inbox API

`SqliteInbox` реализует существующий `InboxRepository`: создание/отзыв consumer keys, авторизацию по хешу, публикацию/чтение уведомлений, общую отметку прочтения и publisher-owned choice/text requests с ответами, resolve и cancel. DTO, права и HTTP routes не меняются. Точные повторы не создают новую доставку; другая информация с прежним externalId или другой ответ дают конфликт.

Write-операции используют SQLx `BEGIN IMMEDIATE` до чтения текущего состояния. Notification, outbox и choice/text сохраняются одной транзакцией; новый текстовый ответ/прочтение сохраняет необходимый cleanup request в том же commit. Прежние read/answered не создают cleanup задним числом. Отменённые и завершённые обращения исключаются из активной выдачи, история остаётся. Ответ `answered` не означает, что workflow уже применил его.

Дополнительная migration `202612080001_inbox_requests.sql` добавляет choice/text, lifecycle-поля notification/outbox и durable cleanup admission. Наличие этих полей **не означает перенос** native completion collector, questions/permissions, Telegram/VK settings, screenshots и delivery/cleanup worker. Они пока используют PostgreSQL; SQLite adapter ещё не подключён к production CLI/serve. Частичный runtime вместо существующего приложения не включается.

Сценарий `tests/inbox_sqlite.rs` поднимает настоящий loopback consumer HTTP API с файловым SQLite adapter, без PostgreSQL. Отдельная проверка не заменяет production startup/Telegram E2E; выбор файла рядом с exe и переключение рабочего экземпляра остаются следующими шагами.

## Сохранность и ограничения

- Прежние PostgreSQL данные/роли/подключения не читаются для импорта, не меняются и не удаляются. Перенос данных требует отдельного согласования.
- Секреты адаптеров по-прежнему принадлежат Windows Credential Manager, не открытым полям SQLite.
- WAL может создавать рядом `-wal` и `-shm`: «одна файловая БД» не означает отсутствие sidecar-файлов. Нельзя делать online backup простым копированием только `.sqlite3`.
- Online backup/restore, защита каталога runtime и единственный delivery worker будут перенесены/проверены отдельными шагами. SQL transaction lock не выдаётся за замену PostgreSQL advisory lock на всё время исполнения внешних действий.
- UNC/device paths отклоняются. Для runtime требуется локальный диск, не сетевая/синхронизируемая папка.

## Проверка

Тесты — `src/sqlite/tests.rs` и `tests/inbox_sqlite.rs`; реальные файлы с пробелами/Unicode находятся под `artifacts/sqlite-files/` и `artifacts/sqlite-api/` (не in-memory). Проверяются pragmas всех pool connections, миграции/reopen, FK/rollback/outbox, последовательность writers при независимом reader, concurrent initialization, отсутствие изменений чужого файла и отказ от неизвестной будущей миграции. Новые API-проверки охватывают права/владельца, идемпотентность, общую отметку прочтения, конфликты ответов, отмену, историю, revoke/reopen, конкуренцию независимых файловых pools и rollback при отказе outbox/request/cleanup.

Отдельный дочерний тест фиксирует транзакцию, начинает вторую и вызывает `process::exit` без Drop/close. Родитель открывает тот же файл и проверяет сохранность committed notification/outbox и отсутствие незавершённой записи. Это тест аварийного завершения процесса, не имитация внезапного отключения питания.

Первоначальная файловая основа (ITR-001) прошла fmt, clippy и обычные тесты, включая все 7 исходных SQLite проверок и дочерний crash fixture. PostgreSQL/live opt-in проверки не запускались. Чужие SQLite файлы, в том числе с именами таблиц вида sqliteXnotes, отклонены без изменения содержимого. Это исторический результат, не подтверждение нового ITR-002.

ITR-002 пока **не проверен**: собственные SQLite-файлы проходят rustfmt, но общий fmt остановлен на не изменявшихся PostgreSQL/Telegram screenshot-файлах ((internal report)). Две независимые диагностические сборки остановлены Kaspersky на `parking_lot_core` build-script с детектом `HEUR:Trojan.Win32.Sdum.gen` (подтверждён Windows event log; (internal report)). Clippy до AInbox и новые runtime-тесты не дошли. Ложное срабатывание не установлено, защиту не обходили; следующий запуск проверки — после согласованного разбирательства блокировки. Рабочий экземпляр остаётся PostgreSQL.

Согласованная read-only проверка ITR-003 подтвердила совпадение Cargo.lock, свежего опубликованного архива, Cargo cache и всех 24 локальных файлов `parking_lot_core`; build.rs совпал с upstream. Receipt: `artifacts/dependency-integrity/20261208T164102Z/result.json`, материал для администратора/вендора — `kaspersky-review.md` рядом. Признаков подмены source package нет; безопасность детектированного PE/toolchain этим не доказана, блокировка сборки не снята и runtime-проверка SQLite остаётся невыполненной.

Последующий выбранный срез 11.12.2026: [отдельный режим serve-core с регистрацией интеграций](core-api.md) добавлен в исходники и вычисляет adjacent `ainbox.sqlite3` от executable. В отличие от прежнего состояния SQLite теперь подключена к этому отдельному startup path, но он НЕ скомпилирован/НЕ запущен. Старый production `serve` по-прежнему PostgreSQL; переноса данных и переключения экземпляра не было.

Точный повтор из PowerShell:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File ''C:/Example Projects/AInbox/scripts/verify-sqlite-foundation.ps1'''
```

Скрипт: `scripts/verify-sqlite-foundation.ps1`. Выполняет fmt/clippy/обычные тесты с `--locked` и отдельным Cargo target; работающий debug exe не заменяет. Нет PostgreSQL, реального Telegram/OpenCode или модели. Внутренний ignored subprocess fixture вызывается родительским обычным тестом; вручную его запускать не требуется.

## Проверенные источники

- SQLx 0.9.1: MIT OR Apache-2.0; SQLite через bundled libsqlite3-sys (MIT), SQLite engine public domain.
- https://docs.rs/sqlx/0.9.1/sqlx/sqlite/struct.SqliteConnectOptions.html
- https://www.sqlite.org/wal.html (включая WAL-reset fix)
- https://www.sqlite.org/backup.html
- OSV 2026-11-24: для sqlx/sqlx-sqlite 0.9.1, libsqlite3-sys 0.40.0, flume 0.12.0 и futures-intrusive 0.5.0 известных advisories не найдено. Это проверка выбранных компонентов, не полный аудит приложения/всех транзитивных зависимостей.
