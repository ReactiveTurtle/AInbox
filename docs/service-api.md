# Первый серверный срез AInbox

**Исторический контракт legacy PostgreSQL.** Ниже описаны прежние маршруты,
cookie и helper, а не новая авторизация SQLite. Для подготовленной, ещё не
установленной сборки `serve-core` см. [owner auth и явное прочтение](owner-auth.md)
и [core API](core-api.md). Старые команды не запускают новый owner-путь.

Это фундамент самостоятельного сервиса, **не завершённая интеграция** OpenCode,
Telegram или TodoGraph. Срез хранит обычные уведомления. Вопросы, разрешения и
продолжение сессий получат отдельные типизированные действия; переданный
публикующим клиентом `sessionId` никогда не является таким действием.

Добавленный API-срез адресных вариантов и ответов описан отдельно в
[`addressed-choices-api.md`](addressed-choices-api.md). Он не подменяет native-вопросы,
permissions или выполнение workflow; Telegram-кнопки и TodoGraph-подключение этих
обращений в этот срез не входят.

Обычные текстовые ожидания workflow имеют отдельный контракт
[`text-workflow-requests.md`](text-workflow-requests.md): владелец публикует ожидание,
AInbox доставляет и хранит Reply, владелец проверяет актуальность и подтверждает
применение. Это не выбор варианта и не native OpenCode question.

## Хранение и доступ

- Rust + Axum 0.8.9 + SQLx 0.9.1, PostgreSQL. SQLite backend не используется.
- Заявленный MSRV — Rust 1.94; текущая локальная проверка — на 1.99.1.
- `AINBOX_DATABASE_URL` задаёт **выделенную** БД и разрешённую роль. Создание БД/роли
  и переключение чужих приложений не выполняются автоматически.
- В БД сервис создаёт свою схему `ainbox`; его история SQLx-миграций также находится
  в ней. Серверные таблицы других приложений не читаются и не изменяются.
- Уведомление и один `notification_outbox` фиксируются в одной транзакции. Outbox
  пока не отправляется в Telegram; `201` означает сохранение, не доставку.
- Одна запись consumer задаёт конкретный inbox, имя источника и права `read`/
  `publish`. Ключ — 256 случайных бит OS CSPRNG с префиксом `ainbox_`; в БД хранится
  только SHA-256. Он показывается один раз при локальном создании.
- Ключи выдаются/отзываются локальным CLI с доступом к выделенной БД, не открытым
  HTTP admin endpoint. UI Telegram не выдаёт и не заменяет consumer keys.
- Передавайте ключ в `Authorization: Bearer …`, не в URL. Consumer API не использует cookies
  и отклоняет браузерные запросы с `Origin`; серверный клиент TodoGraph сможет
  обращаться к нему без передачи секрета в браузер. Ответы имеют `Cache-Control: no-store`.
- Первый сервер слушает только явно переданный loopback-адрес. Внешний bind,
  публичное размещение и TLS termination этим срезом не разрешаются.

## Swagger / OpenAPI

На том же loopback origin доступны `/swagger-ui/` и `/api-docs/openapi.json`.
Это генерируемая документация уведомлений и адресных вариантов, не admin UI, не
новые действия OpenCode/Telegram. Spec/UI не требуют ключа и не содержат реальных
обращений, DSN или credentials. Consumer endpoints сохраняют Bearer-проверку и
запрет `Origin`; CORS не включён. **Authorize** принимает consumer key только
в память страницы (`persistAuthorization=false`). Try it out разрешён только GET;
POST/PUT можно изучить, но нельзя выполнить из Swagger UI.

TodoGraph может быть одновременно источником и читающим потребителем с правами
`read-publish`. Явная отметка прочтения общая у обращения; сама выдача и доставка
не забирают уведомления у других потребителей.
Assets vendored, внешнего validator/CDN нет, переопределение spec/config через
query выключено. К документации также применяется `Cache-Control: no-store`.
Внешний bind/TLS termination этим подключением не разрешены.

Итоговая согласованная связка: utoipa 6.0.0, utoipa-swagger-ui 10.0.2,
vendored 0.2.0; MSRV crates 1.88 совместим с заявленным Rust 1.94. Первоначальная
5/9 связка заменена по отдельному согласию из-за advisories сборочного zip 3;
итоговый zip — 9.7.3. Все 226 registry packages итогового lock проверены OSV:
нет известных advisories (`artifacts/swagger/dependency-audit.json`). Это не
полный аудит безопасности/JS. UI/GET/401/config проверены в видимом Chrome;
повтор — `scripts/check-swagger.cjs`, команда и ограничения в README.

