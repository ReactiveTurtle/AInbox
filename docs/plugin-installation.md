# Плагины AInbox: подготовка и установка

Это руководство сохраняет инструкции и ограничения для будущей установки, **не
разрешает и не подтверждает рабочую активацию**. Согласовано хранить исходники
обоих плагинов в AInbox и поставлять их в одном релизе двумя отдельными пакетами;
каждый включается только по явному выбору владельца. Релиз должен включать и это
руководство. Текущий staging-скрипт документацию в пакет не добавляет; релиз и
установщик ещё не собраны и не опубликованы.

## Текущее локальное обновление — 24.12.2026

R039: в исходниках общая completion-настройка перенесена в плагин OpenCode,
добавлены отдельные popup сессии/global; ошибочная галочка и policy API AInbox
удалены по согласованию. Core/UI и `r027-opencode-default-20261223` **установлены**;
миграции, аккаунт, credentials/grants и bot/pairing сохранены. Core PID72996 на5220,
adapter85200/OpenCode84416 не перезапускались. Все80loaded sources подтверждены,
в одном уже открытом окне видны новые контролы; все прежние окна не подтверждены.
Подробности и границы перехода — [completion policy](completion-policy.md).

## Предыдущие срезы — 23.12.2026

Core/UI и внешний Telegram Consumer обновлены на `5220`; account/password,
credentials/grants/pairing и старая migration history сохранены с WAL-aware backup.
Плагин `r023-listener-upgrade-20261223` применён global config watcher, без рестарта
OpenCode. Для освобождения старого completion-only listener выполнено отдельное
переподключение только плагина; чужой порт не перехватывался.

Новая общая [completion policy](completion-policy.md) initial ON и session
on/off/inherit установлены. [Минимальный newTask reply](consumer-actions-proposal.md)
установлен, но **рабочие replies/polling OFF** до отдельного owner consent;
questions/permissions native runtime ещё не подключены. Проверены server metadata
в AInbox/boy-scout и реальный дополнительный TUI текущей сессии. Все прежние окна,
скрытые вкладки и прочие хосты не выдаются за проверенные. Исторические записи ниже
описывают прежние пакеты, в том числе старые default-OFF настройки.

## Проверенная локальная установка — 2026-12-16

По отдельному согласию владельца плагин сначала установлен для проекта AInbox,
затем подключён глобально для текущего пользователя OpenCode 2.2.7. Это не релиз.
AInbox вручную работает в фоне на
`http://127.0.0.1:5220/#inbox`; exe/UI и adjacent SQLite — `%LOCALAPPDATA%/AInbox/app`.
Автозапуск Windows и автоматическое обновление процесса пока не настроены.
Настоящий completion выбранной сессии дошёл через HTTP/SQLite в защищённый UI:
одна unread-запись с точным native message/session, без третьего model call.
Receipt: `artifacts/r008-installed-inbox/end-to-end-result.json`.

Исходный глобальный snapshot `r008-installed-global-20261216` основан на проверенном
изолированном пакете, не на всех изменениях рабочего дерева. В настоящем Windows
Terminal галочка показана справа сразу под названием сессии, через штатный
`prepend: "sidebar.content"`. Меняются только TUI и подписи; watch/RPC/CAS прежние.
Глобальная запись находится в `~/.config/opencode/opencode.jsonc`, из локального
конфига убрана дублирующая запись. `coreBaseUrl`, `profileId` и порт сохранены,
текущие watch/revision/cutoff не изменились. Многопроектный пакет заменяет только
два transport-файла предыдущего sidebar snapshot. Один managed host разделяет
completion-only порт; credentials/journals/RPC/watch остаются раздельными.

Проверены 118 Node tests и настоящий private host: переход с local/exclusive на
global/shared сохраняет включение и credential, новые сессии OFF, две location
независимы; restart только тестового хоста сохраняет состояние без регистрации заново.
В рабочем хосте плагин активен в AInbox и другом Git-проекте `D:/Projects/boy-scout`.
Новая собственная сессия там показала `[ ]` и «Выключено» под названием;
`artifacts/r008-installed-inbox/owned-terminal-global-off.png` просмотрен.
Собственные тестовые сессии/credentials/private process убраны; рабочий OpenCode
не перезапускался, новых model calls не было. Receipt —
`artifacts/r008-installed-inbox/global-result.json`. Мышь/палитра заново не проверялись.
Telegram, вопросы/permissions, обратные действия, основной UI регистраций и
TodoGraph production-подключение этим локальным результатом не проверены.
Машинный путь из ignored-пакета/локального конфига не переносить в релиз автоматически.

