# Переход SQLite с SQLx на rusqlite

## Решение пользователя и статус

14.12 пользователь согласовал rusqlite + tokio-rusqlite, с отдельной сборкой
старого PostgreSQL/SQLx режима. Это целевой путь, не уже законченная замена.
Корневые Cargo.toml/Cargo.lock и SqliteInbox **ещё используют SQLx**. Работающий
сервис, его PostgreSQL/Telegram/poller и данные не переключались.

Причина выбора: текущий parking_lot_core приходит транзитивно через
SQLx → futures-intrusive → parking_lot. Его нельзя убрать прямой заменой
parking_lot в Cargo.toml. Исходный Kaspersky детект не объявлен false positive;
защита/исключения/toolchain flags не менялись и прежний flagged PE не запускался.

Проверена совместимая пара rusqlite0.43.0/tokio-rusqlite0.10.0, обе MIT, с уже
используемым libsqlite3-sys0.40.0. Latest rusqlite0.44 потребовал бы другую native
links SQLite зависимость, несовместимую с временно сохраняемым SQLx. Tokio wrapper
использует готовый DB worker thread, не собственный thread/queue framework AInbox.

## Реально выполненная Rust-проверка

Сохранённый изолированный Cargo fixture:
`.agent-work/tasks/integration-model/rusqlite-probe/`.

- У fixture собственные manifest/lock; он не зависит от root AInbox crate/SQLx.
- Before-build guard проверяет metadata и отказывается строить graph с SQLx,
  futures-intrusive/parking_lot/core. В финальном graph38 packages.
- Сборка, Clippy -D warnings и **9 настоящих Rust tests PASS** на Windows с
  включённой защитой. Это не только Node SQL diagnostic.
- Проверены native SQLite/async worker, version floor3.51.3, bindings Unicode/
  bool/null/BLOB, existing6 SQL assets, rollback/FK, сохранение после file reopen,
  independent connections/один idempotent creation winner.
- Дополнительные6 migration test suites исполняют новый `src/sqlite/migrations.rs`:
  fresh/reopen hashes; SQLx-shaped prefix/data/history preservation; dirty/changed/
  missing/future history denial; atomic rollback при ошибке history insert;
  чужая БД без adoption; строгий safety version floor.
- Receipt: local receipt (not included).
  Рядом список resolved packages и только собственные fixture DB files. Штатный
  cleanup проверочного target выполнен, прежний exe не заменялся.

Эта проверка **не запускает HTTP AInbox, UI, delivery workers или legacy режим**.
Root core/consumer Rust tests ещё не подтверждены. Отсутствие срабатывания в этом
прогоне не является полным аудитом ОС/компилятора или гарантией будущих AV запусков.

## История миграций

Сохраняются точные existing SQL bytes, `_sqlx_migrations` format, SHA384 checksum,
description/installed_on/execution_time. Новый module не сбрасывает metadata и не
перенумеровывает user_version. Он проверяет application_id и clean known prefix
в BEGIN IMMEDIATE, применяет новый DDL/history атомарно и только затем включает WAL.
Внешняя БД, изменённый checksum, dirty/future/hole history → отказ, не удаление данных.

Проверены готовые rusqlite_migration2.9/refinery0.10. У них другая metadata model;
для сохранения прежнего SQLx контракта оставлен небольшой явно проверенный adapter,
без добавления второго migration framework и автоматической конверсии истории.

SQLx-shaped prefix в тесте создан по опубликованному формату SQLx0.9.1; это не
утверждение о запуске самого прежнего SQLx driver в новом прогоне.

## Повтор

Это исторический пример для локальной рабочей копии с probe и скриптом, которых нет в Git. Повтор — только через общую блокировку:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-rusqlite-probe.ps1'''
```

`-ResolveOnly` обновляет только lock изолированного fixture/metadata, без compile;
`-FormatOwned` форматирует только probe/migration module. Каждый прогон пишет свой
receipt и собственные DB вне target; finally очищает artifacts/choices-target через
существующий owning cleanup. Не использовать этот probe как разрешение запускать
неперенесённый root/legacy SQLx build или обходить его прежний AV blocker.

## Осталось до замены

1. Перенести SqliteInbox/repository методы и все SQLite tests на native adapter.
2. Подключить новый migration module, сохранить file/identity/WAL/rollback invariants.
3. Изолировать SQLx/PostgreSQL за явным legacy feature, с сохранением старого кода
   и без маскировки SQLite tests этим feature.
4. Проверить default dependency graph, root fmt/Clippy/tests, реальный HTTP/core
   restart и owner/consumer сценарии. Legacy runtime не заявлять проверенным.
5. Только затем возвращаться к остальным gate установки; рабочие данные/активация
   по-прежнему требуют отдельного решения пользователя.
