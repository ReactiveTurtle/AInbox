# Личный интерфейс AInbox

**Рабочая SQLite-сборка установлена на5220:**
владелец регистрируется и входит прямо на сайте; явная кнопка прочтения действует
для сохранённых `n:` записей и общая с Consumer. GET не отмечает прочтение;
ответов и permissions в UI нет. Подробный [контракт и результаты проверок](owner-auth.md).
Рабочий `/admin/auth/status` доступен; существующий аккаунт сохранён. Описанные ниже
grant, cookie и helper — исторические пути прежних сборок, не fallback новой авторизации.

## Контекст обращений (R047)

Согласованное additive расширение `GET /admin/inbox` сохраняет старые URI,
ID/пагинацию и owner authorization. Optional поля: `sourceId`, `sessionTitle`,
`projectId`, `executionId`, `messageId`, `requestId`, `questionFields`. Они берутся
из уже сохранённой source-neutral публикации; проект/сессия не выбираются по
последней активности. `projectId` — идентификатор, не выдуманное имя проекта.

Карточка показывает источник с ID регистрации и контекст сессии/проекта. В деталях
сохраняются полный текст, адресные IDs и read timestamp; для typed question —
title/description/required/type, label+description вариантов и признак своего
текстового варианта. Внутренние field keys/option values, credentials и callback
URL не передаются. Отсутствующие metadata старых записей не угадываются.
Typed question/completion различаются по явным сохранённым маркерам, не по title.

`questionFields` — read-only представление, не форма ответа и не action grant.
Просмотр/открытие details/переходы по меню не отмечают прочтение и не применяют
действие. Подготовленный R054 реализован и проверен, но не установлен: явный
успешный read убирает запись из общего active feed и запускает Telegram cleanup,
не закрывая source question. При failed/delayed acknowledgement строка остаётся;
history сохраняет полный контекст и pending question. GET/open не выставляют read.
Независимая проверка свежего Angular, реального disposable Rust/SQLite и видимого
Chrome: `artifacts/explicit-read/tester-20261225-a/REPORT.md`. Ниже описаны
исторические проверки прежних срезов, не статус установки R054.

Backend8SQLite/2HTTP, свежий Angular и реальная Chrome/runtime проверка прошли,
как и fmt/Clippy/workspace/build: receipt
`artifacts/inbox-context/c3f3ce4703d547d8833142768a5d539c/receipt.json`.
Проверены same-name source context, read-only question fields, отсутствие auto-read/
actions, common menu/same shell/auth/возврат, explicit read и own core restart.
Кандидат5FAF81B3…/UI/PDB сохранён, cache7.7GiB очищен. Сохраняется известное Angular
style-budget warning4.33kB/4kB; budget не повышался.
Core/UI установлены на рабочий5220 по отдельному согласию владельца:
`artifacts/inbox-context-update/eb7b4f58c44242858fe89d20548586f2/receipt.json`.
Core139604/5FAF81B3…, один restart; account/keys/grants/migrations/history/pairing
preservation и5served UI hashes PASS, adapter/native/plugin/autostart не менялись.
После restart нужно войти в UI заново. Рабочий login screen проверен в видимом
Chrome GET-only, adapter active/noerror. Личные карточки после owner login на5220
не проверялись: их новый контекст доказан actual disposable native runtime выше,
не обходом входа владельца. Сохраняемый повтор:
`scripts/verify-inbox-context.ps1 -FormatOwned -PlaywrightModule '<installed-playwright>'`
под общей invoke-verify блокировкой с уникальным SessionId; `-BackendOnly` проверяет
только owner HTTP/SQLite projection. Без рабочего Bot/native/model и рабочей БД.

## Настройка Telegram

В **Каналы связи → Настроить Telegram** находятся этапы **Бот → Личный чат →
Доставка**. Повторного списка inbox/«сессий OpenCode» нет: это были inbox отдельных
регистраций, часто с одинаковым именем источника. Нужные сессии по-прежнему выбираются
галочками в OpenCode, а не в настройках канала.

