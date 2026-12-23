# Предложение: сначала уведомления в Telegram

Статус18.12.2026: **отдельный внешний Consumer выбран владельцем**;
владелец поручил реализацию. Delivery engine ITR-073 изолированно проверен;
локальный CLI setup ITR-074 и continuous run ITR-075 изолированно проверены.
Общий UI/control и установка/autostart ещё не выбраны,
рабочего запуска нет.
Пользователь перенёс приоритет с публикации native-вопросов на получение итогов
в Telegram. Речь об информационной доставке, без ответов и permissions.

## Предлагаемый минимальный вариант

Отдельно запускаемый Telegram-адаптер, внешний Consumer AInbox, **не worker внутри
процесса AInbox**. Собственные Consumer регистрация/ключ и явно назначенные read-only
inbox grants; чтение только через loopback `GET /v1/consumers/inbox`, не через
Inbox repository/SQLite/owner cookie.
Уже выбранные reqwest/serde/SQLite используются без новых внешних libraries.
Для сохранения внешней границы Bot wire client находится в integration package,
не подключает core TelegramApi как runtime library. SecretStore/pairing setup
реализован отдельно в ITR-074; прежний Postgres/OpenCode TelegramSettings/worker не подключается.

Это внешний интеграционный клиент, а не новый внутренний микросервис ядра AInbox.
Рекомендуемый язык — Rust, без Node runtime и без возврата PostgreSQL. Его запуск,
остановка и состояние независимы от AInbox; установка/autostart согласуются отдельно.
У адаптера нет доступа к файлу БД или credentials рабочего AInbox. Вариант встроенного
worker отклонён владельцем и не реализуется. Альтернатива существующим snapshots —
сначала общий change-feed/Delivery API: эффективнее для большой истории, но это
отдельный новый контракт и более долгий путь до первого чата.

### Источники и первая доставка

- Галочки выбранных сессий/дочерних completion остаются в OpenCode Producer.
  Telegram не перечисляет native sessions и не знает OpenCode credentials.
- Владелец отдельно выдаёт Consumer read-grants точных inbox через существующие
  «Интеграции». Initial grants пусты; никакого доступа по имени Telegram/OpenCode.
- В выбранных completion-only inbox отправляются информационные entries с полным
  title/message и доступной адресацией. Тип completion не угадывается по тексту,
  messageId или названию источника. Question/requestId-содержащие обращения не
  превращаются в обычный итог; в этом срезе они не доставляются, UI явно объясняет
  ограничение. Отсутствие requestId не выдаётся за универсальный тип completion.
- По умолчанию после явного enable только новые обращения по сохранённой временной
  границе сервиса; старый inbox не рассылается. Нормальный restart сохраняет границу
  и очередь, не включает заново/не перерегистрируется. Pause отменяет не начатые
  отправки; новое enable не выпускает старую отменённую очередь.
- Новые grants не появляются автоматически для новых Producer-регистраций.
- Plain text без parse_mode и обещания reply. Длинный title/context/message
  разбиваются на части, весь исходный текст сохраняется, каждая часть ≤4096 UTF-16
  units (консервативная граница); части учитываются отдельно. Paid broadcasts нет.
- GET/отправка не выставляют readAt и не закрывают обращение. В этом варианте нет
  read-button, reply/permission кнопок и подсказки «ответьте, чтобы продолжить».

### Данные и журнал доставки

Внешний адаптер владеет **своим отдельным файлом SQLite**, не ainbox.sqlite3,
для конфигурации,
Consumer registration marker, границы enable, очереди частей, attempts и mapping
bot/chat/entry/part→messageId. Он не читает Inbox/Connections/Delivery таблицы AInbox.
SecretStore хранит bot token и Consumer key раздельно; журнал хранит только refs.
Ранее созданные legacy таблицы/секреты/данные не присваиваются новому адаптеру.

Сохранённое обращение остаётся источником восстановления через общий API.
Каждая полученная часть/операция фиксируется до внешней попытки. Сохранение
страницы и её discovery progress согласовано в транзакции собственного журнала;
один cursor не означает успешную отправку. Один Consumer не потребляет данные
другого; перезапуск не создаёт вторую отправку уже подтверждённых частей.

