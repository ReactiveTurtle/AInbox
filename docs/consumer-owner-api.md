# Owner UI и выдача consumer-ключей — незавершённый срез

## Статус14.12.2026

Пользователь согласовал защищённый UI создания/отзыва и отдельный admin API.
Исходники backend/UI добавлены; **к установке не готовы**. Rust не компилировался,
Clippy/HTTP/SQLx tests не выполнялись из-за Kaspersky blocker. Angular format/build
PASS. Первые Chrome-прогоны обнаружили transport replay создания. По решению пользователя
добавлен обязательный Idempotency-Key и атомарная дедупликация (см. ниже). Независимые
SQL/HTTP проверки нового пути PASS; Rust runtime этим не подтверждён.
После исправления readiness ожиданий теста обычный видимый Chrome прошёл полный
fixture-сценарий:9 checks PASS, без --disable-gpu; cleanup PASS. Это не Rust runtime
и не подтверждение готовой установки. Рабочие AInbox/OpenCode/Telegram не переключались.

## Подготовленный HTTP surface

Routes подключены только к SQLite core на127.0.0.1. Legacy serve/publisher/consumer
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

## UI и запуск после снятия blockers

Отдельная страница того же Angular UI: `/?view=consumers`. Она не вызывает legacy
`/admin/telegram` для проверки доступа и не маскирует отсутствующие core каналы.
Полный прежний экран Inbox/подключений в core не перенесён, это не замена legacy UI.
В core добавлен opt-in `AINBOX_UI_DIR`, по прежней static-shell схеме. Core unlock
направляет на consumer screen; legacy unlock по-прежнему на `/#telegram`.

Helper `scripts/open-settings.ps1` теперь принимает опциональный `-ExecutablePath`:
проверяет точный executable слушателя и Windows owner, не выдаёт grant произвольному
процессу на порту. Default target/debug и поведение legacy сохранены. Эти новые
core/OS grant пути пока не проверены runtime; не запускать их в production из-за
наличия исходников. Использование UI consumer token не требует/не передаёт admin cookie.

UI хранит секрет только в transient signal/readonly input, без localStorage,
sessionStorage, URL и логов. Hide/lock/401/pagehide очищают его. Уже сохранённый ключ
повторно не читается. При неизвестном исходе create требуется проверка списка/отзыв;
Chrome может повторить HTTP POST ниже уровня RxJS; обязательный стабильный ID и
серверная дедупликация добавлены именно для этого случая, не только busy guard UI.

## Проверки и повтор

- `tests/consumer_admin_sqlite.rs`:7 сохранённых, НЕ исполненных Rust/HTTP tests
  issuance/exact shared inbox/metadata/revoke, cookies/CSRF/Host/Origin/bearer denial,
  invalid/unknown grants/fields; новые4 проверяют single canonical header, повтор/
  changed body/revoke без секрета, concurrent winner/reopen и rollback admission.
  Прежние7 consumer tests также не запускались.
- `scripts/verify-consumer-access.ps1 -FormatOwned` прошёл own Rust formatting,
  Angular format:check и staged build `web/dist/consumer-access-verify/browser`.
- `scripts/check-consumer-access.cjs` — видимый Google Chrome, start-maximized,
  viewport:null, HTTP fixture без реальных секретов/сообщений/моделей.
- Частичный прогон с явным diagnostic `--disable-gpu` подтвердил первые5 групп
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

Повтор подготовленной проверки (может воспроизвести blockers, только isolated):

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-consumer-access.ps1'' -PlaywrightModule ''C:/Example Tools/node_modules/playwright'''
```

GPU diagnostic — только явный третий аргумент `--disable-gpu` у Node-сценария;
обычный сценарий/приложение этот флаг не включает. Cleanup управляет только PID от
собственного Playwright launchServer, не ищет и не останавливает Chrome по имени.
При невозможности подтвердить остановку собственный PID/ошибка сохраняются отдельно
в cleanup.json; HTTP fixture закрывается и в этом случае. Автоматически повторять
зависшие проверки или менять защиту ОС не следует.
