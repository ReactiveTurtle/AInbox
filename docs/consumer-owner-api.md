# Owner UI и выдача consumer-ключей — изолированно проверенный срез

Подготовленная SQLite-сборка заменяет прежний LocalAdmin grant входом владельца
по паролю и owner Bearer; она ещё не установлена на рабочем5220. Подробности и
ограничения — [owner auth](owner-auth.md). Описания cookie/helper ниже сохраняют
исторические свидетельства и не являются fallback нового UI. Producer/Consumer
credentials и grants остаются независимыми; initial grants Consumer пусты.

Архитектурное уточнение17.12.2026: Consumer — интеграция с отдельным от Producer
API регистрации/управления. Описанный здесь `/admin/consumers` остаётся защищённой
операцией владельца, не публичной саморегистрацией и не основанием выдать чужие inbox
новому клиенту. Общая оболочка UI не смешивает роли, bearer и owner cookie.
См. [архитектуру и фактическую готовность](integration-model.md).

Последующий [проверенный API-срез](role-registration-api.md) добавил саморегистрацию
`POST /v1/consumers` с пустыми initial grants и своими GET/DELETE `/current`.
Он не меняет описанные owner operations;17.12.2026 установлен на рабочем5220.

Следующий [owner реестр Producer/Consumer](integration-registry.md) добавил
`GET /admin/producers` и адресный `POST /admin/producers/{id}/revoke`, включая
отозванные Producer и независимость совпадающих ID разных ролей. Общий раздел
теперь «Интеграции» с совместимыми старыми ссылками. Изолированные native/UI проверки
прошли; затем с отдельного согласия обновлён рабочий5220 и проверен Windows grant/
Chrome. Consumer owner routes ниже не меняются; evidence в документе реестра.

## Статус 16.12.2026

Позднейший UI-срез: потребители перенесены в общий App (`/#consumers`) с тем же
постоянным меню и owner grant, что Inbox/Connections. Старый `?view=consumers` —
совместимый alias, не отдельный root. Проверены 10 consumer и 23 policy Chrome
fixture checks, workspace regression и read-only рабочий SQLite UI с настоящим
Windows grant. Static UI обновлён без перезапуска сервиса. Это не добавляет новый
API саморегистрации/выдачи начальных grants; полный реестр регистраций остаётся R010.

