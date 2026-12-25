# SQLite Inbox Core: регистрация интеграций

## Статус

Архитектурное уточнение17.12.2026: описанная здесь `/v1/integrations` регистрация —
**Producer**, не универсальная регистрация двух ролей. Consumer — тоже интеграция,
с отдельным API регистрации/управления; текущие `/admin/consumers` —
owner provisioning, не его саморегистрация. Первый [раздельный контракт](role-registration-api.md)
теперь согласован и добавлен: `/v1/producers` и `/v1/consumers`, старые пути совместимы,
initial Consumer grants пусты. Новый API-срез проверен через HTTP/SQLite и отдельный
CLI-процесс с restart; рабочий5220 не обновлялся.
Ниже сохранён прежний совместимый wire Producer. Роли, Telegram Consumer и границы
описаны в [модели интеграций](integration-model.md).

Ниже сохранены границы первоначальных изолированных проверок. Позднейшая локальная
установка и реальный completion в SQLite/UI описаны в [руководстве](plugin-installation.md)
и [workspace](workspace.md); они не подтверждают ещё отсутствующие Consumer actions,
саморегистрацию Consumer, Telegram-адаптер или provider callbacks. Старый рабочий5218
выведен из эксплуатации по отдельному решению пользователя, не мигрирован этим API.

SQLite core собран и проверен в изолированных native-сценариях, включая HTTP и перезапуск копии executable. Это не проверка установленного приложения или переключение рабочего экземпляра. Прежняя AV-цепочка legacy остаётся неразрешённой; её отсутствие в native graph не доказывает безопасность старого PE.

R004 (политика дочерних сессий, owner checkbox и её применение источником) проверен изолированно; принятие этого результата человеком ещё ожидается. Принятие прежнего native core не означает принятия всего R004 или готовность релиза.

`serve-core` — режим того же `ainbox` executable, не микросервис и не второй backend в одном запросе. Он предоставляет SQLite Inbox API и регистрацию. При привязке именно к IPv4 `127.0.0.1` также подключаются owner auth, consumer admin routes, личный `GET /admin/inbox`, управление Telegram control и durable action dispatcher к зарегистрированным Producer. На других loopback адресах owner surface не подключается. При заданном `AINBOX_UI_DIR` подключается собранный UI. PostgreSQL и встроенные OpenCode/Telegram/VK workers не подключаются. Старые `serve`/`key`/`all` и PostgreSQL feature удалены; совместимые `/v1` aliases остаются.

Режим принимает loopback-адрес, например `ainbox serve-core 127.0.0.1:5220`. Проверялась копия нового executable; старый executable может этот режим не поддерживать.

БД — `ainbox.sqlite3` рядом с executable, не в cwd и не внутри binary. Каталог должен быть доступен на запись; fallback на PostgreSQL/другую папку или запуск от администратора не выполняются. `AINBOX_DATABASE_URL` и настройки OpenCode для core не используются. Если задан `AINBOX_UI_DIR`, каталог должен содержать `index.html`, иначе запуск отклоняется. Секреты адаптеров не переносятся в SQLite. При WAL действуют прежние правила backup `-wal/-shm`.

## Регистрация

`POST /v1/integrations`, без Authorization, кода и approval:

```json
{"name":"Мой агент","apiBaseUrl":"http://127.0.0.1:6300/provider/"}
```

`name` — 1–120 символов после trim, без controls, Unicode допускается. `apiBaseUrl` — абсолютный HTTPS либо loopback HTTP (localhost/loopback IP), до 2048 bytes, без userinfo/query/fragment и controls. Базовый путь допускается, завершающий `/` нормализуется. Адрес только сохраняется; DNS/HTTP/проверка наличия API не выполняются. Наличие URL не означает готовность будущей обратной доставки или разрешение обходить её сетевую политику.

Body limit 16 KiB, неизвестные поля отклоняются. Клиент не может выбрать inbox, права, существующий ID или callback credentials. Origin и Sec-Fetch-Site отклоняются как browser requests; это существующая граница server API, не код подключения/approval. CORS и публичный bind не включаются.

Ответ `201` после атомарной фиксации consumer identity и metadata:

```json
{"id":42,"token":"<secret-returned-once>"}
```

Токен — тот же 256-bit CSPRNG bearer формат `ainbox_…`, в БД только SHA-256. Сервис не логирует registration body/response. Каждый POST создаёт новую идентичность с отдельным server-generated inbox, в том числе при одинаковом названии/URL. Нельзя получить или восстановить прежний token повторной регистрацией. При потере ответа новый POST создаст новую интеграцию; это не replay прежней выдачи. Плагин должен безопасно сохранить и переиспользовать token, а не регистрироваться при каждом событии/reload.