## Команды CLI

```powershell
cargo run --locked -- serve 127.0.0.1:5218
cargo run --locked -- key create todograph personal read-publish
cargo run --locked -- key create another-reader personal read
cargo run --locked -- key revoke <consumer-id>
```

Все команды требуют `AINBOX_DATABASE_URL` в окружении процесса; не записывайте
DSN с паролем в командную строку, shell history или репозиторий. Создание ключа
возвращает `{consumerId,key}`: этот stdout содержит секрет и не предназначен для
логирования. Уже занятое имя в этом inbox не заменяет ключ. Отзыв блокирует
следующие запросы; он не отменяет уже исполняющуюся операцию и не удаляет историю.
Ротация/несколько ключей одного consumer пока не реализованы.

### Локальный профиль Windows

На этой машине подготовлены PostgreSQL 18 `127.0.0.1:5433`, отдельные БД
`ainbox`/`ainbox_test` и роль `ainbox_app`. Роль не superuser и не имеет
CREATEDB/CREATEROLE/REPLICATION/BYPASSRLS. Обе БД принадлежат ей, публичный доступ
к этим новым БД отозван. PostgreSQL 17, чужие БД/роли и серверная аутентификация
не менялись.

Разовый локальный скрипт `scripts/initialize-local-postgres.ps1 -AdminCredential (Get-Credential)`
(не входит в Git)
создаёт только этот фиксированный scope. При существующем имени БД/роли или
локальном профиле останавливается до перезаписи. Пароль приложения генерируется
OS CSPRNG; хранится как PSCredential через Windows DPAPI и user-only ACL в
`%LOCALAPPDATA%\AInbox\database.credential.clixml`. Рядом `database.json` содержит
только несекретные параметры. Административное соединение/пароль не сохраняются.
Это dev-подготовка для текущего Windows-пользователя, не общий установщик.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/run-service.ps1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/check-postgres.ps1 -UseLocalProfile
```

Первый скрипт запускает собранный debug executable на `127.0.0.1:5218`, передавая
соединение только окружению дочернего процесса. Второй выбирает `ainbox_test`,
запускает реальный PostgreSQL тест и восстанавливает прежнее окружение. Профиль
не передаётся TodoGraph: тот должен получить consumer API key, не пароль БД.
Debug executable не следует оставлять запущенным во время его пересборки; проверять
PID/путь своего процесса, не останавливать любой процесс по номеру порта.

## HTTP

`GET /health` не требует ключа; проверяет доступность хранилища. Маршруты `/v1/…`
требуют разрешённый consumer key. Некорректный/отозванный ключ — `401`, недостающие
права/браузерный Origin — `403`; недоступное хранилище — `503` без DSN или SQL в теле.

### Публикация

`POST /v1/notifications`, JSON:

```json
{
  "externalId": "completion-42",
  "title": "Сессия завершена",
  "message": "Точный итоговый пользовательский текст.",
  "sessionId": "ses_example"
}
```

`externalId` — 1–200 символов, `title` — 1–240, без управляющих символов. Внешние
пробелы этих полей и sessionId нормализуются. `sessionId` необязателен; при наличии
он непустой, до 200 символов, тоже без управляющих символов. Сообщение сохраняется
**точно**, включая внешние пробелы/переводы строк: не blank и максимум 1 MiB UTF-8.
Лимит JSON-тела — 2 MiB; текст не сокращается молча. Неизвестные поля запрещены.

Источник берётся из аутентифицированного consumer, а не из произвольного поля
`source` клиента. `externalId` уникален для него. Новая запись возвращает `201`,
точный повтор — ту же запись с `200`; другой текст под тем же ID — `409` без
перезаписи. После неизвестного результата HTTP повторяйте с тем же ID и данными.
Запрос не выполняет callback, не выдаёт permissions и не отправляет model prompt.

Запись содержит `id`, `source`, `externalId`, `title`, `message`, `sessionId`,
`createdAtMillis` и `readAtMillis`. Время — Unix milliseconds. `readAtMillis`
относится к общему обращению и одинаково видна всем разрешённым читателям inbox.

### Чтение

`GET /v1/inbox?after=0&limit=50&includeInactive=false` возвращает `{items,nextAfter}`. `after` —
неотрицательный ID, `limit` — 1–100. Порядок возрастающий, cursor exclusive;
`nextAfter:null` завершает доступную страницу. Для последующего опроса клиент
сохраняет ID последней увиденной записи, не сбрасывает его в 0 из-за null.

Чтение не помечает запись прочитанной и не забирает её у других потребителей.
Активная выдача также исключает текстовые обращения и варианты в статусах
`applied`, `rejected`, `cancelled`, независимо от имени источника. `pending` и
`answered` остаются: сохранённый ответ ещё может ожидать применения владельцем.
`includeInactive=true` сохраняет доступ к полной истории; адресное чтение исходного
обращения и его ответа не меняется. Обычное уведомление не закрывается по возрасту
или факту прочтения. Фильтр применяется до пагинации ко всем разрешённым читателям.
Публикации сериализуются короткой транзакционной блокировкой таблицы, чтобы порядок
выделения ID совпадал с commit: иначе поздний commit меньшего ID теряется за
монотонным cursor. Эта блокировка не блокирует обычный SELECT.

`PUT /v1/notifications/{id}/read` отдельно фиксирует общую отметку прочтения человеком.
Повтор из любого канала сохраняет первое время. Запись другого inbox не раскрывается (`404`).
Потребитель без права чтения не может помечать записи прочитанными.
Миграция сохраняет самое раннее старое явное прочтение из consumer receipts;
сами исторические receipts не удаляются. Отметка не закрывает вопросы/permissions,
не применяет ответы и не меняет курсоры. Для нового явного прочтения native completion или workflow text
транзакционно создаётся [задание уборки сообщения Telegram](telegram-processed-cleanup.md):
история остаётся в AInbox, удаление/короткая отметка выполняется асинхронно.
Обычные уведомления и уже прочитанная переписка задним числом не очищаются. Прочтение
текстового запроса само по себе оставляет его pending; это не ответ.

### Completion lifecycle

По умолчанию из выдачи исключаются superseded completion. `includeInactive=true`
добавляет историю, не меняя общую отметку прочтения. Дополнительные поля
записи: nullable `supersededAtMillis` и nullable `completion` с `idleMessageId` и
`messageId`. Nullable response fields всегда присутствуют. Публикующий HTTP DTO
их не принимает; обычные sessionId остаются атрибуцией, не native-действием.

Фоновый collector подключается через явную локальную конфигурацию (README),
проверяет native origin/session/ownership и сверяет текущий turn. Scope записи —
publisher + native origin + session, дедупликация — дополнительно idle ID.
Продолжение переводит старую запись в неактивную и отменяет outbox в одной
транзакции. История не удаляется и прочтение автоматически не выставляется.
Уведомления с подтверждённым `metadata.ainbox.createdBy=todograph` не создаются.

Для UI/кеширующего клиента cursor по новым ID не является change feed: удаления
из активного набора нужно видеть сверкой страниц активного списка с after=0.
После разрыва collector сверяет доступное состояние; полнота промежуточных turn
не обещается. При недоступном OpenCode storage API продолжает работать; его health
не является доказательством успешной collector-сверки.

## Отдельный административный контракт Telegram

Не часть consumer API или Swagger Try it out. На `127.0.0.1` доступны:

| Метод | Путь | Действие |
| --- | --- | --- |
| POST | `/admin/unlock` | одноразовый form grant от local file (`Origin:null`), cookie и303 на `/#telegram` |
| POST | `/admin/lock` | отозвать текущую cookie session |
| GET | `/admin/telegram` | сохранённое состояние без token и кода |
| PUT | `/admin/telegram` | `{token,expectedRevision}`; проверить и заменить подключение |
| POST | `/admin/telegram/check` | `{revision}`; getMe/getWebhookInfo, без polling |
| POST | `/admin/telegram/disconnect` | `{revision}`; удалить подключение, не отзывать BotFather token |
| POST | `/admin/telegram/pairing` | `{revision,pollingOwnershipConfirmed:true}`; новый5мин код, сброс получателя |
| POST | `/admin/telegram/pairing/check` | `{revision}`; getUpdates с durable cursor/proof |
| POST | `/admin/telegram/pairing/confirm` | `{revision,pairingId,userId,chatId}`; отдельное подтверждение кандидата |
| POST | `/admin/telegram/test` | `{revision}`; фиксированный тест только подтверждённому получателю |

