# Общий Inbox consumer API — чтение и явное прочтение

## Архитектурное уточнение17.12.2026

Consumer — один из двух видов интеграций AInbox, а не отдельная от интеграций
категория. Согласован и добавлен отдельный [API саморегистрации/управления](role-registration-api.md)
`/v1/consumers`, отдельно от `/v1/producers`; новый срез проверен изолированно,
рабочий5220 им ещё не обновлялся. Прежний read/mark-read wire ниже не меняется,
появились совместимые canonical пути `/v1/consumers/inbox` и `/inbox/{id}/read`. Защищённые
`/admin/consumers` создают ключ от имени владельца, это не саморегистрация Consumer.
Начальные inbox grants самостоятельной регистрации пусты; владелец назначает их отдельно.

Целевые Consumers — TodoGraph «Входящие» и Telegram-бот через общий API-адаптер;
публикующий плагин TodoGraph имеет отдельную роль Producer. Право отвечать или
принимать permission не следует из чтения/mark-read и потребует отдельного action
контракта. `nextAfter` — пагинация, не feed изменений/актуальности: текущего read API
недостаточно для полноценной доставки/очистки Telegram. Полная
[архитектура и ограничения реализации](integration-model.md).

Позднейшие Rust/HTTP проверки Consumer read/admin срезов прошли; история первоначальных
ITR-012 проверок ниже не является текущим статусом всего core. Актуальные результаты —
в [owner API](consumer-owner-api.md) и [core API](core-api.md). Telegram Consumer,
его delivery/cleanup контракт пока не реализованы. Готовность саморегистрации
отмечается отдельно в её новом контракте, не выводится из прежних read-тестов.

## Статус и границы

Срез ITR-012 согласован и реализован; позднейший guarded Rust/SQLite/HTTP прогон
прошёл, включая7 Consumer inbox tests. Прежний security blocker legacy не является
статусом SQLite core. Общая оболочка owner UI проверена и обновлена на рабочем
SQLite экземпляре, но это не production-подключение внешнего Consumer или Telegram.

Это общий API для независимо авторизованных каналов, без знания TodoGraph, OpenCode
или Telegram в проверке прав. Первоначальные internal owner operations позднее
получили отдельный [защищённый admin API/UI](consumer-owner-api.md). Ни внутренний
метод, ни эта документация не разрешают внешнему приложению читать/изменять SQLite напрямую.

В этом срезе нет ответов, source resolve/cancel, provider callbacks и административных
операций на Consumer endpoints. Отдельный admin API не доступен по Consumer-токену.
Показ уведомления или его прочтение не выдаётся за ответ/разрешение.

## Идентичность и права

- У потребителя собственный случайный 256-bit bearer token формата `ainbox_…`.
  AInbox хранит только SHA-256; секрет возвращается внутренней owner operation один
  раз. Нет GET для повторной выдачи. Имя не доказывает личность и не объединяет ключи.
- Таблицы/типы consumer identity отделены от прежних publisher identities. Совпадение
  числовых ID не смешивает роли. Новый ключ не принимается protected publisher APIs,
  а publisher key не принимается новыми consumer endpoints.
- Каждый grant даёт чтение **точного inbox**, включая все его разрешённые записи,
  а не угадываемого проекта/названия источника. `canMarkRead` — отдельное право этого
  grant. Нет wildcard, автоматического доступа к новым inbox или имени «todograph»
  в policy. Grant на общий legacy inbox охватывает всех его publishers: это не
  скрытая фильтрация по одному source ID.
- Source self-registration с немедленным token остаётся открытой по прежнему
  решению пользователя. Любой локальный API-клиент всё ещё может создать отдельный
  **свой** источник; это не выдаёт consumer grants к чужим источникам.
- Внутренние `admin_create_inbox_client`, `admin_replace_inbox_grants` и
  `admin_revoke_inbox_client` — только операции доверенного владельца AInbox. В этой
  API-поверхности они не доступны через consumer/source HTTP; отдельный owner API
  требует LocalAdmin, не Consumer/Producer bearer. Это не публичная саморегистрация.
- Создание key+grants и замена grants атомарны. Owner operation проверяет существование
  точных inbox. Удаление grants/отзыв ключа не удаляет обращения/историю и не меняет
  чужие ключи. Полностью отозванный ключ не восстанавливается заменой grants.

## HTTP

Последующее additive расширение ITR-067: [сохранённый question](question-publication-proposal.md)
в entry списка и mark-read. Формат обычных entries не меняется: у них question
отсутствует. Это read-only snapshot, не право ответа и не новый Consumer action API.
HTTP/SQLite проверено изолированно, рабочий экземпляр этим срезом не обновлён.

