# AInbox

Самостоятельный self-hosted **agent-first Inbox** с двумя ролями интеграций:
Producer публикует обращения и актуальность; Consumer читает разрешённые inbox и
передаёт разрешённые действия через AInbox исходному Producer. Регистрации, токены
и права ролей независимы. [Архитектура и ограничения](docs/integration-model.md).

## Текущее состояние — 23 декабря 2026

Локальный рабочий экземпляр: **http://127.0.0.1:5220/**. Rust отдаёт Angular UI;
Node.js не нужен для runtime сервиса или внешнего Telegram-адаптера.
Общая оболочка: **Входящие / Каналы связи / Источники**, вход владельца и явная
общая отметка прочтения. Чтение и доставка сами не означают прочтение человеком.
[Вход владельца](docs/owner-auth.md), [UI](docs/workspace.md), [core API](docs/core-api.md).

UI, внешний Telegram Consumer и OpenCode-плагин `r026` установлены локально.
Аккаунт, пароль, ключи, права, бот и история миграций сохранены с WAL-aware backups.
`r026` активен в AInbox и `boy-scout`; при этом обновлении core и OpenCode не
перезапускались, журнал адаптера обновлён до v5. Это **не опубликованный релиз**.

### Реализовано

- Раздельные [Producer/Consumer регистрации](docs/role-registration-api.md),
  [реестр и отзыв](docs/integration-registry.md). Consumer сразу получает свой токен,
  но без inbox grants; права отдельно назначает владелец.
- Плагин публикует **✅ Выполнение завершено**, **💬 название сессии** и полный
  итоговый пользовательский текст с точным исходным адресом. Это завершение
  выполнения, не сессии. Подтверждённое продолжение делает прежнее обращение неактуальным.
- [Общая completion-настройка](docs/completion-policy.md) изначально ON;
  session mode — **наследовать / уведомлять / не уведомлять**. Явные прежние
  настройки сохраняются; итоги дочерних сессий дополнительно ограничены политикой
  источника. Накопленная история после ON не рассылается.
- [Telegram Consumer](integrations/telegram/README.md): настройка бота на сайте,
  одноразовая привязка личного получателя, доставка и очистка через общий API.
  Адаптер не читает core SQLite и не вызывает OpenCode напрямую.
- [Reply на итог](docs/consumer-actions-proposal.md) создаёт новое поручение
  **в исходной сессии** через отдельное action grant, durable core action и callback.
  После начатой передачи unknown сверяется по прежнему ID, а не новым POST.
- [Вопросы](docs/question-publication-proposal.md): root/child native forms,
  полный текст, пошаговый durable черновик, одиночный/множественный выбор,
  собственный вариант обычным адресным Reply и явное «Отправить».
  Completion OFF вопросы не подавляет. Отдельное `canAnswerQuestions` не выдаётся
  прежним согласием на ответы итогам и не наследуется новыми источниками.

### Ограничения

**Рабочие replies/polling включены по отдельному согласию владельца.** Через owner
UI выданы `canCreateTask`/`canAnswerQuestions` для 137 текущих inbox, которые Telegram уже
разрешено читать. Read grants, canMarkRead и другие grants сохранены; core/адаптер
не перезапускались. Это не автоматическое следствие обновления: новые регистрации
не наследуют action grants, refresh/установка сами их не разрешают.
Настоящая проверка Telegram/OpenCode ответов отменена владельцем; она не считается
пройденной. Fixture/private-native проверки не заменяют её.

Reply поддерживается для новых typed completion сообщений; старые сообщения не
переклассифицируются и не переотправляются. Уже учтённые read-only вопросы после
выдачи прав также не отправляются заново. Получение/прочтение не закрывает обращение.
Permissions — отдельный сценарий, новым runtime не реализованный. Полнота
пропущенной истории и exactly-once внешних действий не обещаются.

Применение клиентского контрола во всех прежних окнах, скрытых вкладках и других
хостах не подтверждено. Active server package в двух проектах или новое окно этого
не доказывают; повторный restart без отдельного согласия не выполняется.