Доступ разрешается одним явным согласием читать обращения **текущих** источников,
включая историю. Отправляются только новые уведомления после включения; история
не рассылается. Новые регистрации не получают auto-grants: после обновления статуса
нужно новое согласие. Уже выданные права сохраняются, недостающие добавляются только
на чтение. Просмотр, обновление статуса и навигация сами права не меняют.

Тестовое сообщение проверяет связь с ботом, **но не включает обычную доставку**.
Её состояние и кнопка включения/паузы показаны отдельно. Неизвестный результат теста
не повторяется новым запросом автоматически; новый тест требует отдельного согласия.
Информационный Telegram-срез не включает адресные ответы и permissions.

Изолированная проверка: `scripts/verify-telegram-setup-ui.ps1 -PlaywrightModule '<installed-playwright>'`
под общей `invoke-verify.ps1` блокировкой с уникальным
SessionId. Используются свежий Angular, видимый maximized Chrome/viewport:null,
disposable native core/adapter/SQLite и локальный Bot fixture. Реальные credentials,
бот и рабочая доставка не используются. Срез установлен static-only, без restart
сервиса; рабочие HTTP assets сверены со сборкой. Полный authenticated сценарий
проверен в fixture, а не с личным паролем владельца на рабочем сайте.

## История предыдущих UI-срезов

В последнем исходном UI-срезе разделы **Входящие** (`/#inbox`),
**Каналы связи** (`/#channels`) и **Источники** (`/#integrations`) используют
одну оболочку с постоянным меню, общим заголовком и локальным разрешением владельца.
Подзаголовки соответственно: «Читайте обращения, отвечайте и отмечайте прочитанное.»;
«Где вы можете читать обращения и отвечать на них.»; «Откуда поступают обращения.»
На момент этого изменения текста входящие оставались read-only; позднейшая
подготовленная сборка добавляет только явную отметку прочтения. В «Источниках»
по-прежнему находятся оба реестра Producer и Consumer; публичный API и авторизация
не менялись. Маршруты и aliases сохранены: `/#consumers` и `/?view=consumers`
открывают тот же раздел без отдельного Angular-root; `/#telegram` открывает настройки
Telegram. Настройки сворачиваются, а состояние канала остаётся на его карточке.
Новые тексты проверялись только в staged UI и **не установлены на рабочем5220**.
Ранее реестр установлен на рабочем5220 17.12.2026 с отдельного согласия,
с проверенной SQLite backup и сохранением ключей.

Проверка новых текстов: свежая Angular-сборка и workspace check завершились с exit0;
первый Consumer check завершился с exit1, поэтому общий receipt остаётся FAIL:
`artifacts/navigation-copy/ITR085-b7e21c94/runtime-a0975a5c67a24dba94f904bbe483c505/receipt.json`.
После исправления проверки геометрии, а не production UI, отдельный повтор Consumer
на той же сборке прошёл 11 проверок:
`artifacts/navigation-copy/ITR085-b7e21c94/runtime-consumer-retry-c96f21/consumer/receipt.json`.
Это изолированные HTTP fixtures, не проверка установленного экземпляра.

Повтор проверки из PowerShell через общую блокировку с новым SessionId:

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ([guid]::NewGuid().ToString('N')) -Command "& 'C:/Users/denis.aktuganov/Desktop/AInbox/scripts/verify-navigation-copy.ps1' -PlaywrightModule 'C:/Users/denis.aktuganov/.config/opencode/node_modules/playwright'"
```

`-PlaywrightModule` необязателен; проверка использует видимый Google Chrome,
start-maximized и viewport:null, без lifecycle рабочего сервиса и реального grant.

Предыдущий UI-срез **Подключения → Каналы** (`/#channels`): только
настройки адаптеров Telegram/VK и получателей; реестр/права оставались в Интеграциях.
Старые `/#connections`, `/#telegram`, `/#vk` сохраняются. Удалены статическая
карточка OpenCode и утверждение health о PostgreSQL; выбор сессий — в плагине.
Legacy Telegram watch/delivery controls не показываются в общем channels panel.
API404 означает «Недоступен в этом экземпляре», ошибка связи — «Не удалось проверить»,
а не отключённого бота. Настройки открываются лишь при наличии adapter API.
Токены/привязка/VK forms сохранены для экземпляров, где такой API есть. SQLite core
по-прежнему не запускает новые адаптеры. Этот UI-срез проверен отдельно и установлен
на5220 по отдельному подтверждению пользователя, без перезапуска процесса.