`pending → sending → sent(messageId)`; известный отказ отличен от `unknown`.
Timeout, обрыв после начала отправки или restart с незавершённым sending дают
unknown, не автоматический повтор. Части с подтверждённым messageId не повторять.
Нельзя обещать exactly-once; неизвестный Telegram messageId восстановить через
Bot API надёжно нельзя. Это отображаемая проблема, не скрытое «доставлено».
Повторы доказанно безопасных reads/cleanup допустимы; правила backoff/429 и
definitive rejection реализуются/проверяются явно, не бесконечным tight loop.

### Обнаружение актуальности без нового Consumer wire

Первый локальный вариант повторно читает `includeInactive=true` от after0
страницами≤100. Это **новый проход snapshot**, не append-only change feed; один
сохранённый nextAfter не используется для отслеживания изменения старых записей.
Каждая увиденная inactive entry сразу отменяет ещё не начатые parts и создаёт
сохраняемую очистку уже известных Telegram messageIds, не дожидаясь конца прохода.
Очистка имеет приоритет перед новой отправкой и не зависит от completion watch.

Перед каждой новой отправкой части дополнительно перечитывается существующая
страница `after=id-1&limit=1&includeInactive=true`: разрешено использовать только
ответ с тем же точным id и active. Другой/отсутствующий ID означает «не подтверждено»,
не obsolete. Между проверкой и Bot API остаётся гонка: уже начатая отправка может
завершиться после obsolete; сохранённый результат должен попасть в cleanup.

Успешные чтения предлагается запускать каждые2секунды после окончания прохода;
сбои — с ограниченным backoff, без намеренной задержки после уже подтверждённого
inactive. Это polling AInbox snapshots/Telegram Bot API, **не native OpenCode poller**.
Большая история/сеть могут увеличить задержку; мгновенное удаление не гарантируется.
Переход к change feed позже потребует отдельного решения, не скрытого fallback.

403/401/503/исчезнувшая запись не доказывают закрытие: новые sends блокируются,
ошибка явно видна. Не удалять доставленное лишь из-за неуспешной сверки. При pause
очистка ранее подтверждённых сообщений продолжает работать, пока bot подключён.
После disconnect/недоступности credentials очистку обещать нельзя.

Удаление всех известных частей через deleteMessage; при подтверждённом запрете
удаления заменить текст явным «Неактуально» и снять inline keyboard. Отсутствующее
сообщение — завершённая очистка; timeout/rejection редактирования остаются pending/
ошибкой. Не считать48h истечение успешным удалением. Unknown send без messageId
нельзя гарантированно очистить; это отдельный видимый остаток.

## Настройка отдельного Consumer — ещё не выбранный контракт

Consumer `/v1` wire **не меняется**. Адаптер сам вызывает `POST /v1/consumers`,
сохраняет свой ключ в собственном OS-store namespace, получает пустые initial
grants. Их владелец назначает в существующих «Интеграциях». Consumer key не даёт
прав управлять настройками бота, читать admin API или выступать owner.

Pending registration marker сохраняется до POST; потерянный response не вызывает
автоматическую повторную регистрацию. Сохранённая идентичность не означает grants,
online или доставку. Restart переиспользует её, отзыв не обходится новым ключом.

Ранее предложенные новые core `/admin/telegram/consumer` и `/delivery`, как и
включение legacy TelegramSettings в core, **сняты с предложения**: они предполагали
встроенный worker. Не добавлять их по умолчанию после выбора внешнего Consumer.
Для внешнего адаптера ещё нужно выбрать способ управления token/pairing/enable
и его интеграцию в общие «Каналы». Отдельный процесс сам по себе не разрешает
новую незащищённую admin-поверхность, независимый root UI или передачу Consumer
bearer в браузер. Если потребуется управляющее API между AInbox UI и адаптером,
его адрес/credentials/DTO должны быть согласованы отдельно от Consumer `/v1`.

Следующее решение после ITR-075/R024 подготовлено в
[ITR-079](../.agent-work/tasks/ainbox/ITR-079-external-consumer-ui-control-decision.md):
рекомендован same-origin защищённый bridge общего UI к management API отдельного
Consumer с отдельной control credential. Это **предложение**, не согласованный wire
и не разрешение на новые endpoints/dependencies. Первый срез — только чтение статуса,
не полное подключение. Альтернатива — сначала явно согласованный операционный CLI
launch без нового API; он не заменяет общие Каналы. Browser Consumer bearer/CORS
обход или возврат embedded/legacy worker не предлагаются.