Кроме unlock, обязательны30мин HttpOnly/SameSite=Strict cookie и точный Host.
Изменения требуют Origin этого origin и `X-AInbox-Admin:1`; cross-origin/site
запросы отклоняются. Consumer key не подходит. Public HTTP не создаёт grant:
только локальный `scripts/open-settings.ps1` с Windows Credential Manager.
Cookie ограничена Path=/admin и не авторизует `/v1/…`. Reload сохраняет разрешение,
restart его сбрасывает. Состояние/получатель хранятся в собственной PostgreSQL,
секреты — в Windows Credential Manager. Нет plaintext fallback для других ОС.

View: `{revision,bot,recipient,pairing,deliveryEnabled:false}`; bot — `{id,username,name}`,
recipient/candidate — `{userId,chatId,name}`, pairing — `{id,expiresAt,candidate}`.
Nullable поля остаются в JSON. Unix время в milliseconds; ID Telegram — числовые.
Начало привязки возвращает `{settings,command}`; command показывается только один
раз, в storage лишь hash. Новый code/revision инвалидирует старый proof. Дубли
подтверждения того же кандидата не применяют действие повторно. Отправка теста —
отдельное явное действие, при неизвестном HTTP исходе возможен дубль внешнего сообщения.

GET состояния не вызывает Telegram и не подтверждает доставку. webhook блокирует
привязку и не удаляется; polling требует явного согласия и не запускается в фоне.
409 polling прекращает текущую проверку без автоматического retry/takeover.
Отсутствие409 не доказывает отсутствие другого потребителя. Коды/кандидат/offset
фиксируются с generation CAS; offset подтверждается Telegram только следующим poll.
Внешние ошибки/URLs с token не возвращаются и не логируются. Типичные ошибки:
401 session expired,403 browser guard,400 invalid token/proof,409 stale/webhook/polling,
502 Telegram unavailable,503 PostgreSQL/OS credential store unavailable.