Любой клиент с доступом к регистрации может создать свой источник и публиковать уведомления в пределах его прав. Название не является подтверждённой идентичностью. Доступа к чужим inbox, ответам, секретам или admin-действиям token не получает.

## Описание, отзыв и Inbox

- `GET /v1/integrations/current`, Bearer token: `{id,name,apiBaseUrl,createdAtMillis,includeChildSessions,enabledSinceMillis}`. Ни token, ни hash не выдаются. Политика относится только к своему источнику; прежние проверки read/scope/revocation сохраняются. Дополнительные поля не меняют ответ регистрации.
- `DELETE /v1/integrations/current`, Bearer token: `204`, отзыв своего token без удаления истории. Следующие запросы, включая повтор DELETE с отозванным token, получают `401`. Уже исполняющийся запрос отзыв не отменяет. Удалять чужой ID нельзя: такого endpoint нет.
- Существующие `/v1/notifications`, `/v1/inbox`, явное `/read`, `/v1/requests` и `/v1/text-requests` используют token и его собственный scope. Текст/choice replies пока только сохраняются; исходящая доставка в provider API — следующий отдельный срез.
- `GET /health` проверяет SQLite. Core Swagger показывает только core routes и registration, без native completion/permission routes. Try-it-out по-прежнему только GET. Все ответы имеют `Cache-Control: no-store`.
- LocalAdmin и consumer admin routes доступны только при точном IPv4 loopback bind; они защищены отдельно от consumer API. Их наличие не означает подключения всех административных возможностей старого режима.

## Политика уведомлений интеграции (ITR-031)

Только LocalAdmin при точном IPv4 `127.0.0.1` bind:

- `GET /admin/integrations` → `[{id,name,includeChildSessions,revision}]`, только активные интеграции, без URL, token/hash и секретов. Имена заданы самим источником и не подтверждают его подлинность.
- `PUT /admin/integrations/{id}/notification-policy`, строго `{ "includeChildSessions": true, "expectedRevision": 0 }` → зафиксированная строка того же формата. Положительный ID, целая безопасная неотрицательная revision; неизвестные поля отклоняются. Используется существующая LocalAdmin cookie, проверки Host/Origin/Fetch Metadata, для записи обязательны same-origin Origin и `X-AInbox-Admin: 1`. Integration/consumer Bearer не даёт прав администратора. Чтение и запись — `Cache-Control: no-store`.

Новые и существующие регистрации по умолчанию OFF. Единственный источник истины в SQLite — nullable `child_sessions_enabled_since_millis`; boolean вычисляется из его наличия. OFF выдаёт `enabledSinceMillis: null`. OFF→ON фиксирует положительные безопасные epoch milliseconds серверных часов **внутри** Immediate-транзакции и увеличивает revision; ON→OFF очищает cutoff и увеличивает revision. Повтор того же состояния сохраняет cutoff/revision. `expectedRevision` сравнивается даже для no-op: устаревшая версия — `409`, отсутствующая/отозванная интеграция — `404`. Переполнение revision не допускает частичной записи.