Сохраняемая private-проверка (реальные временные OS credentials, только собственные
сессии/процесс, fixture вместо рабочего core; не включает плагин глобально сама):

```powershell
$binary = (Get-Command opencode -CommandType Application | Select-Object -First 1).Source
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ('r008-global-' + [guid]::NewGuid().ToString('N')) -Command "node 'C:/Users/denis.aktuganov/Desktop/AInbox/scripts/verify-opencode-global.mjs' '$binary' r008-installed-global-20261216 r008-installed-sidebar-20261216"
```

## Роли и состояние

### Последующее TUI-only обновление — 2026-12-17

На этом историческом этапе глобальный пакет: `r019-hover-20261217-fb68a7f7`. По отдельному согласию
владельца изменена только ссылка package в global `opencode.jsonc`. Новый snapshot
отличается от предыдущего только `src/tui.tsx` (hover фон/подчёркивание доступной
строки); остальные23 файла, включая server/controller/RPC/dependencies, совпадают.
Исходный config сохранён под private ACL вне Git, старый пакет не редактировался.

Config watcher активировал пакет без explicit reload и без рестарта server80768/
AInbox49496. Три адресных read-only watch ACK до/после установки полностью совпали
по sessionID/enabled/revision/cutoff; SET и model calls0. Public metadata active,
core health ok. Installation evidence:
`artifacts/hover-deployment/766dbb5d4b034a1d9c7ab4e1cd5680bf/installation.json`.

Hover entry наблюдался в отдельном native2.2.7 TUI с RPC fixture: фактический фон/
подчёркивание,4140 изменённых пикселей и события over/out, zero watch SET. Это не
повторная проверка hover уже рабочего терминала. Post-leave кадр не сохранён:
whole observer завершился ошибкой копирования диагностического файла на себя;
helper исправлен, исходный exit1 сохранён.5 controller tests PASS, общий Node
117/118 из-за отдельного HTTP ECONNRESET (BSR-8e9625259ca9f11362870d9757232a7b).
Review: `artifacts/watch-hover/fb68a7f7b49b4442b4a75a6229deb0a4/review.json`.

### Producer и Consumer

Producer и Consumer — два вида интеграций с отдельными API регистрации/управления
и credentials. TodoGraph может иметь обе роли: публикующий плагин и «Входящие» не
объединяют ключи или права. Telegram-адаптер — Consumer общего API, а не новый
Producer. Это [архитектурная граница](integration-model.md), не заявление о наличии
двух готовых TodoGraph-пакетов или установленного Telegram Consumer.

- `integrations/opencode/` — источник итогов OpenCode с отдельным Producer credential
  и scoped callback для newTask. Runtime вопросов/permissions не готов; установленный
  минимальный reply требует отдельного owner consent Telegram, см. текущий статус выше.
- `integrations/todograph/` — исходный код серверного транспорта отдельного потребителя
  общего API AInbox, с собственным consumer key, не токеном источника или admin-секретом.
  Его ограниченный срез и fixture описаны в [README](../integrations/todograph/README.md).
  Disposable smoke использует настоящий `PluginCatalog` и `isolated-v1` с fake AInbox,
  но не устанавливает плагин в работающий host. Устанавливаемого production-пакета
  и его подключения к native host ещё нет; шаги установки, необходимые
  разрешения и способы отключения будут документированы после реализации и проверки.
  Не заменяйте ими существующий Inbox и не придумывайте команды установки.

Историческая проверка более раннего staged-пакета на Windows x64 загрузила его настоящим OpenCode
2.2.7 с локальным HTTP fixture и OS keyring. Независимо прошли 59 Node fixture tests
и 9 loader checks; два inventory по 20 файлов и отказ перезаписи зафиксированы
в локальных материалах проверки, не входящих в репозиторий. Это не проверка
реального Rust core, native completion event, каналов или production E2E и не установка
в рабочий OpenCode. Другие ОС и версии OpenCode этим не подтверждены. Этот loader-результат
НЕ относится к новому пакету с exact-session watch и `./tui`.