Проверка среза каналов: `scripts/verify-channels-ui.ps1 -PlaywrightModule '<installed-playwright>' -CoreFixtureDirectory '<disposable-artifacts-core>'`
под общей `invoke-verify.ps1` блокировкой. PASS17.12.2026:
`artifacts/channels-ui/9405131829054f08b4cba6ad24f8eeed/receipt.json` — свежая Angular
сборка, workspace/Consumer10/policy23 Chrome checks и реальный core/SQLite/Windows
grant с этой UI сборкой. Сценарий не заменяет working UI и не запускает адаптеры.

Static deployment и working Windows/Chrome check PASS:
`artifacts/channels-deployment/3b5164877ac94204b7e1d3a1d64c32b2/receipt.json`,
`artifacts/local-access/2026-12-17T09-40-11-683Z/receipt.json`.
Только новый hashed JS и атомарная index-замена; прежний UI сохранён в private
backup, старый hashed JS оставлен для открытых вкладок. PID49496/start/exe hash
не менялись, БД/ключи не редактировались. Реальное меню/aliases/grant/lock прошли;
подтверждено честное отсутствие adapter API в SQLite core, без legacy fallback.

Потребители сохраняют прежние создание/редактирование прав/отзыв. Уход из раздела
очищает показанный секрет и личные данные, но не сбрасывает неизвестный результат
уже отправленного создания: автоматического повторного POST или нового ID нет.
Общая блокировка и отказ проверки доступа скрывают данные всех разделов; поздний
ответ не возвращает ключ. Настройки уведомлений источников свёрнуты по умолчанию.
Позднейшие отдельные срезы добавили [саморегистрацию API](role-registration-api.md)
и [полный реестр Producer/Consumer](integration-registry.md): обе роли, все повторные
и отозванные регистрации, ID/даты/права/статус ключа и адресный отзыв Producer.
Они проверены изолированно и затем установлены по отдельному разрешению.

Целевая модель17.12.2026: Producer и Consumer — два вида интеграций в общей
оболочке. Плагин TodoGraph как источник и его «Входящие» как потребитель имеют
раздельные регистрации/ключи; Telegram-бот — Consumer через общий API-адаптер.
API регистрации/управления ролями разделяются, но это не разрешение разнести UI
на несвязанные root-экраны. Текущие названия/маршруты разделов и owner provisioning
не объединяют полномочия ролей или owner API.
[Архитектура и ограничения](integration-model.md).

## Favicon

Favicon сайта — выбранное пользователем изображение, подготовленное как прозрачный
64×64 PNG: `web/public/favicon.png`, ссылка в `web/src/index.html` указывает на
`/ui-assets/favicon.png`. Изолированные Angular format/build и read-only проверка
рабочего5220 в видимом Chrome17.12.2026 прошли: PNG MIME/байты/декодирование/
прозрачность и сохранение favicon при переходах через общее меню. На установленном
UI изменены только index-ссылка и PNG, без замены JS/CSS, API executable или restart.
Проверка: `node scripts/check-favicon.cjs '<installed-playwright>' 'http://127.0.0.1:5220' 'web/public/favicon.png'`
под общей `invoke-verify.ps1` блокировкой с уникальным SessionId. Это не проверка
новых Consumer API, ответов или доставки Telegram.

## Доступ и данные

### Прокрутка содержимого (R020)

Проверенный и установленный17.12.2026 UI-срез: оболочка ограничена высотой окна,
scroll container — main, левое меню не растягивается с длинной страницей.
Доступны колесо и клавиши; обычный переход через меню открывает начало раздела.
При узкой CSS-компоновке навигация остаётся над отдельным content row.
Реальное узкое окно и zoom этим прогоном не проверялись.