Проверены настоящий HTTP/Axum + PostgreSQL + Windows credentials + visible Chrome
с локальным Telegram fixture. Реальные Telegram, авария между двумя разными
хранилищами и другие ОС не проверялись. Если процесс аварийно завершится между
записью credential и metadata, возможен orphan credential; при неизвестном commit
подключение может потребовать повторного ввода token. Надёжная доставка outbox
и миграция старых интерактивных сообщений этим срезом не обещаются.

## Проверки

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

`tests/inbox_http.rs` использует настоящий локальный HTTP и заменённое хранилище:
проверяет API/авторизацию/изоляцию/повторы, **не** доказывает PostgreSQL persistence.

`tests/inbox_postgres.rs` явно ignored по умолчанию. Для реальной проверки
на согласованной выделенной БД:

```powershell
cargo test --locked --test inbox_postgres -- --ignored
```

Требуется `AINBOX_TEST_DATABASE_URL`. Тест мигрирует схему `ainbox`, создаёт случайный
изолированный test inbox и собственные consumer keys/уведомления, проверяет
конкурентный повтор, один outbox, общее явное прочтение при независимой выдаче,
реконструкцию сервиса и отзыв.
После успешной проверки собственные ключи отзываются. Таблицы/БД/роли не удаляются;
тестовые записи сохраняются в своём случайном inbox, без Telegram-доставки.

На Windows можно ввести подключение в отдельном локальном окне:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/check-postgres.ps1
```

Скрипт спрашивает адрес, порт, выделенную тестовую БД/роль и скрытый пароль.
Он не сохраняет соединение, не печатает ошибки с credentials, временно передаёт
DSN тесту и восстанавливает прежнее окружение процесса. Не меняет настройки
работающих PostgreSQL 17/18 и не создаёт базу/роль. Для нелокального адреса требует
`sslmode=verify-full`. Поддержка конкретного подключения подтверждается только
успешным отдельным PostgreSQL тестом, а не синтаксической проверкой скрипта.

### Проверенный результат на этой машине

`cargo build`, fmt, Clippy и полный `cargo test --workspace --locked -- --include-ignored`
с выбранным тестовым подключением прошли: 35 passed, 0 ignored. Настоящий PostgreSQL
тест отдельно также PASS (`artifacts/postgres-check/local-profile-20261119-01.json`).
Бинарный сервис проверен с БД `ainbox`: `/health` вернул `ok`, чтение inbox без
ключа дало `401`. Его собственный проверочный debug-процесс после проверки остановлен;
evidence — `artifacts/service/local-20261119/runtime.json`. Автостарт не устанавливался.
