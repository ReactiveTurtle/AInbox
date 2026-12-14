# SQLite Inbox Core: регистрация интеграций

## Статус

Первый выбранный пользователем срез реализован в исходниках, **но не скомпилирован и не проверен в runtime**. Kaspersky blocker (internal report) не снят. Выполнена только адресная rustfmt-проверка; это не подтверждает работу HTTP/SQLite. Новый режим не включён в рабочем экземпляре.

`serve-core` — отдельный режим того же `ainbox` executable, не микросервис и не второй backend в одном запросе. Он запускает только SQLite consumer Inbox API и регистрацию. PostgreSQL, OpenCode, Telegram/VK workers, административный UI и исходящие provider callbacks не подключаются. Старые `serve`/`key` остаются прежними; `scripts/run-service.ps1` по-прежнему запускает старый режим.

После снятия блокировки и успешной проверки подготовленный запуск: `ainbox serve-core 127.0.0.1:5220`. Команда пока **не проверена**, старый executable может её не поддерживать; не выдавать сохранённый прежний candidate за новую сборку.

БД — `ainbox.sqlite3` рядом с executable, не в cwd и не внутри binary. Каталог должен быть доступен на запись; fallback на PostgreSQL/другую папку или запуск от администратора не выполняются. `AINBOX_DATABASE_URL`, настройки OpenCode и `AINBOX_UI_DIR` для core не используются. Секреты адаптеров не переносятся в SQLite. При WAL действуют прежние правила backup `-wal/-shm`.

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

- `GET /v1/integrations/current`, Bearer token: `{id,name,apiBaseUrl,createdAtMillis}`. Ни token, ни hash не выдаются.
- `DELETE /v1/integrations/current`, Bearer token: `204`, отзыв своего token без удаления истории. Следующие запросы, включая повтор DELETE с отозванным token, получают `401`. Уже исполняющийся запрос отзыв не отменяет. Удалять чужой ID нельзя: такого endpoint нет.
- Существующие `/v1/notifications`, `/v1/inbox`, явное `/read`, `/v1/requests` и `/v1/text-requests` используют token и его собственный scope. Текст/choice replies пока только сохраняются; исходящая доставка в provider API — следующий отдельный срез.
- `GET /health` проверяет SQLite. Core Swagger показывает только core routes и registration, без native completion/permission routes. Try-it-out по-прежнему только GET. Все ответы имеют `Cache-Control: no-store`.
- `/admin/*` отсутствует; отсутствие admin UI в этом режиме не означает снятия защиты административного UI старого режима.

## Подготовленные проверки

- `tests/integrations_sqlite.rs`: реальный loopback HTTP и SQLite files, две регистрации с одинаковым именем, ограничение scope/fields, отсутствие provider calls и повторной выдачи секрета, revoke/reopen, rollback identity при ошибке metadata и конкурентные регистрации. Старый router не открывает registration.
- `tests/core_runtime.rs`: собственный staged executable в Unicode/space каталоге и другая cwd, намеренно нерабочий PostgreSQL/native fixture env, health/registration/publish, проверка adjacent SQLite, abrupt stop/restart/read/revoke и отказ от публичного bind. Копируется только candidate приложения после сборки, не flagged build-script. Сценарий **не запускался** из-за security blocker.
- `scripts/verify-core-registration.ps1 -FormatOwned -FormatOnly` под общей invoke-verify блокировкой: только собственный rustfmt, без сборки/запуска приложения. Этот вариант выполнен успешно 11.12.2026; finally-cleanup тоже прошёл.
- Полный `verify-core-registration.ps1` без `-FormatOnly` — fmt/clippy/tests, **только после снятия security blocker**. Он не запускался. Посторонний full-fmt blocker может по-прежнему остановить его до тестов; чужие файлы автоматически не форматируются.

Повтор только безопасной проверки форматирования из корня AInbox:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-core-registration.ps1'' -FormatOnly'
```

Этот срез не завершает общий перенос старого приложения на SQLite, не включает OpenCode plugin и не удаляет прежний poller.