`scripts/verify-workspace-scroll.ps1 -PlaywrightModule '<installed-playwright>'`
под общей invoke-verify блокировкой: свежая Angular-сборка, видимый Chrome
start-maximized/viewport:null,7scroll checks + workspace/Consumer10/policy23 PASS.
Receipt: `artifacts/workspace-scroll-verify/acd163f01a4544fd847256113e318443/receipt.json`.
До patch document/sidebar5637px при viewport945; после patch945px и scroll только
в main. Сохраняются авторизация/оболочка/возврат/полный текст/общая блокировка.

Ограничение: переход в середине нативной PageDown-анимации давал ненулевую позицию
нового раздела в промежуточных проверках. Готовность исправления этого быстрого
сценария не заявляется; основной тест ждёт native scrollend, не timeout.
Рабочий UI обновлён совместно с R022 по отдельному согласию; evidence ниже.

Исторический grant прежней сборки: публичный shell не раскрывал обращения и секреты; `scripts/open-settings.ps1` открывал настройки и просмотр личных обращений на 30 минут через HttpOnly SameSite=Strict cookie. Это не consumer key и не механизм новой SQLite-сборки; права `/v1` остаются независимыми.

В новом проверенном и установленном срезе R022 кнопки **Настроить Telegram /
Настроить VK** без доступа раскрывают инструкцию непосредственно в карточке
выбранного канала. Страница не переводит фокус к глобальной инструкции наверху.
Видимый текст прямо говорит, что сначала нужно выдать локальный доступ.
После выдачи grant и нажатия «Я выдал доступ — проверить» открывается выбранная
форма, только если экземпляр предоставляет соответствующий adapter API.
Разрешение по-прежнему выдаёт локальный helper, не веб-страница.

R024,18.12.2026: на установленной сборке воспроизведено различие адресов.
`http://127.0.0.1:5220` показывает готовую абсолютную команду; `http://localhost:5220`
ошибочно показывал «полный путь не настроен» и получал403 от LocalAdmin, хотя
index/JS hashes совпадали с проверенной установкой R022. Это не пропажа helper.
Read-only Chrome evidence:
`artifacts/local-access-origin/2026-12-18T11-35-32-951Z/receipt.json`.
Свежий browser context на127.0.0.1 получает401 без cookie — это ожидаемо, а не
доказательство отзыва старого пользовательского разрешения.

В исходниках исправлено: только `http://localhost:port` до Angular bootstrap
переходит через location.replace на127.0.0.1 с сохранением port/path/query/hash.
Admin Host/Origin checks не расширяются; cookie не копируется и grant не выдаётся.
Проверка/установка этой новой UI-сборки описываются отдельно ниже по результату.
TTL30мин абсолютный, GET его не продлевает; также доступ теряется при restart,
явной блокировке или смене browser profile/адреса. Конкретную причину утраты прежней
пользовательской cookie read-only проверка свежего профиля не устанавливает.

Staged R024: `artifacts/local-access-ui/b35ff741a8fc49a9aca36144d2c84033/receipt.json`:
format/build/workspace Chrome PASS, canonical URL до admin-запросов и готовая
команда проверены; общий verifier **failed** на scroll после PageDown→Интеграции.
Тот же failure воспроизведён на snapshot прежней установленной R022 сборки:
`artifacts/local-access-origin/regressions-d3e4950c5e104a3eb85d60bd08d7a5ee/receipt.json`.
Consumer10/policy23 checks новой staged сборки отдельно PASS; источники стабильны.
Scroll issue: `BSR-9ae1425554ddd9164f159bc32d91c3e3`, не исправлен/не скрыт.
После отдельного согласия владельца18.12 UI установлен, новая main
`main-SSVN3QIL.js`. Receipt:
`artifacts/ui-origin-deployment/5b19b810dcdb4c6092de396a67dc1ded/receipt.json` PASS.
Private backup `%LOCALAPPDATA%/AInbox/backups/ui-origin-5b19b810dcdb4c6092de396a67dc1ded/`;
старые hashed assets сохранены. Только новый JS и атомарный index, CSS/favicon
прежние. PID49496/start/exe SHA не изменились; без restart/БД/keys/grant операций.
Working visible maximized Chrome/viewport:null:
`artifacts/local-access-origin/2026-12-18T12-09-13-735Z/receipt.json` PASS.
Оба адреса переходят на127.0.0.1, команда отображается, localhost/admin запросов0,
fresh context401 ожидаем, меню Интеграции→Входящие→Каналы сохраняет общую оболочку.
Реальный helper/новая выдача доступа не выполнялись; TTL/auth не менялись.

