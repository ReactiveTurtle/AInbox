# Один Telegram-бот для независимых AInbox

Статус: исторически согласованный и проверенный hub-эксперимент; **не соответствует
последнему требованию R046 и не выбран для рабочего включения**. После полного
прогона владелец уточнил «У каждого устройства свой приёмник» и выбрал «Каждый
напрямую»: без общего узла и связи между ПК. Не устанавливать hub-пакет как
решение R046. Рабочая установка не переключена. Ниже сохранён исследованный
альтернативный контракт и его фактические проверки, не приёмка результата.
Один Telegram-пользователь, один бот, минимум два независимых
AInbox. Их БД, Consumer grants, действия и очереди не объединяются.

## Граница

Внешний `ainbox-telegram` получает дополнительный явный режим hub: единственный
Bot API poller и адресный транспорт. Это не новое ядро AInbox, не federation,
не синхронизация inbox и не proxy произвольных URL. Обычный single-device режим
сохраняется и не требует hub. Новый отдельный executable/framework не нужен.

На каждом ПК остаются existing Telegram Consumer engine/journal и локальный
Consumer API AInbox. Меняется только Bot transport: вместо прямого Bot API он
обращается к hub. Между ПК нет прямой связи и входящих портов. Hub не получает
Consumer/Producer/admin/native credentials и не читает core DB на любом ПК.

## Адресация и безопасность

- У каждого устройства стабильный случайный ID, отдельный отзываемый ключ
  `ainbox_device_` +256бит и видимая подпись. Hub хранит только SHA256 ключа;
  raw key показывается один раз, на ПК хранится в существующем OS-store.
- Только hub хранит Bot token, в существующем OS-store. Первый рабочий host —
  поддерживаемый приложением Windows; Linux secret-store/deployment не обещаются.
- Подпись добавляется к сообщениям для человека, но не используется как ключ.
  Hub сохраняет проверенную связь `(bot, chat, messageId) -> deviceId`; исходный
  local entry/request/operation остаётся в journal соответствующего устройства.
- Нельзя изменить/удалить чужое сообщение, подтвердить чужой callback, читать
  чужие updates или подменить deviceId телом запроса.
- Входящие сообщения допускаются только от уже подтверждённого private user/chat
  hub. Каждое устройство дополнительно проходит existing одноразовую `/start`
  привязку; challenge маршрутизируется по сохранённому hash, не по имени ПК.
- HTTPS для удалённого клиента, HTTP только literal loopback. Redirect/proxy/retry
  не включаются. Hub слушает loopback; внешний HTTPS endpoint/reverse proxy,
  сертификат, firewall и установка требуют отдельного deployment consent.

## Additive API только внешнего Telegram-адаптера

Никакие URI/DTO ядра `/v1/producers`, `/v1/consumers`, `/admin` не меняются.
Hub API использует отдельный credential, не токен интеграции AInbox.

| Endpoint | Поведение |
| --- | --- |
| `GET /v1/device` | Своя device identity/label и проверенная identity общего бота, без секретов |
| `POST /v1/device/pairing` | Hash одноразового device challenge + срок не больше5мин, без raw code |
| `POST /v1/device/bot/{method}` | Allowlist Bot API JSON, Bearer отдельного устройства |

Allowlist: `getMe`, `getWebhookInfo`, `getUpdates`, `sendMessage`, `editMessageText`,
`deleteMessage`, `answerCallbackQuery`. Не поддерживать произвольные Bot methods,
callback URL, webhook reassignment, файлы и чтение чужих чатов. Existing typed
questions/completion/text replies используют эти методы без копирования workflow.
`getUpdates.offset` подтверждает только сохранённую выдачу своего устройства;
это не общий Telegram offset. Общий Bot API offset продвигается только после
transactional staging адресных updates. Чужой/нераспознанный текст не применяется
и не удаляется. Неадресованный текст без Reply не выбирает «последний ПК».

## Надёжность и lifecycle

SQLite hub принадлежит только транспорту, не содержит AInbox inbox. Отдельные
device cursors/queues, message mapping, callback ownership и pairing hashes
переживают restart. Offline устройство не теряет ответы при чтении другим ПК.
Отзыв блокирует key и его pending delivery; не меняет другие устройства и local
history. В этой итерации нет автоматической чистки истории/смены retention.

Клиент не повторяет send после unknown. Внешний POST, уже принятый hub, не
отменяется при disconnect HTTP caller; shutdown дожидается начатого I/O. После
unknown отправки нельзя обещать восстановление неизвестного messageId/exactly-once.
Existing local action journal сохраняет operation ID/no replay, проверяет свежесть
и локальные grants перед native действием. Hub не исполняет действие агента.

Enrollment/revoke устройств — локальные owner CLI команды hub, не открытая
регистрация без прав. Подключение устройства — explicit CLI с key через stdin;
токен не принимается в args/env/чате. Нельзя молча переключать существующий direct
profile с отправленными карточками: сохранность mappings/cursors проверяется
отдельно до рабочего перехода. Multi-device mode не включает autostart.