Только новый SQLite core router. Старый router и его Swagger этих routes не открывают.
Везде `Authorization: Bearer <consumer key>`; ключа нет в URL или ответах. Origin,
Sec-Fetch-Site и повторные Authorization запрещены; это server API потребителя, а
не прямой browser API. TodoGraph UI должен обращаться через свой защищённый backend,
не получать ключ в JavaScript/localStorage и не использовать admin cookie AInbox.
Ответы сохраняют `Cache-Control: no-store`; Swagger использует отдельную security
scheme `inboxConsumerBearer`, интерактивное выполнение по-прежнему только GET.

### GET /v1/consumer/inbox

Параметры: `after` (от0, default0), `limit` (1–100, default50), `includeInactive`
(defaultfalse). Ответ `{items,nextAfter}`, порядок по возрастающему AInbox ID.

Элемент содержит ровно данные read-сценария:

```json
{
  "id": 42,
  "source": {"id": 7, "name": "Мой источник"},
  "title": "Выполнение завершено",
  "message": "Полный итоговый текст",
  "sourceRef": {"sessionId": "opaque-session", "messageId": "opaque-message"},
  "createdAtMillis": 123,
  "readAtMillis": null,
  "state": "active",
  "canMarkRead": true
}
```

source.name — неподтверждённое отображаемое название, source.id различает одноимённых
publishers. sourceRef может быть null; это атрибуция, не исполняемый target. Не
возвращаются namespace inbox, hashes/tokens, callback URL или native completion DTO.
`state: active|inactive` означает видимость в Inbox, а не доступность источника или
разрешение отвечать на вопрос. Typed action/reply projection появится отдельно.

`nextAfter` — пагинация одного прохода, **не cursor изменений**. Прочтение/закрытие
старой записи проверяются повторным чтением соответствующих страниц с исходного
after. GET ничего не отмечает прочитанным, не закрывает и не потребляет для другого
канала. Inactive history доступна только в тех же явно выданных inbox.

- 200 — page, в том числе пустой результат в разрешённых inbox.
- 400 — некорректная пагинация; 401 — недействительный/отозванный consumer key.
- 403 — у ключа нет ни одного grant либо browser request; это не «пустой Inbox».
- 503 — storage unavailable, не успешный пустой результат.

### PUT /v1/consumer/inbox/{id}/read

Без request body. Явно выставляет общий readAtMillis; повтор сохраняет первое время.
Текущие identity/grant/`canMarkRead` проверяются под BEGIN IMMEDIATE в одной транзакции
с receipt и применимым cleanup admission. Кэшированный положительный canMarkRead в
UI не позволяет выполнить действие после снятия grant.

- 200 — тот же entry с общей отметкой прочтения; виден исходному publisher и другим
  разрешённым consumers.
- 401 — отозванный/неизвестный key; 403 — read-only grant или browser request.
- 404 — отсутствующий ID или вне разрешённых inbox: чужое существование не раскрывается.
- 503 — транзакция не подтверждена; ошибка cleanup откатывает и read receipt.

Это не reply, не resolve/cancel и не подтверждение доставки. Pending source request
не закрывается, pending outbox не отменяется от одного прочтения. Применяется прежняя
семантика read-cleanup там, где она уже предусмотрена; workers core ещё не подключены.
Чтение snapshot, начатое до concurrent revoke, может закончиться; следующее чтение
и новая write-транзакция заново проверяют актуальные права.

## Проверки

- `tests/consumer_inbox_sqlite.rs`: 7 сохранённых сценариев реального HTTP/SQLite:
  role/grant isolation и одинаковые IDs разных ролей; общее/idempotent прочтение и
  per-inbox write; paging/history/restart/revoke и cached principal; atomic owner
  provisioning/no public issuance; browser/pagination/Swagger; cleanup rollback;
  upgrade с сохранением прежних данных. Позднейшие guarded прогоны — PASS; в том
  числе workspace tests в `artifacts/legacy-child-completions/997b037920c34fe5a1bf0d620b6d4bef/`.
  Это disposable SQLite/HTTP, не запросы к реальному Telegram или production Consumer.
- Own-source rustfmt PASS под общей invoke-verify блокировкой, finally cleanup PASS.
- `scripts/check-integration-schema.cjs`: 20 in-memory schema/query checks PASS на
  Node SQLite3.53.1, включая **тот же неизменённый** `src/sqlite/consumer_entries.sql`,
  который include_str использует в Rust. Проверены exact grants, per-item rights,
  history, paging и revoke; это не typecheck/SQLx/HTTP/runtime.
- Receipt: local receipt (not included).

Повтор только независимой SQL-диагностики:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command 'node ''C:/Example Projects/AInbox/scripts/check-integration-schema.cjs'''
```

При этом documentation-only изменении Cargo/UI/live проверки не повторялись.
Проверенный API-срез не означает готовность саморегистрации, Consumer actions или
Telegram-адаптера и сам по себе не разрешает подключение рабочего бота/клиента.