Пользователь согласовал защищённый UI создания/отзыва и отдельный admin API.
Native Rust/SQLite core скомпилирован, Clippy и HTTP-тесты прошли; SQLx не входит
в native graph. Прежний legacy Kaspersky blocker не является статусом этой сборки.
Изолированный SQLite/Memory LocalAdmin + реальный Angular подтвердил защищённый
owner-путь; политика интеграции дополнительно прошла полный адресный native pipeline
(см. [проверки core](core-api.md#выполненные-проверки-и-ограничения)). Это не реальные
Windows credentials, полный personal Inbox, установленный плагин или production.
R004 ожидает принятия человеком; готовность релиза/установки не заявляется.
Рабочие AInbox/OpenCode/Telegram не переключались. Обязательный Idempotency-Key
и атомарная дедупликация сохраняются: их потребность показали прежние Chrome
fixture-прогоны с transport replay создания.

## Подготовленный HTTP surface

Исторический вариант: routes подключены только к SQLite core на127.0.0.1. Legacy serve/publisher/consumer
routers не получают новых admin прав. Используется существующий LocalAdmin grant:
30-minute HttpOnly SameSite cookie, exact Host/Origin checks, write требует
`X-AInbox-Admin: 1`. Bearer key источника/потребителя не заменяет cookie.
Для owner responses выставляется no-store. Лимит admin JSON64KiB, неизвестные поля
отклоняются. Новые секреты в listing не возвращаются.

| Route | Подготовленная семантика |
|---|---|
| GET /admin/session | 204 при действующем grant, не выдаёт новый grant |
| GET /admin/consumer-inboxes | array `{inbox,sources:[{id,name}]}`; grant — на весь точный inbox, а не одно отображаемое имя |
| GET /admin/consumers | array `{id,name,createdAtMillis,revokedAtMillis,grants}` без token/hash |
| POST /admin/consumers | Обязательный Idempotency-Key; `{name,grants:[{inbox,canMarkRead}]}` →201 `{id,token}` только при первом сохранении; повтор →409 без секрета |
| PUT /admin/consumers/{id}/grants | `{grants:[...]}` →204, полная замена, пустой набор прекращает чтение;409 при неактивном ключе |
| POST /admin/consumers/{id}/revoke | 204, повтор сохраняет время отзыва; история не удаляется |

Ключи дают чтение и опциональную общую отметку прочтения. Publisher/source resolve,
ответы, permission approval и admin не следуют из этих grants. Новые inbox не
подключаются автоматически. Отозванная identity не восстанавливается заменой grants.

## Политика интеграции на той же owner-странице

`/?view=consumers` также показывает активные интеграции и отдельный per-connection
checkbox включения дочерних сессий, default OFF, только будущие completions после
последнего включения. UI использует `GET /admin/integrations` и адресный
`PUT /admin/integrations/{id}/notification-policy` с `expectedRevision`;
конкурентное устаревшее изменение получает 409, не перезаписывает новую политику.
Точный bool/cutoff/no-op контракт описан в [core API](core-api.md#политика-уведомлений-интеграции-itr-031).
Список не содержит token/hash/callback URL; имя задаёт источник, это не доверенная
идентичность. Integration publisher token, выдаваемые здесь consumer keys и
LocalAdmin cookie — разные полномочия: policy checkbox не расширяет inbox grants,
не выдаёт admin-права потребителю и не меняет scopes источника.

## Дедупликация создания — согласованный срез ITR-017/018

- Для каждого явного создания UI генерирует один `crypto.randomUUID()` и передаёт
  как единственный `Idempotency-Key`. Wire-формат:36 символов canonical lowercase
  UUIDv4; неизвестный/пустой/неправильный/повторный header →400. Нет fallback без ID.
  LocalAdmin authorize выполняется до обработки header/DB, сам ID прав не выдаёт.
- В SQLite добавлена `inbox_client_creations(request_id,client_id)`: UNIQUE/PRIMARY
  KEY, проверка UUID и FK с RESTRICT. Только успешное создание фиксирует запись.
  В одном BEGIN IMMEDIATE сохраняются admission/client/key_hash/grants. Сбой grants
  откатывает всё; неуспешная попытка не резервирует ID навечно. Прежние clients/
  hashes/grants не меняются, миграция additive, переноса рабочей БД не было.
- Прежде чем генерировать token, backend проверяет уже сохранённый ID. Повтор,
  в том числе с другим name/grants или после отзыва, возвращает409
  `{"error":"creation_already_admitted"}`. Client/grants не меняются, новый token
  не генерируется, прежний секрет не читается/не сохраняется обратимо.
- Нет TTL или автоматического удаления admission. Публичный API не удаляет client
  или его creation record. Область уникальности — этот экземпляр/файл БД, не все
  существующие установки AInbox. Exactly-once между копиями/внешними системами
  этим не обещается.
- UI считает409 неоднозначным итогом, сохраняет ID текущей попытки и не создаёт
  автоматически новый. После проверки списка/отзыва пользователь может явно
  разрешить **другое** создание с новым ID. Перезагрузка страницы не восстанавливает
  потерянный секрет; UI не хранит токен/ID в browser storage и не повторяет POST при
  загрузке страницы.

## UI и границы запуска

Раздел общей оболочки Angular: `/#consumers` (старый `/?view=consumers` сохранён как
alias). Он не вызывает legacy
`/admin/telegram` для проверки доступа и не маскирует отсутствующие core каналы.
Личные Inbox/Connections доступны в том же меню; это не подтверждает legacy workers.
В core добавлен opt-in `AINBOX_UI_DIR`, по прежней static-shell схеме. Core unlock
направляет на consumer screen; legacy unlock по-прежнему на `/#telegram`.

Helper `scripts/open-settings.ps1` теперь принимает опциональный `-ExecutablePath`:
проверяет точный executable слушателя и Windows owner, не выдаёт grant произвольному
процессу на порту. Default target/debug и поведение legacy сохранены. Эти новые
core owner-пути проверены с Memory LocalAdmin, но реальный Windows OS grant flow
этим не подтверждён; наличие исходников не разрешает production-запуск.
Использование consumer token через API не требует/не передаёт admin cookie.

UI хранит секрет только в transient signal/readonly input, без localStorage,
sessionStorage, URL и логов. Hide/lock/401/pagehide очищают его. Уже сохранённый ключ
повторно не читается. При неизвестном исходе create требуется проверка списка/отзыв;
Chrome может повторить HTTP POST ниже уровня RxJS; обязательный стабильный ID и
серверная дедупликация добавлены именно для этого случая, не только busy guard UI.

## Проверки и повтор

- `tests/consumer_admin_sqlite.rs`: 7 исполненных native Rust/HTTP tests — PASS;
  issuance/exact shared inbox/metadata/revoke, cookies/CSRF/Host/Origin/bearer denial,
  invalid/unknown grants/fields; новые4 проверяют single canonical header, повтор/
  changed body/revoke без секрета, concurrent winner/reopen и rollback admission.
  Все 7 consumer inbox tests также прошли. Это disposable SQLite/HTTP, не рабочие ключи.
- `scripts/verify-consumer-access.ps1 -FormatOwned` прошёл own Rust formatting,
  Angular format:check и staged build `web/dist/consumer-access-verify/browser`.
- `scripts/check-consumer-access.cjs` — видимый Google Chrome, start-maximized,
  viewport:null, HTTP fixture без реальных секретов/сообщений/моделей.
- Исторический частичный fixture-прогон с явным diagnostic `--disable-gpu` подтвердил первые5 групп
  assertions (создание, изоляция UI state, reload secret absence, изменение и
  снятие grants, подтверждённый отзыв). Затем воспроизвёл2 POST на один click при
  потерянном receipt. Это **не полный PASS**, не доказательство причины browser hang.
- Failed receipt: local receipt (not included).
- После ITR-018:20 schema checks PASS с шестью миграциями;7 отдельных SQL/HTTP
  creation checks PASS на Node SQLite3.53.1. Они используют те же неизменённые
  insert/admission SQL assets, что Rust include_str, и собственный file/HTTP fixture.
  Проверены rollback, UNIQUE/FK, upgrade, race двух независимых SQLite connections,
  file reopen, lost response/repeated header →409 без второго client/секрета.
  Это не Rust handler/auth/SQLx/UI runtime.
- Новые receipts:
  local receipt (not included),
  local receipt (not included).
- Обновлённый Chrome fixture передаёт обязательный ID/эмулирует409 на транспортный
  повтор и считает отдельно количество HTTP requests и identities. Первый прогон
  остановился на прежней race теста формы edit (до render загруженных checkbox).
  Ожидание формы исправлено. Финальный Chrome run:9 checks PASS, visible/maximized,
  viewport:null, disableGpu:false. Зафиксирован реальный transport retry с тем же
  UUID (4 POST на3 явных попытки создания), но без второй identity для lost receipt.
  Проверены unknown/no new ID, edit/clear grants, revoke, HTTP outage/recovery,
  lock/late response/401 и отсутствие browser storage/secret logs/external calls.
  Оба своих ресурса — Chrome и fixture HTTP — закрыты, общий lock освобождён.
- Chrome receipt:
  local receipt (not included).
  Снимок `consumer-access.png` рядом сделан после скрытия секретов и показан штатным
  image read. Это fixture со специальными test names, не рабочие обращения/ключи.

Повтор прежней Node HTTP fixture-проверки (не native Rust pipeline, только isolated):

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-consumer-access.ps1'' -PlaywrightModule ''C:/Example Tools/node_modules/playwright'''
```

Актуальная команда адресного native Rust/SQLite/Angular policy pipeline — в
[core API](core-api.md#выполненные-проверки-и-ограничения). Независимая HTTP/Chrome
policy-проверка дала 23 PASS и exit 0 со свежей Angular-сборкой; финальный native
wrapper использовал те же byte-identical assets, без новой UI-сборки. Его
wrapper/runner/verifier завершились с exit 0 и подтверждённым cleanup. Эти успешные
сценарии при данном documentation-only обновлении не повторялись.

GPU diagnostic — только явный третий аргумент `--disable-gpu` у Node-сценария;
обычный сценарий/приложение этот флаг не включает. Cleanup управляет только PID от
собственного Playwright launchServer, не ищет и не останавливает Chrome по имени.
При невозможности подтвердить остановку собственный PID/ошибка сохраняются отдельно
в cleanup.json; HTTP fixture закрывается и в этом случае. Автоматически повторять
зависшие проверки или менять защиту ОС не следует.
