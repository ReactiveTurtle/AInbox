# Настройка завершений OpenCode

## Граница ответственности

Общая настройка принадлежит **плагину OpenCode**, а не ядру AInbox. Она управляет
completion по умолчанию во всех проектах одного хранилища OpenCode. Другие Producer
не затрагиваются. Независимые серверы/машины с разными хранилищами не синхронизируются.

R039 заменяет прежнюю instance-wide настройку AInbox. Из исходников убраны общая
галочка AInbox, её backend и согласованные владельцем операции
`GET/PUT /admin/completion-policy`, `GET /v1/producers/current/completion-policy`.
Существующие SQL migration, `_sqlx_migrations`, таблица и данные сохранены, без DROP
или переписывания истории. Новых административных прав Producer нет.

**Развёртывание:** новый core/UI и `r027-opencode-default-20261223` установлены
по отдельному согласию владельца. Подтверждены 80 уже загруженных source location,
served UI hashes и сохранность аккаунта/credentials/grants/migrations/pairing.
Core перезапущен, adapter и OpenCode — нет. В одном уже открытом клиентском окне
оба новых контрола видны без reload; остальные окна/скрытые вкладки не подтверждены.
Защищённый рабочий UI после повторного входа владельца проверен в Chrome:
глобальная галочка отсутствует до/после перехода общего меню, авторизация и
Telegram delivery/replies сохранены; проверка не меняла настройки или grants.

## Управление в OpenCode

Два отдельных пункта sidebar/палитры открывают штатные popup:

- **Завершения этой сессии:** наследовать / уведомлять / не уведомлять.
- **Завершения OpenCode — все проекты:** уведомлять / не уведомлять.

Пункты показывают текущее состояние, а не перечисление всех вариантов в названии.
`[-]` — наследование, `[x]` — ON, `[ ]` — OFF, `[?]` — состояние не подтверждено.
В popup передаётся `current`; Escape не изменяет настройку. Открытие popup сначала
перечитывает серверное состояние. Смена сессии/ревизии, пока popup открыт, отменяет
применение устаревшего выбора. Ошибка/таймаут SET вызывают только GET-сверку, не повтор SET.

Новые сессии наследуют; явный ON работает при общей OFF и наоборот. Parent/fork
не передают свои исключения потомкам. Вопросы не проходят completion-фильтры;
permissions — отдельный runtime-сценарий. Отдельная политика итогов субагентов
остаётся дополнительным ограничением источника и этой доработкой не переносится.

## Хранение и переход

Штатный server plugin `ctx.storage` общий между проектами (проверено на 2.2.7).
Ключ `ainbox/v1/opencode-completion-default` хранит version/enabled/revision/cutoff.
CAS сериализуется между location-модулями одного host; изменение не хранится в TUI.
Другой источник AInbox не может изменить этот ключ своим Producer-токеном.

При первом чтении переносится самая новая last-observed прежняя policy из
сохранённых plugin journals. Это не гарантия восстановления последнего значения,
которое плагин ещё не успел прочитать. Противоречивое/повреждённое состояние не
заменяется предположением ON. Без прежних snapshots default — ON. Session overrides,
namespace, current/read/outbox и credentials сохраняются без сброса.

При ON сохраняется новый cutoff: накопленная история не отправляется. Уже начатый
HTTP может закончиться после OFF. Продолжение сессии и obsolete cleanup не зависят
от галочки. Подключение/отзыв Producer проверяются отдельно через существующий
current API; локальный ON не заменяет авторизацию. Poller/fallback/model calls нет.

RPC `ainbox.watch`: прежние `getWatch`, `setWatch`, `setWatchMode` сохранены;
`getGlobalWatch`/`setGlobalWatch` читают/меняют только default плагина с CAS.
Все вызовы привязаны к проверенным native session/project/location/workspace.

## Воспроизведение проверки

Сохраняемый сценарий Rust/Angular/visible Chrome запускается только под общей
блокировкой; рабочая установка и настоящий Telegram не используются:

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ('ainbox-controls-'+[guid]::NewGuid().ToString('N')) -Command "& 'C:/Users/denis.aktuganov/Desktop/AInbox/scripts/verify-opencode-completion-controls.ps1' -PlaywrightModule 'C:/Users/denis.aktuganov/.config/opencode/node_modules/playwright'"
```

Настоящие isolated TUI popup проверяет `scripts/check-watch-hover.mjs` с установленным
`opencode.exe` и `--completion-popups`, также внутри invoke-verify. Скрипт открывает
только собственный Terminal/session/host, выполняет тестовые действия и закрывает их.
Это не рабочий Telegram/model E2E и не доказательство обновления прежних клиентов.
