# Текстовые обращения внешнего владельца

`/v1/text-requests` — обычный текстовый вопрос приложения, не OpenCode form,
не выбор вариантов, не permission и не новое поручение в native session.
AInbox владеет обращением/доставкой/ответом; владелец-публикатор исполняет workflow.

## Контракт

Все операции используют consumer Bearer key. Чтение требует can_read;
publish/reply/resolve/cancel — can_publish. Записи видны только исходному publisher,
а не любому читателю того же inbox. Origin отклоняется. Ключи и секреты не в URL.

- `POST /v1/text-requests`: `{externalId,title,message,sessionId}` (как NotificationDraft).
  `externalId` — opaque неизменяемый адрес владельца. Уведомление, обращение и outbox
  фиксируются вместе. 201 — сохранено, не доставлено; точный повтор 200 с прежним id
  и текущим состоянием; изменённый контент/тип с прежним id — 409.
- `GET /v1/text-requests/{id}` — адресная запись.
- `GET /v1/text-requests?status=answered&after=0&limit=100` — owner polling. Каждый
  новый цикл начинается с 0: after — пагинация одного прохода, не cursor изменений.
- `POST /v1/text-requests/{id}/reply`: `{text}`. Непустой текст до 16000 UTF-8 bytes,
  без NUL. Один ответ; точный повтор того же канала идемпотентен, другой — 409.
  API записывает channel consumerApi; Telegram adapter — telegram. Клиент не выбирает channel.
- `POST /v1/text-requests/{id}/resolve`: `{outcome:"applied"|"rejected",message}`.
  Только после сохранённого ответа. rejected требует пояснение. Точный receipt
  идемпотентен. Владелец сначала сверяет свой исходный запрос и неопределённый результат.
- `POST /v1/text-requests/{id}/cancel` — pending/answered больше не актуален;
  уже сохранённый ответ не стирается. applied/rejected-историю отменить нельзя.

Статусы: pending → answered → applied/rejected; pending/answered → cancelled.
Reply содержит text, repliedAtMillis, channel. `sessionId` только атрибуция.
Ответ не означает применения, завершения задачи или одобрения артефактов.

## Telegram и TodoGraph

- Настроенный источник включается `AINBOX_TELEGRAM_TEXT_PUBLISHER` (имя consumer
  в personal inbox). Штатный Windows helper явно выбирает todograph по запросу пользователя.
  Это не автоматическая пересылка любых publishers.
- Используется тот же подтверждённый user/chat и единственный long-polling consumer.
  Reply адресуется по bot/chat/message ID, а не по последней активной сессии.
- Текст отправляется полностью частями; ответ на любую часть относится к исходному
  request ID. Никакого JSON для обычного текстового ответа не требуется.
- После нового сохранения ответа (`answered`) либо явного прочтения создаётся
  [задание уборки Telegram](telegram-processed-cleanup.md); история и ответ остаются
  в AInbox. Это не применение ответа: applied/rejected подтверждает только владелец.
  Сбой уборки повторяется после задержки/перезапуска; при запрете удаления остаётся
  короткий статус без кнопок. Прежние read/answered не очищаются задним числом.
  Существующая уборка после applied/rejected/cancelled сохраняется.
  Неопределённый send сохраняется как unknown, не пересылается
  вслепую — exactly-once Telegram не обещается.
- Адаптер TodoGraph публикует только WaitingForUser без stage action forms. Он проверяет
  точный исходный wait под существующей per-task блокировкой и применяет текст через
  ProcessRunHandler. На сменившийся wait/другой run ответ не переносится.
- При потере resolve TodoGraph сверяет следующую неизменяемую запись UserComment
  исходного execution/log sequence с точным нормализованным ответом, не применяет повторно.
- Ответ из UI/смена ожидания отменяет старое обращение. До owner reconciliation AInbox
  не может самостоятельно доказать актуальность чужого workflow.
- Вложения, «Запрос непонятен», формы согласования/артефактов и choice-кнопки пока
  не поддерживаются этим текстовым срезом. Старый Telegram worker TodoGraph не включается.

## Повтор проверки

После явного согласия на выделенную ainbox_test:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-text-workflow.ps1'' -Postgres'
```

Без `-Postgres` — обычные Rust tests и TodoGraph disposable fixture. Скрипт использует
отдельный Cargo target, не заменяет работающий exe. Настоящий Telegram/OpenCode и
рабочие вопросы для тестовых ответов не используются.