## Операционная поверхность среза

Команды того же `ainbox-telegram.exe`, не новый сервисный пакет:

```text
ainbox-telegram --state-dir <hub-profile> hub-enroll <подпись-ПК>
ainbox-telegram --state-dir <hub-profile> hub-devices
ainbox-telegram --state-dir <hub-profile> hub-revoke <device-id>
ainbox-telegram --state-dir <hub-profile> hub-serve http://127.0.0.1:<port>/ --polling-ownership-confirmed
ainbox-telegram --state-dir <device-profile> hub-connect https://<configured-hub>/ --key-stdin
```

Это не команды для немедленного изменения текущей установки. Все каталоги —
абсолютные, заранее созданные, принадлежат текущему пользователю. Hub owner
команды выполняются при остановленном hub под той же блокировкой профиля;
автоматического stop/restart или web enrollment нет. `hub-devices` не возвращает
ключи. `hub-enroll` выдаёт отдельный secret один раз: передавать только защищённым
способом в stdin клиента, не сохранять в Git/логах/URL и не присылать агенту.

Hub использует отдельный профиль с уже явно подтверждённым private получателем:
existing `init`, `bot --token-stdin`, `pair --polling-ownership-confirmed`,
`poll-pair`, `confirm`. `register`, `enable` и Consumer credentials hub не нужны.
Loopback core URL, обязательный для existing `init`, в hub-режиме не вызывается.
Профиль с существующим delivery journal не превращается в hub автоматически.

На каждом ПК `hub-connect` выполняется до настройки Bot/direct delivery journal.
При уже настроенном control-link его можно сохранить. Затем работают прежние
саморегистрация Consumer (initial grants пусты), `/start` pairing/confirmation и
управление через защищённый AInbox UI/adapter control: read/action grants,
delivery и отдельно replies. Подключение к hub само по себе их не включает.

Single-device direct профиль продолжает работать прежним способом. В этой
итерации намеренно запрещён in-place rebind уже отправленных direct карточек:
`Conflict`, а не потеря mappings/cursor. Для рабочего перехода текущего экземпляра
нужны отдельный согласованный план сохранности и разрешение на остановку direct
poller. Нельзя одновременно запускать его и hub тем же bot token.

Подпись ПК добавляется транспортом к тексту, не меняет callback payload и не
обрезает сообщение. При входящем Reply с известным bot messageId hub удаляет
только свою точную подпись из quoted bot card перед локальной обработкой;
пользовательский текст не меняется. Благодаря этому existing exact-card freshness
проверка остаётся прежней и не подменяется доверием к имени ПК.

## Проверка среза

Два реальных disposable AInbox HTTP/SQLite и два local adapter journal, один fake
Bot API и один hub. Совпадающие local entry IDs не путаются. Проверить кнопки,
свободный Reply и адресные native fixtures, дубли, offline/restart, stale, grants,
отзыв/чужой key/chat/message/callback, webhook conflict и unknown без повторов.
Полный guarded fmt/Clippy/workspace/build, сохранение exe и owning cleanup.
Рабочий bot/native/core, действующие настройки и автозапуск не менять.

Финальный guarded receipt:
`artifacts/telegram-multi-device/fa88ace66592403dae9bab68acfb62cf/receipt.json`.
12multiDevice/11questionFlow, fmt, Clippy, workspace tests, build, native CLI help
и whitespace PASS. Среди сценариев — actual hub server poll/shutdown/reopen,
same local IDs на двух core/SQLite, точные native answers, offline/restart,
чужие credentials/messages/callbacks, сохранение отзыва, stale/grants, shared429,
unknown без повторной отправки и disconnect принятого send.

Candidate: `candidate/ainbox-telegram.exe` в том же каталоге evidence,
SHA256 `91A04D97213630DC88C6420D4F9F70278EA309E07A0A4FD1752FB9D03EF0CD08`.
PDB/receipts сохранены; owning cache cleanup8.3GiB завершён. Реальных Telegram/
native/model вызовов и working restart нет. Два физических ПК, внешний HTTPS
front, рабочая миграция direct mappings и запуск на выбранном постоянном узле
не проверены и не входят в этот PASS; это остаток рабочего включения R046.

## Зависимости

Axum/reqwest/Tokio/rusqlite/sha2/getrandom уже присутствуют; новых зависимостей
не требуется. Проверенный поиск готовых Telegram SDK и Bot API proxies не дал
решения, которое само разделяет updates одного бота по независимым устройствам
с ownership/no-replay. Например TG Bot Gate описывает multi-bot allowlist proxy,
не этот routing. Не подключать полный SDK или внешний hosting ради allowlist
существующих HTTP methods. Источники: Telegram Bot API/getUpdates и
https://railway.com/deploy/telegram-bot-api-gateway (прочитаны24.12.2026).
