# Совместимый базовый API уведомлений AInbox

Старый PostgreSQL runtime и его CLI `serve/key/all` удалены. Эта страница описывает
сохранённые базовые HTTP endpoints, не инструкцию восстановления PostgreSQL/poller.
Текущий сервер — SQLite `serve-core`: [core API](core-api.md),
[owner auth](owner-auth.md), [раздельная регистрация ролей](role-registration-api.md).
Старые ключи/aliases не объединяют Producer и Consumer identities и не выдают
новым Consumer доступ автоматически.

## Хранение и доступ

Core использует rusqlite/tokio-rusqlite и файл `ainbox.sqlite3` рядом с executable.
Исторические migration SQL и `_sqlx_migrations`/SHA384 сохраняются. Удаление старого
backend не удаляет БД, роли, защищённые профили или backups; оно само не обновляет
рабочий экземпляр. Исходящие каналы и native API принадлежат внешним интеграциям.

Bearer key передаётся только в Authorization, не в URL. Исторический publisher
API использует свои read/publish flags; это не Consumer token и не owner session.
Создание новых ролей и права — через отдельные `/v1/producers` и `/v1/consumers`
и защищённый owner UI, не удалённый CLI выдачи PostgreSQL-ключей.

Запросы с `Origin` не авторизуются consumer key; CORS не включён.
Ответы — `Cache-Control: no-store`; ключи и соединения не возвращаются через GET.
`401` — неверный/отозванный ключ, `403` — права/Origin, `503` — недоступное хранилище
без credentials/SQL в теле. Сервер по умолчанию слушает loopback.

## HTTP

`GET /health` не требует ключа, проверяет хранилище. Это не доказательство связи
с Telegram, актуальности native request или доставки.

### Публикация

`POST /v1/notifications`, JSON:

```json
{"externalId":"completion-42","title":"Итог","message":"Пользовательский текст.","sessionId":"ses_example"}
```

`externalId` — 1–200 символов, `title` — 1–240, без управляющих символов.
Внешние пробелы этих полей/sessionId нормализуются. Optional sessionId при наличии
непустой, до200символов, без управляющих символов. Сообщение сохраняется точно:
не blank, максимум1MiB UTF-8. Лимит JSON —2MiB, неизвестные поля запрещены.

Источник берётся из authenticated publisher, не из поля клиента. Новый externalId
даёт201, точный повтор200 с той же записью, другой content под тем же ID —409.
После неизвестного HTTP исхода используется тот же ID/content. SessionId —
атрибуция, не разрешение продолжить сессию или выполнить native action.

Запись содержит id/source/externalId/title/message/sessionId/createdAtMillis/
readAtMillis; время — Unix milliseconds. Общая отметка прочтения видна всем
разрешённым читателям, не создаётся отдельно для канала.

### Чтение и прочтение

`GET /v1/inbox?after=0&limit=50&includeInactive=false` → `{items,nextAfter}`.
after≥0, limit1–100, ascending/exclusive cursor. `nextAfter:null` завершает страницу,
не обнуляет ID последней записи для следующего опроса.

GET не помечает запись прочитанной, не закрывает обращение и не забирает его у
других потребителей. По умолчанию прочитанные и superseded/terminal обращения
исключены; `includeInactive=true` возвращает прочитанные и inactive в пределах
тех же прав. Cursor новых ID не является change feed:
актуальный набор нужно отдельно пересверять с after=0.

`PUT /v1/notifications/{id}/read` фиксирует явное общее прочтение. Повтор сохраняет
первое время; другой inbox не раскрывается (404). Нужны текущие read-права.
Прочитанное исчезает из общих active feeds, read и cleanup admission атомарны;
Telegram отменяет неотправленные части и очищает известные карточки. Это не ответ,
не permission, не закрытие source request и не доказательство доставки; история
сохраняется, source state и доступные history actions независимы от read.

Адресные варианты/ответы — [отдельный контракт](addressed-choices-api.md),
workflow text — [отдельный контракт](text-workflow-requests.md).
Новые типизированные Producer вопросы и Consumer actions —
[publication](question-publication-proposal.md) и [ответы](consumer-actions-proposal.md).
Совместимые endpoints не удалены при retirement PostgreSQL.

## UI и OpenAPI

Защищённый личный UI использует [owner Bearer](owner-auth.md), а Telegram-настройки
управляют [внешним Consumer](../integrations/telegram/README.md).
Исторические cookie/local-grant helpers не заменяют вход владельца.

`/swagger-ui/` и `/api-docs/openapi.json` генерируются из существующих handlers.
В spec нет реальных данных/секретов. Authorize хранит ключ только в памяти
страницы; исполняются только GET, без обхода auth/Origin. Assets встроены, CDN,
внешний validator и query override выключены.

## Проверки

Через общую invoke-verify блокировку с новым SessionId:
`scripts/verify-legacy-retirement.ps1` и `scripts/verify-role-registration.ps1`.
Используются disposable SQLite/HTTP/runtime fixtures, не рабочие credentials,
Telegram, модель или PostgreSQL. Успех сборки не заменяет проверку нужного
пользовательского сценария. Рабочие lifecycle/права/каналы требуют отдельного согласия.
