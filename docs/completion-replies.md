# Ответ на итоговое уведомление: TodoGraph UI и Telegram

Обычный `sessionId` notification — атрибуция, не исполняемая цель. Reply возможен
только у сохранённого native completion с source origin, session и idle/message IDs.
Нативные completion сессий TodoGraph не становятся пользовательскими поручениями.

- `GET /v1/notifications/{id}/completion` — проверяемое описание итога для разрешённого
  inbox. Metadata: outcome, время сохранённого итога, каталог, полный текст и
  replyText/replyStatus (`Available`, `Pending`, `Sent`, `Unavailable`).
- `POST /v1/notifications/{id}/reply` с `{text}` — продолжить ту же сессию.
  Нужны read+publish и **отдельное** разрешение конфигурации
  `AINBOX_COMPLETION_REPLY_CONSUMER` (штатный helper явно разрешает todograph/personal).
  Старые read-publish ключи других потребителей не получают права выполнять prompt.
- Как и другие consumer API: Bearer, без Origin, ответы no-store. Пароли/токены
  адаптеров не выдаются. Текст до 16000 UTF-8 bytes, без NUL, не обрезается.
- При первом отправлении AInbox сверяет актуальный native completion и признак
  managed TodoGraph. Чужой inbox, обычное уведомление и устаревший итог не получают
  новую исполняемую цель. Никакой «последней активной сессии».
- Один сохранённый reply receipt и случайный native message ID на уведомление
  общие у UI/API и Telegram. Точный повтор sent не создаёт новый prompt; другой текст
  после принятого ответа — конфликт. Старые Telegram receipts также учитываются.
- При неопределённом результате HTTP сохраняется Pending. Повторный вызов проверяет
  наличие собственного ID в native message/inbox API и **не делает второй POST**.
  Если подтвердить приём нельзя, Pending остаётся. Exactly-once/replay не обещаются.

TodoGraph `IInboxSessionReplies` читает/отправляет через этот API, не в OpenCode
напрямую и не через локальную completion-БД. Существующая карточка получает кнопку
«Ответить». Для Pending UI предлагает «Проверить доставку» без обещания повторной отправки.
Workflow WaitingForUser имеет свою guarded форму и отдельный текстовый контракт
[`text-workflow-requests.md`](text-workflow-requests.md). Обычные сообщения без typed
reply target не получают универсальную кнопку, ведущую в произвольную задачу.

Проверка без submit рабочей сессии, Google Chrome видимый/maximized, viewport не задан:

```powershell
# Historical example; check-completion-reply-ui.cjs is local-only and not in Git.
node scripts/check-completion-reply-ui.cjs
```

`--keep-open` оставляет проверочную страницу открытой до закрытия пользователем.
Скрипт блокирует POST reply; для настоящего ответа используйте обычную страницу.
Снимок/результат: `artifacts/ui-completion-reply/`. Сам native dispatch, повтор после
потерянного ответа, права, attribution-only и гонка UI/Telegram проверяются локальным
fixture `tests/delivery.rs`, не модельным вызовом в рабочей сессии.