Позднее владелец сообщил: helper пишет consumed, но manual UI check остаётся401.
По отдельному согласию выполнена **одна** temporary live grant проверка на том же
PID/exe: `artifacts/local-access-origin/grant-2026-12-18T13-03-14-330Z/receipt.json`.
Installed admin prepare→file form303/Set-Cookie→Chrome accepts cookie→browser
session204/UI unlocked PASS; finally только own cookie lock204/после401, file
удалён. Без restart/БД/keys. Конкретный пользовательский Chrome profile не проверен,
поэтому пользовательский сбой не считается исправленным. Сам helper/его открытие
существующего profile этой проверкой не подтверждены. Подробности/границы ITR-080.
Повторная выдача grant не входит в read-only команду ниже и требует нового согласия.

Повтор только read-only working проверки (без grant/установки):

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ([guid]::NewGuid().ToString('N')) -Command "node 'C:/Users/denis.aktuganov/Desktop/AInbox/artifacts/local-access-origin/check-origin.cjs' 'C:/Users/denis.aktuganov/.config/opencode/node_modules/playwright' --expect-canonical"
```

«Проверить разрешение» не выдаёт grant: явный401 теперь прямо предлагает сначала
выдать доступ командой из инструкции,403 — выдать заново после отказа сервера;
ошибка связи остаётся отдельной ошибкой. Во время запроса кнопка
отключена с прогрессом; автоматическая401 проверка при старте не шумит.
Helper по умолчанию использует5220 и `%LOCALAPPDATA%/AInbox/app/ainbox.exe`, сверяет
listener/executable/Windows owner. После restart требуется новый grant.
Проверка установленного экземпляра: `node scripts/check-local-access.cjs '<installed-playwright>' 'http://127.0.0.1:5220' '<installed-ainbox.exe>' --registry`
под общей блокировкой. PASS17.12.2026; только grant/unlock/lock, без business writes.

### Готовая команда с абсолютным путём (R022)

`scripts/build-workspace-ui.cjs` выполняет штатный Angular build с проверенным
`define AINBOX_LOCAL_ACCESS_SCRIPT`: абсолютный путь существующего
scripts/open-settings.ps1 берётся из локального checkout. Имя пользователя и
путь компьютера не зашиты в versioned UI sources. Node нужен только для сборки.
В UI команда содержит Windows-absolute File и текущий loopback Origin; строки
экранируются PowerShell single-quoted literals, команда не исполняется браузером.
Без настроенного пути UI не придумывает относительную команду, а явно сообщает,
что команда для этой сборки не подготовлена. Этот fallback пока не проверен
отдельным browser-прогоном; проверена configured локальная сборка.

Проверенный повтор локальной сборки и UI fixtures из любой cwd:

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ([guid]::NewGuid().ToString('N')) -Command "& 'C:/Users/denis.aktuganov/Desktop/AInbox/scripts/verify-local-access-ui.ps1' -PlaywrightModule 'C:/Users/denis.aktuganov/.config/opencode/node_modules/playwright'"
```

PASS: Angular format/build, configured absolute command/current origin,
401/403/503/progress, inline Telegram/VK без перехода наверх, requested Telegram
settings после simulated grant, R020 scroll/workspace/Consumer10/policy23.
Receipt: `artifacts/local-access-ui/26cab93a1ab24537827a067e09018be8/receipt.json`.
Видимый maximized Chrome, viewport:null, disposable HTTP fixtures; helper не
выполнялся, настоящий grant/бот/API рабочего экземпляра не менялись.
Staged assets: `web/dist/access-verify/browser`.