Прежний R008 до native-исправлений: 108/108 Node tests, проверка общего контракта и отдельный сценарий
production JS source/controller завершились с child/wrapper exit 0/0 каждый.
Native-контекст 2.2.7 — **stub**, secrets в памяти, core — локальный HTTP fixture;
это не проверка настоящего SDK RPC или TUI. Нормальные A/B сначала OFF, включается
только A; потерянный ответ SET сверяется через GET без повтора SET, OFF/re-enable
не выпускает старую историю, новый итог после cutoff доставляется адресно, cleanup проверен.

Для нового пакета независимо выполнены реальный staging (exit 0/0, guarded isolated
`npm ci` успешен) и статическая проверка подготовленного пакета (0/0): 11 runtime
файлов и package/lock совпали с исходниками побайтно, обе export-цели и 10 относительных
import-путей существуют. Всего 24 разрешённых файла, сохранены licenses существующих
keyring 2.1.2 и Windows addon; нет reparse links, лишних зависимостей/config/secrets,
собственный work-каталог очищен. 19 входных и 24 подготовленных хеша стабильны.
Это локальный ignored-артефакт, не релиз/установка. Новый пакет не загружали настоящим
host: production TUI render/mouse/keymap, SDK RPC binding/cached metadata/reconnect,
TSX parse/typecheck и рабочая установка остаются НЕ проверены.

Следующий срез общего listener прошёл 116 Node tests и отдельную private native
проверку OpenCode 2.2.7: две location разделяют порт, адресное освобождение lease
не закрывает другую location, последний release освобождает порт. Настоящий
production entrypoint/SDK RPC также проверен с двумя location и отдельными
защищёнными credentials: новые сессии OFF, включается только A, watch и identity
сохраняются после reload без повторной регистрации. Тестовые сессии/credentials
удалены. Это не подтверждает TUI render, native completion или Telegram delivery.
При native reload host может перезагрузить несколько location, с временным
закрытием listener; бесшовность и replay этим не обещаются.

Отдельная private production-TUI проверка 2.2.7 подтвердила OFF, действие палитры
и отображение подтверждённого ON только у A. TUI этой версии передаёт пустые
`context.options`; frontend больше не использует их как разрешение, а требует
адресный RPC ACK. Серверный literal `enabled: true` обязателен по-прежнему.
Копия native Rust/SQLite также сохранила один полный итог только выбранной сессии,
не создала дубль и сохранила историю после restart; native events/metadata были stub.
На том этапе глобальная активация была остановлена: frozen-проверка не включала
изменившийся native message-read path; происхождение изменений не установлено.
Позднейший согласованный freeze/native/global результат описан в начале документа.

## Подготовка и изолированная проверка OpenCode

