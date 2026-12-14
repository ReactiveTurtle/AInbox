# Общий Inbox consumer API — чтение и явное прочтение

Обновление14.12: подготовленный после отдельного согласования owner UI/API описан
в [consumer-owner-api.md](consumer-owner-api.md). Обязательный Idempotency-Key и
atomic dedup добавлены;20 schema +7 SQL/HTTP +9 Chrome fixture checks PASS.
Rust compilation/runtime остаются blocked, owner UI не установлен. Ниже
первоначальная граница ITR-012, не заявление об установленном owner UI.

## Статус и границы

Срез ITR-012 согласован пользователем и добавлен в исходники. **Rust не
скомпилирован, HTTP/SQLx tests не запускались**: security blocker
(internal report) не снят. Независимые проверки SQL не заменяют
работающий сервис. Рабочий AInbox не переключался, плагин TodoGraph не устанавливался.

Это общий API для независимо авторизованных каналов, без знания TodoGraph, OpenCode
или Telegram в проверке прав. В ITR-012 пользователь согласовал сначала internal
owner operations и тесты; последующий owner UI/API подготовлен отдельно, но с Rust
не запускался. Ни внутренний метод, ни эта
документация не разрешают внешнему приложению читать/изменять SQLite напрямую.

В этом срезе нет ответов, source resolve/cancel, provider callbacks и административных
HTTP endpoints. Показ уведомления или его прочтение не выдаётся за ответ/разрешение.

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
  итерации они вызываются из fixtures, не доступны через consumer/source HTTP.
  Не выдавать их за готовый пользовательский интерфейс/CLI создания ключей.
- Создание key+grants и замена grants атомарны. Owner operation проверяет существование
  точных inbox. Удаление grants/отзыв ключа не удаляет обращения/историю и не меняет
  чужие ключи. Полностью отозванный ключ не восстанавливается заменой grants.

## HTTP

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
  upgrade с сохранением прежних данных. **Не исполнены** из-за security blocker.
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

До снятия security blocker полный Cargo verify не запускать. Наличие этих исходников
ещё не даёт готового подключения плагина или основания заменить работающий сервис.