Рабочая static-only установка по явному согласию17.12.2026:
`artifacts/ui-access-deployment/8bc38e708a6c4a05a2c020958a1a9cbc/receipt.json` PASS.
Private UI backup `%LOCALAPPDATA%/AInbox/backups/ui-access-8bc38e708a6c4a05a2c020958a1a9cbc/`.
Сохранены старые assets; процесс49496/start/exe hash прежние, БД/keys не редактировались.
Working visible Chrome/Windows grant/menu/inline command/registry scroll/lock PASS:
`artifacts/local-access/2026-12-17T15-00-50-563Z/receipt.json`.
Реальный контент45747px, document/sidebar945px, main0→700 без движения меню.
Первоначальный File.Replace empty backup error сохранён отдельно; продолжение
использовало тот же backup и явный private replaced-index.html без повторной сборки.

Историческое описание проекции `GET /admin/inbox?limit=10&history=false&before=q%3A123` (в новой SQLite-сборке авторизация и read receipt описаны в [owner auth](owner-auth.md)):

- та же LocalAdmin-проверка Host, Origin, Fetch Metadata и живой cookie, что у настроек;
- `limit` от 1 до 20; `before` — непрозрачный курсор из `nextBefore` предыдущей страницы;
- `{items: [{id,kind,status,source,title,message,sessionId,createdAtMillis}],nextBefore}`;
- `q:` — сохранённый native вопрос/permission, `n:` — notification/completion/text/choice;
- native вопросы идут первыми по убыванию ID, затем уведомления по убыванию ID; native дата отсутствует, её не выдумывают;
- без истории: активные native запросы без подтверждённого ответа и не superseded уведомления/незавершённые workflow; с историей — сохранённые записи независимо от закрытия;
- точный текст уведомлений не сокращается; native формы отображаются из сохранённого typed payload, не из transport-черновика;
- read-only: GET не отмечает прочтение, не закрывает запрос, не отправляет ответ, не возобновляет сессию и не выдаёт permission;
- Cache-Control: no-store. UI не сохраняет личные данные в browser storage. При явной блокировке данные скрываются немедленно, при внешнем отзыве/истечении — при следующем запросе/проверке доступа (период 30 сек в активном браузере; фоновые вкладки могут ограничивать таймеры).

Фильтр «Нужен ответ» и счётчики относятся только к загруженной части; «Загрузить ещё» работает и при фильтре. Сохранение ответа отдельно от его применения и от permission. Источник читается из сохранённой записи, а не угадывается по тексту.

## Ограничения среза

В SQLite `serve-core` подключён owner endpoint просмотра. Его данные —
notifications, text/choice и сохранённые события интеграций; legacy native вопросы
в SQLite пока не перенесены. Экран не зависит от доступности настроек Telegram/VK:
локальный доступ проверяется отдельным `/admin/session`. Каналы и доставка в
`serve-core` от этого не появляются. Core-разрешение открывает `/#inbox`.

SQLite-проверка: `scripts/verify-sqlite-workspace.ps1 -PlaywrightModule '<installed-playwright>'`
под общей `invoke-verify.ps1` блокировкой. Прогон 2026-12-16 подтвердил HTTP/SQLite
пагинацию, историю, статусы, полный текст, адрес сессии, отсутствие mark-read от GET,
Clippy/тесты/сборку и реальный Angular в видимом развёрнутом Chrome. Общий Rust fmt
остаётся с прежним legacy baseline failure, собственные файлы/UI fmt прошли.
Это изолированный синтетический источник, не доказательство native completion.