Для staging нужны Windows x64, Node.js 24+, `npm.cmd`, доступ к публичному npm
registry и общий `invoke-verify.ps1`; для loader-проверки — установленный OpenCode
2.2.7, доступный Windows credential store и существующий каталог
`%LOCALAPPDATA%\Temp\opencode` с правом записи. Если в чистом профиле его нет,
создайте каталог перед loader-проверкой: `mkdtemp` создаёт только дочерний
временный каталог. Выберите новое имя staging-каталога и уникальные SessionId.
В PowerShell используйте команды из раздела
[Stage a local Windows x64 package](../integrations/opencode/README.md#stage-a-local-windows-x64-package-opencode-227):
сначала `stage-opencode-plugin.ps1 -Name`, затем `verify-opencode-plugin.ps1
-StagedName` через общий wrapper. Подставьте свои абсолютные пути к AInbox и
wrapper, сохраняя кавычки вокруг пути после `-File` и удвоенные одинарные кавычки
вокруг пути к скрипту внутри `-Command`.

Staging создаёт `artifacts/opencode-staging/<name>`, не перезаписывает существующий
каталог и устанавливает только зафиксированные production-зависимости без lifecycle
scripts. Loader-проверка запускает собственный изолированный OpenCode и fixture,
временно включает плагин только там и удаляет собственную временную запись keyring;
при аварийном завершении очистка может не выполниться. Не удаляйте чужие credentials.
Ни одна из этих команд не подключает плагин к рабочему хосту.

## Проектная конфигурация OpenCode: выключенный пример

OpenCode V2 использует явную запись локального **каталога пакета** в существующем
проектном `opencode.json` или `opencode.jsonc`, а не глобальную автозагрузку.
Формат и поведение сверяйте с [официальной документацией plugins](https://opencode.ai/docs/plugins)
и [build plugins](https://opencode.ai/docs/build/plugins) для своей версии. Ниже
полный валидный пример для отдельного файла, не команда установки:

```json
{
  "plugins": [
    {
      "package": "C:/EXAMPLE/ainbox/artifacts/opencode-staging/my-win-x64-stage",
      "options": { "enabled": false }
    }
  ]
}
```

Замените фиктивный путь на абсолютный путь к подготовленному каталогу пакета,
содержащему `package.json`, а не на `integrations/opencode/src/index.mjs` или
отдельный файл. При добавлении в существующий конфиг сохраните остальные настройки
и элементы `plugins`; не заменяйте весь файл примером. Даже с `enabled: false`
OpenCode может загрузить entrypoint и вызвать хук `setup`, поэтому используйте
только доверенный пакет и не меняйте рабочую конфигурацию без согласования.
Параметр `enabled: false` предотвращает запуск интеграции и регистрацию в AInbox,
а не загрузку кода или вызов хука хостом.

## Условия будущей активации и отключение

До включения нужны проверенный совместимый AInbox core и сквозной сценарий с нужными
каналами и отдельное согласование рабочего подключения. Нормальная новая сессия OFF;
watch включается адресно для конкретной сессии и сохраняется до OFF, не наследуется
дочерними сессиями. `sessions` необязателен/может быть пустым: явный legacy-список —
только initial seed ON для совершенно нового journal, не постоянная выборка или
принудительное re-enable. После появления v2 смена списка не меняет identity/watch.
Отдельный opt-in `./tui` реализует control в правой панели и действие палитры без нового
hotkey: состояние только по ACK, pending/errors видимы, неизвестный SET/conflict —
GET reconcile без mutating retry, навигация защищена. Размещение и глобальная
активация отдельно проверены выше; мышь и переподключение этим не подтверждены.
Дополнительно необходимы явные `coreBaseUrl` (loopback),
`profileId` и свободный фиксированный `providerPort`; подробные ограничения и
необязательный `retryIntervalMs` — в [описании опций](../integrations/opencode/README.md#experimental-setup-options).
В одном OpenCode host этот порт разделяется completion-only leases разных location;
их journals, publisher credentials и watch handlers не объединяются. Чужой процесс
на порту не перехватывается, второй host требует своего явно выбранного порта.
Секреты не помещают в конфиг, URL, репозиторий или чат. Смена connection-параметров
может создать новую регистрацию. Journal v2 сохраняет прежний key/identity, binding
не зависит от watchset. Валидный v1 мигрируется с trackers/sequence/current/reads/outbox
и неизвестными исходами, сохраняя исходный event namespace/external IDs; чужой,
повреждённый или будущий journal не перезаписывается. Старый v1 plugin НЕ читает v2:
до установки нужен согласованный host-supported порядок backup/rollback, не копия
live DB, reset/удаление state или повторная регистрация.

Мигрированные legacy/initial seed сохраняют cutoff 0 для прежней queued eligibility.
Обычный ON после OFF получает новый cutoff: `message.time.completed` строго больше
времени включения; старую историю не догоняют. OFF блокирует ещё не начатую active
отправку, но не удаляет историю и не придумывает obsolete. Genuine continuation
cleanup продолжается OFF; уже начатый POST может завершиться после OFF. Независимая
общая child-policy default OFF не обходится watch ON дочерней сессии.
Автоматического fallback на прежний poller нет. Старый
рабочий путь не отключают до проверки нового и согласованного переключения.

Для отключения в проектном конфиге выставляют `enabled: false` либо удаляют только
свою запись из `plugins`, сохраняя остальные; применение зависит от reload/restart
хоста. Изолированная проверка подтвердила освобождение принадлежащего плагину listener
при выгрузке, но не production cleanup. Не удаляйте пакет, state, очередь или
credential до согласования последствий и отзыва соответствующего доступа: отключение
записи само по себе не доказывает отзыв токена или удаление данных. Для полного
удаления и восстановления ожидающих событий нужен отдельно проверенный порядок.