Native Windows background-exe подготовлен и изолированно проверен. Владелец выбрал
**оставить без установки и Run-записи**: автозапуск OFF. Windows installer и
GitHub Release не завершены. Production-подключение TodoGraph не заменялось.
VK: [настройки и pairing](docs/vk-settings.md); не обещать автодоставку/ответы.

### Удаление PostgreSQL legacy — исходники, не рабочее обновление

По отдельному согласию удалены прежний PostgreSQL backend, встроенные
OpenCode/Telegram workers, SQLx/vendor и PostgreSQL-only команды/тесты.
`serve`, `key`, `all` больше не запускаются; PostgreSQL feature отсутствует.
Новый путь: `serve-core` + внешние Producer/Consumer интеграции.

**Все SQL-миграции и история `_sqlx_migrations`/SHA384 сохранены.** Совместимые
`/v1` aliases остаются. Старые БД, роли, защищённые профили и backups не удаляются.
Прежний экземпляр `5218` остановлен, fallback poller не включается.
Рабочий executable этим удалением исходников не заменяется.

Standalone native diagnostics и screenshot-helper сохранены. Сохранение helper
не означает переноса его прежнего screenshot backend в новый runtime:
[контракт и ограничения](docs/screenshots.md), [инструкция агенту](docs/agent-screenshots.md).
Отправка PNG только по явной просьбе владельца, не автоматически вместо нативного
предпросмотра OpenCode. Permissions/screenshot возможности старого runtime нельзя
выдавать за доступные в новом.

## Сборка и проверки

```powershell
cargo build --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
npm.cmd --prefix web ci
npm.cmd --prefix web run build
npm.cmd --prefix web run format:check
```

Изменяющие Cargo-кэш проверки — только через общую `invoke-verify.ps1` блокировку
с новым SessionId, без конкурентных Cargo вне wrapper. Применимые сохраняемые сценарии:

- `scripts/verify-consumer-actions.ps1 -MinimumReply -CallbackBinding -GlobalCompletion`;
- `scripts/verify-telegram-setup-ui.ps1 -PlaywrightModule '<installed-playwright>'`;
- `scripts/verify-native-questions.ps1 -Callback`;
- `scripts/verify-native-background.ps1`;
- `scripts/verify-rust-quality.ps1 -CompactDebug` — архитектурная граница модели,
  реальные Clippy-fixtures и no-growth budgets файлов/функций/вложенности,
  затем fmt/строгий Clippy/workspace tests/build; [пороги, baseline и ограничения](docs/rust-quality.md).
  Рабочий runtime не меняется. Последний прогон343PASS/15opt-in ignored;
  CompactDebug уменьшает символы/incremental-кэш, не состав тестов/debug assertions;
- `scripts/verify-legacy-retirement.ps1` — локальные API/SQLite/runtime fixtures,
  без рабочей установки, PostgreSQL, настоящего Telegram или модели.

После удаления legacy: **312 Rust tests PASS, 14 opt-in ignored**, Clippy/build и
полный workspace fmt PASS. Сохранены36migration files побайтно;45unused lock
packages удалены без обновления оставшихся версий. Совместимые API и CLI core
HTTP/restart проверены на disposable SQLite, без рабочего экземпляра.
Последний отдельный plugin-прогон —220Node PASS до удаления legacy;
его исходники этим удалением не менялись. Прежний full-fmt baseline относился
к теперь удалённым legacy-файлам.
Native background отдельно: 20 узких tests/Clippy/build PASS, actual GUI process,
restart и отказ второму owner.

Рабочее обновление r026 проверено по health, сохранности, пяти HTTP UI hashes,
Chrome login и active package/getWatch в точных проектах. Повторный вход с паролем
и authenticated navigation рабочего экземпляра агентом не выполнялись.
Сквозные fake Bot → real core/Node → fake native и отдельный private OpenCode2.2.7
покрывают root/child, typed answers, restart/dedup/unknown и cleanup, не real Bot/model E2E.

Проверки не разрешают устанавливать/перезапускать рабочее приложение, включать
polling/grants или вызывать модель. Некоторые maintenance scripts используют
локальные frozen snapshots и не являются установщиком для чистого клона.
Runtime-пакеты не публиковались; установка на другом компьютере не проверена.

