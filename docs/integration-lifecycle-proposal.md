# Контракт: неактуальность неизменяемых обращений интеграции

**Решение пользователя: согласован вариант неизменяемых обращений.** Документ
сохраняет прежний путь proposal для ссылок. Endpoint добавлен в исходники (ITR-008),
но Rust-код ещё не скомпилирован и HTTP runtime не проверен из-за security blocker.
Существующие `/v1/notifications`, `/v1/requests` и `/v1/text-requests` не меняются.

## Цель

Источник сам публикует обращение и подтверждённое закрытие. Повторы и перестановка
событий не воскрешают старую карточку. Новый итог/вопрос — новый externalId.
Редактирования на месте и source-side счётчика revision нет; такое требование
пока не установлено. Native OpenCode/TodoGraph типы в контракт не входят.

## Согласованный входной endpoint (исходники добавлены, runtime не проверен)

`POST /v1/integrations/current/events`, Bearer token своей зарегистрированной
интеграции. Не принимает чужой integration ID, inbox, URL, credentials или команды.
Сохраняются server API Origin/Fetch Metadata guard и body limit 2 MiB.

Активное информационное уведомление:

```json
{
  "externalId": "result-stable-source-id",
  "state": "active",
  "title": "Выполнение завершено",
  "message": "Полный итоговый пользовательский текст",
  "sourceRef": {
    "sessionId": "opaque-source-session",
    "messageId": "opaque-source-message"
  }
}
```

Подтверждённая неактуальность:

```json
{
  "externalId": "result-stable-source-id",
  "state": "obsolete",
  "reason": "sourceContinued"
}
```

- `externalId`: неизменяемый ID одного обращения в namespace интеграции,
  1–200 символов без controls. Новый вопрос/итог получает новый ID. Повторное
  использование закрытого ID для новой работы запрещено.
- `sourceRef`: необязательная атрибуция с `projectId`, `sessionId`, `executionId`,
  `messageId`, `requestId` только когда ID существует в проверенном source contract.
  Поля — opaque строки по 1–200 символов. Не менее одного поля, если объект задан.
  Неизменяема вместе с active payload; сама по себе не даёт прав действия.
  Не выдумывать execution ID, если источник предоставляет лишь session ID.
- `title`/`message`: прежние пределы 240 символов / 1 MiB UTF-8, непустые;
  текст сохраняется полностью, без обрезки; NUL отклоняется. У obsolete этих полей нет.
- `reason`: один из `sourceContinued`, `sourceClosed`, `answeredElsewhere`,
  `replaced`, `withdrawn`. Это причина неактуальности, не успешное применение ответа.
- Неизвестные поля отклоняются. Actions и формы добавляются отдельным согласованным
  срезом; обычный текст не становится вопросом/permission автоматически.

## Дубли и порядок

| Условие | Результат |
|---|---|
| Первый active | 201, обращение + уведомление + delivery admission атомарно |
| Точный повтор active | 200, без повторного задания доставки |
| Иной active payload с тем же externalId | 409, включая повтор после закрытия |
| Obsolete известного active | 200, окончательное закрытие с cleanup admission |
| Obsolete до появления active | 201, сохраняется tombstone без доставки |
| Active после tombstone | 200, заполняет историю, но остаётся obsolete, без доставки |
| Повторное obsolete, в том числе с иной причиной | 200, первая причина/время сохраняются, cleanup не дублируется |

Равенство active payload — равенство валидированных значений, не байтов JSON или
порядка ключей. Obsolete терминален для данного ID. Политики last HTTP arrival wins
нет. Для исправления содержимого публикуется новый ID, прежний закрывается с replaced.

Ответ после commit: `{externalId,state,changed}` с **текущим** состоянием.
changed=false допустим при дубле; state=obsolete возможен даже в ответ на late active.
Очередь отправителя подтверждает этот элемент без повторной публикации. Ни read
receipt, ни подтверждение Telegram-доставки это не создаёт.

## Гарантии сохранения

Принятый obsolete одной транзакцией скрывает обращение из активных, запрещает его
старые действия, отменяет неисполненную доставку и создаёт задание cleanup ранее
доставленных сообщений. История и сохранённый ответ не удаляются. Cleanup worker
запускается без намеренной задержки; запрет Telegram delete снимает кнопки и
показывает статус. Внешний send, уже находящийся в полёте, нельзя атомарно отменить:
его завершение требует повторной проверки состояния и cleanup.

При споре с пользовательским ответом транзакционный guard определяет, успел ли
ответ сохраниться до obsolete; последующая передача/применение ответа всё равно
проверяет актуальность у источника. Применённый результат не стирается новым
obsolete; callback receipts и закрытие карточки — разные состояния.

Ошибка связи не является сигналом закрытия. Источник сохраняет очередь и исходные
IDs; утрата очереди не разрешает переиспользовать прежний ID для другого обращения.

## Ограничения первого среза

- Только информационные обращения и их актуальность; он ещё не покрывает form,
  permission, follow-up, provider auth enrollment и operation reconciliation.
- Не мигрирует старые записи и не меняет работающий polling/service.
- Не обещает replay/полноту истории OpenCode или exactly-once внешнего действия.
- Numeric revision/обновление active не входят; усложнённый вариант с версиями
  пользователь не выбрал.

Следующая проверка — минимальные SQLite/HTTP tests tombstone/duplicates/reordering/
isolation/cleanup и прямой runtime прогон после снятия security blocker. Просмотр
документа не заменяет эти проверки.

## Фактическая проверка ITR-008

- Добавлены `src/integrations/events.rs`, `src/sqlite/events.rs`, additive migration
  `202612110002_integration_events.sql`, core-only route и Swagger description.
- Сохранены 6 HTTP/file сценариев в `tests/integration_events_sqlite.rs` и 2 domain
  unit tests. **Не запускались**: компиляция/Clippy/HTTP/SQLx остаются непроверенными.
- Own-source rustfmt PASS под общей блокировкой; finally cache cleanup PASS.
- Отдельный `scripts/check-integration-schema.cjs` выполнил 12 schema-only checks
  на SQLite 3.53.1 из установленного Node: новая схема, upgrade с сохранением
  read/answered cleanup, rollback, FK/UNIQUE/CHECK и integrity. Только in-memory
  fixtures, не рабочие данные. Это не Rust/SQLx/HTTP и не альтернативный runtime.
- Receipt: local receipt (not included).
- В core по-прежнему нет Telegram delivery/cleanup worker. Сейчас добавлено только
  атомарное задание cleanup; фактическое удаление Telegram этим patch не доказано.

Повтор только независимой проверки SQL из корня проекта:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command 'node ''C:/Example Projects/AInbox/scripts/check-integration-schema.cjs'''
```