Read-only проверка уже работающего SQLite UI с настоящим Windows LocalAdmin:
`node scripts/check-sqlite-inbox-deployed.cjs '<installed-playwright>' 'http://127.0.0.1:5220' '<installed-ainbox.exe>' [exact-session-id] [--consumers]`
также под общей блокировкой. Нужен PowerShell 7 (`pwsh`). Проверяет владельца/PID/путь
процесса до выдачи private grant, использует видимый Chrome (`viewport: null`), после
проверки отзывает свой grant и закрывает свой браузер. Результат и `inbox.png` —
`artifacts/sqlite-inbox-deployed/<timestamp>/`. Не создаёт уведомления и не вызывает
модель; с session ID проверяет одну уже полученную запись и её полный текст.

`--consumers` дополнительно читает список потребителей, проходит через все три
раздела, сравнивает тот же shell и grant, проверяет старый URL и общую блокировку.
Ключи не создаёт/не меняет, права не выдаёт, внешние запросы запрещены.
Скриншот consumers.png — текущая видимая область развёрнутого окна без секретов.

2026-12-16: UI-перенос проверен на свежей сборке: 10 consumer fixture checks,
23 policy fixture checks и workspace Chrome-regression (без изменения размера
окна, `--no-narrow`) PASS. На рабочем SQLite экземпляре обновлены только static
assets, процесс не перезапускался (PID98664), БД/ключи не менялись. Реальная
Windows owner/Chrome проверка общего UI PASS:
`artifacts/sqlite-inbox-deployed/2026-12-16T20-17-40-259Z/receipt.json`.

В подготовленной сборке доступна явная отметка прочтения, но ответы и permissions
из нового UI ещё не реализованы. Старый Telegram-путь5218 выведен из эксплуатации
по решению пользователя17.12.2026; новый Telegram Consumer ещё не подключён.
Источник OpenCode не признаётся доступным только по health хранилища. Показываются
лишь уже сохранённые обращения, полнота не наблюдавшейся истории не гарантируется.

VK теперь имеет [настройки, одноразовую привязку личного получателя и test send](vk-settings.md). Автодоставка обращений/ответы пока НЕ включены. Нет фонового VK poller в AInbox, автоматического переключения TodoGraph и миграции старых VK-кнопок. Telegram остаётся независимым.

## Проверки

Все команды сборки/проверки — через `boy-scout/scripts/invoke-verify.ps1` с уникальным стабильным `-SessionId`. Запускать цепочку из каталога AInbox внутри защищённой команды.

- `cargo test --locked --test workspace_http --target-dir artifacts/workspace-target` — реальные HTTP/LocalAdmin, memory repository/secrets; нет PostgreSQL и мессенджеров.
- `npm.cmd --prefix web run build -- --output-path dist/workspace-verify` — staged UI, не заменяет runtime-файлы.
- `node scripts/check-workspace-ui.cjs '<installed-playwright-module>'` — видимый Chrome, start-maximized и viewport:null; изолированный HTTP fixture, включая узкое реальное окно, loading/ошибку/401, фильтр, курсор, историю, точный полный текст и блокировку. Артефакты: `artifacts/workspace-ui/browser`.
  Можно передать вторым аргументом каталог свежей browser-сборки и `--no-narrow`,
  чтобы проверить всё остальное только в развёрнутом окне.

Тестовый PostgreSQL не используется без отдельного согласия. Сборка и fixtures сами по себе не доказывают SQL на рабочем экземпляре; runtime-проверку описывать отдельно без печати личных текстов.

Точный повтор из PowerShell (не меняет рабочие обращения, только изолированный fixture):

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command 'Push-Location ''C:/Example Projects/AInbox''; try { node scripts/check-workspace-ui.cjs ''C:/Example Tools/node_modules/playwright'' } finally { Pop-Location }'
```

Скрипт — `scripts/check-workspace-ui.cjs`. Проверка установленного процесса — `scripts/check-workspace-deployed.cjs` с теми же аргументами; выдаёт и затем отзывает только свой временный local grant, проверяет действительное чтение PostgreSQL и не нажимает business-действия. Артефакты этого прогона — `artifacts/workspace-ui/deployed/result.json`. Локальное обновление данной сессии и резервная копия — `artifacts/workspace-ui/runtime.json` (это не новый установщик/автостарт).