Операция просмотра статуса не должна запускать polling/send, регистрацию или
внешнюю проверку бота. Реальный getUpdates для pairing требует явного согласия о владении polling;
webhook не удалять. Pairing token hash одноразовый с TTL, candidate подтверждается
в UI. Чужие/пересланные сообщения не подтверждают получателя. Входные обычные reply
не отправляются в Producer; UI/сообщение честно говорят, что ответы не поддержаны.

Экраны в общих «Каналах/Интеграциях», с существующим grant/help/menu, а не новый
root. Токен вводится только владельцем в защищённый UI, не в чат агента.

## Проверки и разрешение на рабочий запуск

До готовности: disposable AInbox core/SQLite + отдельный adapter/его SQLite +
настоящий Consumer HTTP + Bot API fixture,
отдельные роли/пустые grants/отзыв/общее read; дубли/restart/unknown/частичная длинная
отправка/inactive во время отправки/cleanup fallback. Visible maximized Chrome,
viewport:null: Каналы→подключение→Интеграции/grants→Каналы/enable→Inbox, общий grant
и меню сохраняются. fmt owned/Clippy/default tests/build под общей verify блокировкой.
Это не доказательство работы реального бота.

Отдельно после isolated PASS: согласовать установку и запуск внешнего адаптера;
если потребуется изменение AInbox UI/core — отдельно backup/install/restart5220
без потери БД/keys. Проверить владение выбранным ботом; подтвердить получателя/права/enable;
получить разрешение на первую реальную отправку и проверить Bot API messageId.
Не переносить автоматически bot token/offset/recipient из PostgreSQL/TodoGraph,
не менять работающий polling/webhook, не создавать model calls ради проверки.

Delivery engine: [integrations/telegram](../integrations/telegram/README.md).
Первый успешный isolated full pass c780321f98a24d4dbcac3fc19aa3b9c5:
11HTTP/file-SQLite scenarios,1unit, Clippy/workspace199passed/core build PASS;
общий fmt сохраняет baseline7legacy files. Внешние рабочие вызовы0.
Финальный full pass1cd0e1e3e0944d739ccb4dc8ee9b54b5:14HTTP/file-SQLite +1unit PASS,
workspace202passed/0failed/7ignored, Clippy/core build/owned fmt PASS, тот же legacy
fmt baseline. Subprocess1send→restart→0send и fault rollback/unknown/pause PASS;
cleanup5.9GiB PASS. Готовность всего приложения не заявлена: runnable executable/
setup/pairing/OS-store/common UI на том этапе отсутствовали. Pacing/429 policy для реального Bot API
ещё предстоит, сейчас definitive rejection автоматически не повторяется.

Внешнее размещение/роль Consumer выбраны владельцем; first engine disabled/no-history,
явные ticks без таймера. Упаковка/lifecycle, управление настройками и будущий период
polling ещё не выбраны. Согласие на реализацию не разрешает рабочую установку,
выдачу grants, чтение реальных секретов или отправку.

ITR-074: standalone exe и local setup проверены, receipt
`artifacts/telegram-consumer-verify/fd5fbb50e60d4e2391e039fcaf97e69d/receipt.json`.
21HTTP/file-SQLite +1unit +real CLI/own temporary Windows credential probe PASS;
workspace209passed/0failed/8ignored, Clippy/standalone+core build/owned fmt PASS,
тот же full-fmt baseline. Helper Init/owner-only ACL/Status/origin/junction checks
отдельно PASS без повторения Cargo. Candidate сохранён, не установлен.
Саморегистрация через `/v1/consumers`, plaintext/env fallback отсутствует; initial
grants пусты, proof hash/TTL/candidate confirmation в своём setup SQLite.
Есть только явный `run-once`, не непрерывная доставка; common UI/control API,
scheduler/pacing/429 и рабочее подключение остаются отдельными границами.

ITR-075: continuous run/pacing/durable429/graceful watch-stop проверены, receipt
`artifacts/telegram-consumer-verify/b334ced1da4e4a95afb3af3fbddba22b/receipt.json`.
34HTTP/file-SQLite +1unit/explicit CLI PASS; workspace222passed/0failed/9ignored,
Clippy/build/owned fmt PASS, full fmt — прежний baseline. Controlled separate
process stop/resume не повторяет delivery; physical Windows Ctrl+C/live Bot API
не проверены. Установка/common UI/autostart/реальное подключение остаются отдельно.
