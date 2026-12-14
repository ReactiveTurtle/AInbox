# Скриншоты в Telegram

Явное прикрепление PNG к конкретному итогу OpenCode в уже подтверждённом чате.
Это не автоматическая пересылка
локальных Markdown-ссылок, не новый polling consumer и не выдача новых разрешений.
Доставка выполняется AInbox; TodoGraph не читает его БД или Telegram-token.

## Для локального агента

Используйте helper AInbox при явной просьбе пользователя либо в подтверждённых
границах заранее согласованного правила. В этом локальном профиле пользователь
подключил `docs/agent-screenshots.md` в глобальные OpenCode `instructions`:
выбранные для показа скриншоты и концепты отправляются без отдельной просьбы для
каждого PNG. Это не автопересылка всех артефактов и не расширение прав агента.
Само чтение документа в другой установке не даёт согласия на отправку.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Projects/AInbox/scripts/send-screenshot.ps1' -File "D:\path\screenshot.png" -RequestId screenshot-unique-stable-id -SessionId '<exact-current-session>'
```

Заранее выберите уникальный ID и сохраняйте его для всех проверок/повторов того же
файла. Helper проверяет PID, путь и владельца локального AInbox, использует
существующий одноразовый OS-grant, затем HTTP API. Grant/cookie живут в памяти и
приватном временном файле, не печатаются. Token и PostgreSQL agent/helper не читает.
Новый grant не меняет привязку получателя и не включает выключенную доставку.

PNG — максимум 8 MiB, 16384 пикселя на сторону и 40 MP. Проверяются сигнатура и IHDR;
сервер не декодирует пиксели и не обещает полного анализа содержимого файла.
Helper возвращает `state=staged` и `attachment`. Скопируйте `attachment` без изменений
отдельной строкой в конце итогового ответа, вне блока кода: `[Скриншот](ainbox://screenshots/ID)`.
Несколько ссылок — единый последний блок, без другого текста после него.
PNG не отправляется до итога с этой явной ссылкой. Адрес — настроенный OpenCode origin
и явно выбранный sessionId. Привязка к notification и все задания доставки сохраняются
одной транзакцией. Один requestId можно присоединить только к одному итогу.
До 10 разных PNG: один — `sendDocument`, несколько — `sendMediaGroup` (документы),
без сжатия и изменения bytes. Текст до лимита подписи приходит вместе с PNG;
длинный текст продолжается сообщениями без обрезки. Все messageId сохраняют адрес
notification → origin/session: reply на PNG или продолжение идёт в ту же сессию.
Подписи, кнопки прочтения и cleanup используют тот же общий пользовательский статус.
При `unknown` альбома продолжения не отправляются автоматически.

Helper явно читает HTTP JSON как UTF-8. Его stdout/ReportPath — стандартный JSON
с `\uXXXX` для не-ASCII символов, чтобы Windows PowerShell/OEM не повреждали подпись.
Сначала декодируйте JSON: значение `attachment` содержит обычную строку «Скриншот»;
в итог нужна декодированная строка, не JSON-литерал с обратными слешами.

Прежний POST без sessionId и явный helper `-Standalone` оставлены для отдельной
отправки по отдельной просьбе. У такого файла по-прежнему нет адреса OpenCode.
Не использовать этот режим как fallback при неподдержанной версии сервиса.

Если отправка заняла больше ожидания helper, сначала читайте тот же ID:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Projects/AInbox/scripts/send-screenshot.ps1' -RequestId screenshot-unique-stable-id -StatusOnly
```

`sent` и положительный `messageId` означают приём файла Bot API, **не прочтение человеком**.
`staged` — bytes сохранены, ожидается итог со ссылкой; до итога не ждать `sent`.
`pending`/`sending` — ещё не доставка. `failed` — явный отказ самостоятельной отправки Bot API.
`unknown` — возможная доставка при потерянном ответе/прерывании, **не повторять
автоматически** и не создавать новый ID для обхода. `cancelled` — сменился адрес
или revision привязки до отправки. При недоступности helper/API сообщить об этом,
не подменять отправку локальной Markdown-ссылкой и не искать token бота.

## Локальный административный API

Только существующий LocalAdmin: cookie, проверенный Host, Origin и `X-AInbox-Admin: 1`
для записи. Это не consumer Bearer API; он не расширяет права обычных consumers.

- `POST /admin/telegram/screenshots?requestId=…&revision=…&sessionId=…`, `Content-Type: image/png`,
  raw bytes. Revision берётся из авторизованного `GET /admin/telegram`.
- `GET /admin/telegram/screenshots/{requestId}` — сохранённый статус.
- Ответ: `{requestId,state,messageId,createdAtMillis,attachment?}`. `202` означает сохранение
  bytes и staged-записи в PostgreSQL, не Telegram-приём. Задания доставки создаются
  атомарно с привязкой к конкретному итогу; в legacy-режиме запись сразу pending.
- Другой payload/recipient/source под тем же ID отклоняется без перезаписи. Endpoint не
  принимает chatId, token, URL или локальный путь. GET не меняет статус.
- Staged PNG не выбираются самостоятельным worker. Их отправляет completion worker
  под тем же ownership lease/gate с повторной проверкой исходной привязки.
  До итога со ссылкой/при недоступности OpenCode PNG остаётся staged, не присваивается
  следующей произвольной сессии. Неверная/чужая/повторно использованная ссылка не даёт доступа к PNG.
  В таком случае доставляется полный текст с явным предупреждением о недоступном вложении,
  без файлов и без остановки доставки других сессий. Примеры ссылок в блоках кода не присоединяются.
- После прерывания `sending` становится `unknown`, без слепого повтора. Sent/unknown
  не выбираются повторно. Для альбома состояние и все messageId сохраняются атомарно;
  потеря ответа, неверный набор messageId или сбой фиксации не вызывают fallback/send retries.
  PNG и метаданные сохраняются; автоматического retention
  пока нет, политику удаления необходимо согласовать отдельно.

Проверки без реального Telegram/БД: `cargo test --locked --test screenshot_http`
и unit-тесты `screenshots`. Выделенная test DB без согласия не используется.
На Windows `screenshot_http` также запускает настоящий Windows PowerShell helper
JSON transport: HTTP без charset → stdout JSON → parser ссылки → `sendDocument`
локального Bot API fixture с исходными PNG bytes и русской подписью, без служебной ссылки.
Повторяемая общая проверка: `scripts/verify-screenshot-attachments.ps1` только через
общую `boy-scout/scripts/invoke-verify.ps1` блокировку с уникальным SessionId.
`-Postgres` — только после явного согласия на выделенную `ainbox_test`:
`tests/completion_attachments_postgres.rs` проверяет staged/dedup, изоляцию
origin/session, атомарную привязку и все messageId, полный Unicode-текст,
unknown после прерывания/reopen и отмену при смене revision.
Требуется отсутствие подключения Telegram в тестовой БД; чужую привязку тест не меняет.
Свой тестовый TelegramState восстанавливается и при ошибке проверки.
