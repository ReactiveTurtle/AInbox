# Переход SQLite с SQLx на rusqlite

## Решение пользователя и статус

Текущий статус23.12.2026: рабочая установка использует SQLite и внешние интеграции.
По отдельному согласию владельца из исходников удалены PostgreSQL runtime,
SQLx/vendor и старые workers/команды. Это не удаляет прежние базы, роли, защищённые
профили или backups и само не обновляет рабочий executable. Все исторические SQL
bytes, `_sqlx_migrations` и SHA384-проверка сохранены. Ниже — история перехода,
не инструкция сборки/запуска удалённого PostgreSQL режима.

14.12 пользователь согласовал rusqlite + tokio-rusqlite, с отдельной сборкой
старого PostgreSQL/SQLx режима. Root SQLite core и SqliteInbox используют native
adapter; SQLx оставлен за feature `legacy-postgres`. Работающий сервис, его
PostgreSQL/Telegram/poller и данные не переключались; перенос всего приложения не завершён.

В прежнем graph parking_lot_core приходил транзитивно через
SQLx → futures-intrusive → parking_lot. Его нельзя убрать прямой заменой
parking_lot в Cargo.toml. Исходный Kaspersky детект не объявлен false positive;
защита/исключения/toolchain flags не менялись и прежний flagged PE не запускался.

Проверена совместимая пара rusqlite0.43.0/tokio-rusqlite0.10.0, обе MIT, с уже
используемым libsqlite3-sys0.40.0. Latest rusqlite0.44 потребовал бы другую native
links SQLite зависимость, несовместимую с временно сохраняемым SQLx. Tokio wrapper
использует готовый DB worker thread, не собственный thread/queue framework AInbox.

## Проверки root core

Default graph для проверенного Windows host содержит 163 packages без SQLx,
futures-intrusive, parking_lot и parking_lot_core. Сохранены 293 исходные записи
package/version/checksum lock и добавлены только 8 согласованных записей. Native
adapter подключает существующие SQL assets и SHA384-историю SQLx migrations.

Owned fmt, Clippy, native tests и build завершились с exit 0: 154 PASS, 0 FAIL,
5 ignored. Два opt-in UI-теста дополнительно прошли по одному отдельно. Общий
`cargo fmt --all -- --check` и итог проверки — exit 1 из-за семи прежних legacy
файлов (BSR-b9a53097b1857e18897e0fa5712b7bd2); это не ошибка native compile.
Legacy graph/build/runtime не проверялись.

Копия executable прошла core HTTP/restart с SQLite рядом с exe. Проверка UI и её
границы описаны в [core API](core-api.md). Прежняя AV-цепочка остаётся неразрешённой:
отсутствие её в native graph не доказывает безопасность старого PE и не объясняет
причину детекта. Защита не ослаблялась.

## Предшествующая изолированная Rust-проверка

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
Результаты root core приведены выше. Отсутствие срабатывания в этом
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
legacy SQLx build или обходить его прежний AV blocker.

## Осталось за пределами проверенного core

Legacy compilation/runtime, полный personal Inbox, Windows Credential flow и
production install не подтверждены этой проверкой. Перенос рабочих данных и
активация работающего экземпляра требуют отдельного решения пользователя.
