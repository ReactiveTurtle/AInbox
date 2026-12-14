# Привязка изображения без ссылки в итоговом ответе

Статус: **подготовительный source-срез**, не переключение доставки.
Согласованный подход и текущая проверка —
`.agent-work/tasks/image-delivery-without-text-markers/`.

## Что меняется для пользователя после завершения всей задачи

PNG выбирается явно и передаётся AInbox вместе с точной привязкой к сообщению
выполнения, а не через `ainbox://` в финальном тексте. OpenCode показывает выбранное
изображение своим нативным механизмом; разрешённая доставка Telegram связывает PNG
и итог отдельно. Нативный preview и Telegram-доставка не подтверждают прочтение.
Это общий механизм AInbox для всех проектов, без TodoGraph/SM-специфики.

## Проверенный первый срез

Fmt, Clippy всех targets с `-D warnings`, 16 targeted HTTP tests и обычный
workspace suite прошли 07.12.2026: 115 PASS, 17 opt-in/internal ignored, 0 FAIL.
Это fixture runtime proof, не native/Telegram/persistence/installed проверка.

`OpenCodeClient::completion_for_anchor(session_id, anchor_message_id)` — только
адресное чтение. Он **не вызывается действующей доставкой**, не сохраняет PNG,
не обнаруживает автоматически собственный tool call и не выдаёт право отправки.

- Anchor должен быть точным assistant tool message выбранной сессии. Один PID,
  заголовок, последнее сообщение, время или «следующий успешный итог» не являются
  заменой anchor.
- Результат — `Pending`, `Ready(Completion)` либо `Rejected` с причиной и известным
  terminal message ID. Ошибка HTTP/неполные данные/изменение snapshot — отдельная
  ошибка чтения, не подтверждённое отсутствие anchor.
- `Pending` допустим только при подтверждённом busy в стабильном snapshot.
  Если сессия уже idle, а terminal в её истории нет, это неоднозначность,
  не бессрочное ожидание отсутствующего результата.
- Resolver сканирует сообщения newest-first до точного ID и выбирает ближайший
  последующий idle любого outcome. Failed/interrupted не пропускаются ради нового
  успешного результата. Перед succeeded нужен последний завершённый assistant
  finish=stop без ошибки с непустым пользовательским текстом.
- Текст reasoning/tool не пересылается. Пробелы и переносы пользовательского текста
  сохраняются согласно существующему parser ответов.
- Поздний опрос может найти исходный итог, даже если сессия уже занята новой работой.
  Выбор не зависит от in-memory состояния клиента.
- User/synthetic/compaction и неизвестный тип внутри интервала после anchor означают
  неоднозначность. В этом срезе уточнение пользователя после staging не поддерживается
  оптимистически: resolver отказывает, а не угадывает steering/new execution.
- Активный revert, пропавший anchor, повтор ID/cursor, смена session snapshot,
  неподдержанный outcome и превышение 200 страниц не дают готовой привязки.

Предпосылка: доступная native projection содержит границы выполнения и exact anchor.
Это не обещание полного восстановления произвольно отредактированной/обрезанной
истории. Experimental durable log нельзя считать подтверждённым источником replay:
в проверенной сессии он возвращал только watermark, без событий (ITR-001).

## Повторная локальная проверка

Сценарий использует Axum loopback fixture и настоящий reqwest adapter, без БД,
реального Telegram, native session mutation, модели и браузера. Каждый fixture
проверяет GET-маршруты, отсутствие лишних запросов и заданную авторизацию.