## Стек и API

Rust workspace: core HTTP/CLI и внешний Telegram Consumer package, без брокера и
дробления ядра на микросервисы. Axum0.8.9, rusqlite0.43/tokio-rusqlite0.10,
reqwest/serde и минимальный Tokio. SQLite — файл рядом с executable, не cwd.
Native TLS использует системную реализацию Windows. Проверено на Windows с Rust1.99.1
и OpenCode2.2.7; заявленный MSRV1.94 отдельно не проверен.

Ключи: OS CSPRNG getrandom и проверочные SHA256; обратимо необходимые adapter
credentials — в хранилище ОС. Producer/Consumer/owner/обратный API — разные секреты.
По умолчанию loopback; localhost не заменяет авторизацию владельца.

Swagger: `http://127.0.0.1:5220/swagger-ui/`, spec — `/api-docs/openapi.json`.
Схемы генерируются utoipa из handlers; нет реальных данных/секретов или CDN.
Authorize хранит ключ только в памяти страницы; исполнение доступно только для GET.
Это не admin UI и не обход Host/Origin/auth проверок.

## Standalone native diagnostics

Эти CLI-команды не являются сборщиком сессий внутри сервиса или API для Consumer:

```powershell
cargo run --locked -- <server-origin> <session-id>
cargo run --locked -- pending <server-origin> <session-id>
cargo run --locked -- next <server-origin> <session-id>
cargo run --locked -- next --diagnostics <server-origin> <session-id>
```

Для защищённого OpenCode используется `AINBOX_OPENCODE_PASSWORD` в окружении
процесса и Basic Auth с пользователем `opencode`; не передавать пароль в argv,
URL, репозиторий или сообщения агенту. Разрешены HTTPS либо loopback HTTP,
без credentials/path/query/fragment и redirect. SSE ограничивает соединение,
но не полную длительность здорового ожидания.

Latest читает сообщения newest-first по opaque cursor, выбирает последнее
`idle/outcome:succeeded`, затем его завершённый assistant `finish:stop` без error.
Возвращаются только text parts, без reasoning/tools и молчаливой обрезки.
Running/failed/interrupted, неизвестный finish или отсутствие поддерживаемого текста
не подменяются старым ответом. JSON: `sessionId`, `messageId`, `text`.
Коды: 0 — найдено, 1 — ошибка, 2 — неверные аргументы, 3 — нет поддерживаемого итога.

Pending читает точные session forms/permissions после проверки версии/адресации;
не отвечает, не создаёт сессии и не открывает external URLs. Проверяются чужие и
повторные ID/keys, типы полей; ошибка не превращается в пустой список. Два GET не
атомарны. JSON содержит приватные данные и не предназначен для логирования.
Этот read-only CLI не является новым Telegram answer flow.

Next ждёт server.connected и одно новое successful execution; корреляция по точному
assistantMessageID, JSON дополнен eventId. Это не фоновый сервис. Дубли seq в
подключении игнорируются; обрыв/пропуск события — ошибка без replay/fallback.
`--diagnostics` пишет только фиксированные типы событий/seq, не raw frames или текст.

Read-only Windows helpers требуют явный настоящий session ID:
`scripts/check-opencode.ps1 -SessionId 'ses_...'` и
`scripts/check-opencode-pending.ps1 -SessionId 'ses_...'`. Сравнение приватного
результата выполняется в памяти, не отправляет ответы/permissions и не вызывает модель.
Формат локальной регистрации — контракт установленной версии; при несовпадении
нет переключения на другой сервер или изменения настроек.

`scripts/check-next-opencode.ps1 -AllowTestPrompt` требует отдельного согласия:
одна своя тестовая сессия и один короткий model call, запрещённые инструменты,
точное сравнение и cleanup только своей сессии. ProviderId/ModelId можно задать
вместе, Variant — только при явной модели; глобальные настройки не меняются.
Не запускать автоматически и не считать этот opt-in тест выполненным по сборке.

Правила проекта — [AGENTS.md](AGENTS.md); текущие локальные итерации не входят в Git.