Это разрешение только будущих completions: классификацию native child sessions и сравнение времени события с cutoff выполняет [плагин-источник](../integrations/opencode/README.md#child-session-notification-policy), не Domain/core. Checkbox доступен на защищённой странице `/?view=consumers` (см. [owner UI](consumer-owner-api.md)); нового setup-поля плагина не требуется. Child completion допускается только при `time.completed > enabledSinceMillis` последнего включения, без выгрузки старой истории. Root-сессии не зависят от checkbox; подтверждённые obsolete не блокируются этой политикой. Потеря metadata/policy не даёт разрешения по старому кэшу. История уведомлений, event wire, callbacks и права токенов не меняются. Время предполагает один host и ограниченное расхождение часов; произвольные скачки часов и межхостовая синхронизация этим контрактом не решаются.

Миграция `202612160001` добавляется после `202612140001`, старые SQL и SHA384-записи не переписываются. Проверки — `tests/integration_policy_sqlite.rs` и strict migration tests. OpenAPI `/current` получает поля через существующую `IntegrationInfo` schema. Owner endpoints описаны здесь: существующий OpenAPI не имеет LocalAdmin cookie scheme, и публичная bearer-схема для owner маршрутов не добавляется.

## Выполненные проверки и ограничения

- `tests/integrations_sqlite.rs`: реальный loopback HTTP и SQLite files, две регистрации с одинаковым именем, ограничение scope/fields, отсутствие provider calls и повторной выдачи секрета, revoke/reopen, rollback identity при ошибке metadata и конкурентные регистрации. Старый router не открывает registration.
- `tests/core_runtime.rs`: копия нового executable в Unicode/space каталоге и другая cwd, health/registration/publish, adjacent SQLite, abrupt stop/restart/read/revoke и отказ от публичного bind — PASS.
- Owner-путь SQLite/Memory LocalAdmin с реальным Angular проверен изолированно: file unlock, consumer create/edit/revoke/reopen. Для policy UI независимый HTTP/Chrome-прогон — 23 checks, exit 0, со свежей Angular-сборкой. Финальная native-проверка использовала те же byte-identical staged assets; новой сборки под её wrapper не было, хеши исходников и assets стабильны.
- Финальный адресный R004 pipeline: реальные Rust HTTP/SQLite и Angular плюс production plugin JS, но **stub** public native context 2.2.7 и memory secrets. OFF не публикует старый child, root публикуется независимо; после ON старый child подавлен, новый после строгого cutoff опубликован один раз полным текстом. OFF→ON даёт revisions 1/2/3 без catch-up. После закрытия сервера БД открыта read-only: ровно две ожидаемые sourceRef-строки (root/new child), одна регистрация интеграции. Wrapper, runner и native verifier — exit 0; Chrome закрылся с exit 0, свой профиль удалён, все семь своих PID завершены, provider/server закрыты; lock и owning cache cleanup завершены. 123 frozen inputs и отдельно разрешённый checker стабильны; в проверенных текстовых artifacts секретов не обнаружено.
- Отдельный API-policy native прогон: owned fmt, Clippy, 162 tests и build — exit 0; 5 tests ignored. Whole-workspace fmt и общий exit 1 из-за семи прежних legacy файлов (известный Boy Scout baseline), не из-за policy-тестов. Native graph — 163 пакета, без SQLx/parking_lot/futures-intrusive; старые SQL-миграции не менялись. Подробности перехода — [SQLite](sqlite-rusqlite-transition.md). Финальный адресный runtime exit 0 не означает новый полный прогон или исправление legacy fmt.
- Полный personal Inbox, реальный Windows Credential flow, production install и fallback при неотзывчивом Node не проверены. Legacy build/runtime не проверялись.

Повтор адресной изолированной native-проверки из корня AInbox (не выполнен повторно при обновлении документации). Нужны уже установленный Playwright, Google Chrome и подготовленные проверенные UI assets; команда ничего не устанавливает и не пересобирает UI. Пути передаются как данные с экранированием одинарных кавычек, SessionId каждый раз новый:

```powershell
$projectRoot = (Get-Location).Path
$verifyGuard = 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1'
$playwrightModule = 'C:/Example Tools/node_modules/playwright'
$uiAssets = Join-Path $projectRoot 'web/dist/integration-policy-verify/browser'
$scriptArg = (Join-Path $projectRoot 'scripts/verify-core-ui-runtime.ps1').Replace("'", "''")
$playwrightArg = $playwrightModule.Replace("'", "''")
$assetsArg = $uiAssets.Replace("'", "''")
& $verifyGuard -SessionId ([guid]::NewGuid().ToString('N')) -Command "& '$scriptArg' -PlaywrightModule '$playwrightArg' -PolicyE2E -UiAssets '$assetsArg'"
```

Прежний policy-сценарий не завершает общий перенос старого приложения на SQLite, не активирует плагин в рабочем OpenCode и не удаляет прежний poller. Installed plugin/native event stream, модель и Windows credentials им не проверены. Последующий per-session watch/TUI описан в [руководстве плагина](plugin-installation.md); наличие исходников не подтверждает рабочую установку. Завершение выполнения не закрывает сессию.

## Личные Входящие SQLite (ITR-043)

Core использует тот же защищённый `GET /admin/inbox` и Angular-экран, что и legacy,
через собственный SQLite `WorkspaceRepository`. Владелец видит сохранённые уведомления
всех inbox, запросы text/choice и их общие статусы. Порядок — новые ID первыми,
курсор `n:…`, страницы до 20 элементов; история включает закрытые и отменённые записи.
GET не отмечает прочтение и не создаёт доставку. Секреты и consumer keys не выдаются.
Legacy native interactions в SQLite не перенесены и не выдумываются.

Разрешение core открывает `/#inbox`. UI проверяет `/admin/session` независимо от
наличия Telegram/VK endpoints; отсутствие каналов не блокирует чтение обращений.
Состояние этого среза и фактические результаты проверок фиксируются отдельно:
прежние policy/consumer fixtures не являются его доказательством.