Из любого каталога, с собственным SessionId:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-completion-anchor.ps1'' -TargetDirectory ''C:/Example Work/ainbox-verify-target'' -Workspace'
```

Без `-Workspace` — fmt, targeted HTTP suite и обычные screenshot storage-validation
tests. С ним — также Clippy всех targets и обычные workspace tests.
Opt-in native/DB/model тесты по умолчанию не запускаются.
Cargo output и временные файлы компилятора находятся в выбранном TargetDirectory;
установленный `AInbox/target` запрещён. Личный TEMP глобально не меняется.
JSON receipts успешных прогонов — `<TargetDirectory>/verification/`.

## Проверенное сохранение binding (ITR-004, source)

07.12.2026 полный прогон прошёл: fmt/Clippy PASS, workspace 125 PASS /18 ignored,
отдельно разрешённый PostgreSQL fixture 1/1 PASS. Source SHA256 сохранены и совпали.
Это proof хранения на существующей ainbox_test, не реальная Telegram-доставка,
HTTP lost ACK или service crash test. Проверку возобновили после устранения внешних
блокировок, не меняя затронутый ими код. Блокировки закрыли только после полного locked/fmt прогона.

Runtime вложений остаётся на PostgreSQL; SQLite foundation не переключается.
Миграция `202612070001_screenshot_message_binding.sql` добавляет одну nullable
`anchor_message_id` в существующую таблицу. Прежние строки остаются без anchor,
не получают угаданную привязку и не переносятся в другое хранилище.

`PostgresInbox::admit_anchored_screenshot` сохраняет PNG, полный target fingerprint,
origin/session и anchor одним INSERT. Повтор RequestId возвращает прежнюю запись
лишь при точном совпадении всех этих данных. Иной anchor, файл, адресат, origin,
session или режим (legacy/anchored/standalone) дают Conflict без перезаписи.
Повтор не возвращает unknown/sent/failed/cancelled к отправке и не создаёт jobs.

У новых записей ScreenshotView содержит `binding` с origin/sessionId/anchorMessageId,
а не attachment-ссылку. У legacy ответ прежний, поле binding отсутствует. Сам storage
не выдаёт разрешений: существование tool message, права и configured connection
проверяются на application boundary. Source-подключение API — следующий раздел;
helper и работающий сервис ещё не переключены.

В legacy queue добавлен только защитный predicate: текстовая ссылка не может
забрать anchored PNG. Новый путь queue этим не реализован. Тот же SQL используется
в opt-in PostgreSQL fixture для проверки фильтра, без изменения Telegram settings.

### Явно разрешённая PostgreSQL-проверка

Только после согласия на существующую выделенную `ainbox_test` добавить `-Postgres`
к приведённой выше команде. Она использует защищённый локальный тестовый профиль;
Rust fixture ещё до миграций проверяет имя БД, loopback и порт 5433. БД/роль не
создаются. Рабочая БД, настройки Telegram и native sessions не меняются, DSN не
печатается. Создаются и удаляются только собственные fixture строки; миграция
остаётся в тестовой БД. Без этого флага DB-test остаётся ignored.

Проверяются same/different binding races, replay после имитации потери результата
admission и повторного подключения, все поля identity, режимы, DB constraints,
сохранение delivery-state и отсутствие jobs. Это не HTTP lost-ACK/сервисный restart
и не Bot API/сквозная доставка; разрешение на них этим не подразумевается.

## Пока не сделано

Адресная queue,
связь Bot API/reply, сквозная совместимость старых staged записей и обновление helper/общих
агентских инструкций — следующие отдельные срезы. Пока они не завершены и не
проверены, новая доставка без ссылок не объявляется доступной; рабочий сервис
не заменяется ради этих подготовительных внутренних срезов.

## HTTP admission (ITR-005, source, проверяется)

Существующий `POST /admin/telegram/screenshots` получает optional query
`anchorMessageId`. При его наличии обязателен `sessionId`; PNG передаётся в body
с прежними requestId/revision, LocalAdmin/Host/Origin/CSRF и лимитом 8 MiB.
Native origin и password берутся только из конфигурации сервиса, не из query.
Доставка должна быть включена, получатель подтверждён, source/session выбраны watch.

Для **нового** RequestId: проверить текущий exact native tool message и происхождение
сессии готовыми readers. Только Pending текущего выполнения допускает сохранение;
завершённое/прерванное, missing/invalid/ambiguous сообщение — 409 без INSERT.
Ошибки native доступа/версии/ответа/сети — redacted 502, изменившийся snapshot — 409.
Сессии с TodoGraph-managed provenance (включая родителя) не обходят прежнее подавление
completion. Никакого выбора последней активной сессии, другого anchor или fallback
в standalone нет.

Для **существующего** RequestId: read-only replay сравнивает PNG, recipient fingerprint
и всю binding. Точное совпадение возвращает прежний state/time, даже когда выполнение
закончилось или native недоступен. Изменение любого поля или режима — 409. Второй
replay после native проверки закрывает конкурентное сохранение того же запроса.
Admin/config проверяются повторно перед возможным INSERT, общий Telegram gate через
native network не удерживается. Это не атомарная транзакция с чужим native сервером:
отправитель всё ещё обязан проверять актуальность stored target и исходного итога.

Ответ 202 со state=staged и binding — сохранено, **не отправлено**. Ни jobs, ни
Telegram-сообщений новый anchored-режим не создаёт. GET того же `/admin/telegram/screenshots/{id}`
возвращает исходный статус, авторизованный отсутствующий ID — 404. При потере ответа
сначала читать этот статус/повторять exact исходный запрос, не менять ID/anchor.
Без anchor legacy и standalone query-контракты сохраняются.

Это backend-срез, не готовая доставка без текстовых ссылок. Автоматическое получение
helper-ом собственного native anchor и новая очередь ещё не подключены.

### Дополнительная HTTP + PostgreSQL проверка

Отдельный флаг `-HttpPostgres` в `scripts/verify-completion-anchor.ps1` требует
отдельного согласия на временный fake recipient/watch в **свободной** ainbox_test.
Он не включается автоматически флагом `-Postgres`. Подключённый тестовый чат/pairing
не заменяется; восстановление оригинала выполняется с проверкой generation/state,
свои строки удаляются также после assertion failure. OS secrets и working settings
не используются. Native — loopback fixture с Basic auth; sender не запускается.

Сценарий проверяет реальный LocalAdmin HTTP + native HTTP + PostgreSQL: отказ до
INSERT, exact source и параллельные sessions, same/different RequestId races,
потерю HTTP acknowledgement body после commit, replay без native, свежий HTTP
instance/grant, отсутствие reset unknown, config/admin revocation во время held native.
Обычная команда повторения выше + `-HttpPostgres`; `-Workspace` добавляет общий suite.
Результат не объявляется проверенным до успешного receipt.
