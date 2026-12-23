# Реестр Producer/Consumer в общем owner UI

## Статус и границы

Реализация следующего среза после [раздельной регистрации](role-registration-api.md)
реализован, проверен изолированно и установлен на рабочем5220 с отдельного согласия.
Реестр и отзыв
ключа не означают подключённый Telegram, online источника или готовность provider callbacks.

Общий раздел называется **Интеграции**, canonical URL `/#integrations`. Старые
`/#consumers` и `/?view=consumers` открывают тот же компонент/оболочку/локальный grant,
не отдельный root. Inbox и Connections остаются в том же постоянном меню.

Два списка имеют явные роли: Producer и Consumer. Имя не объединяет записи, ID
уникален в своей роли, повторная регистрация остаётся отдельной строкой. Показаны
ID, имя, дата создания, сохранённые права и статус/дата отзыва, в том числе для
отозванных ключей. «Действует» означает действующий ключ, **не online** приложения.

## Owner API Producer

Routes подключены тем же SQLite core/integration admin router. Только LocalAdmin:
cookie, точный Host, проверки Origin/Fetch Metadata; запись требует same-origin
Origin и `X-AInbox-Admin: 1`. Producer/Consumer bearer не дают owner-доступ.
Лимит request body4KiB, `Cache-Control: no-store`. Новые owner routes не получают
публичную bearer-схему в Swagger: это не API интеграционной саморегистрации.

### GET /admin/producers

Возвращает array всех зарегистрированных Producer, включая отозванных, по ID:

```json
[
  {
    "id": 1,
    "name": "Мой источник",
    "createdAtMillis": 123,
    "revokedAtMillis": null,
    "canReadOwn": true,
    "canPublish": true
  }
]
```

Ровно данные сценария реестра, без token/hash/callback URL/credentials/online.
`canReadOwn` относится к прежнему API собственных данных Producer, не grants
общего Consumer API. Для отозванной регистрации флаги сохранены для истории и
не разрешают новые запросы. Legacy publisher identity без integration metadata
не объявляется регистрацией Producer.

200 — список, включая честный пустой;401 — нет owner grant;403 — запрет browser
контекста/Host/Origin;503 — storage unavailable, **не** успешный пустой список.

### POST /admin/producers/{id}/revoke

Положительный ID Producer в пути, строго JSON `{}`. Это адресный **отзыв токена**,
не удаление данных/регистрации и не закрытие всех его обращений. Сам запрос не
переносит доставку, не отзывает callback credential и не гарантирует отмену
уже исполняющейся операции.

- 204 — Producer token отозван; повтор сохраняет первую дату и также204.
- 400 — неположительный ID;422 — неверная структура/лишние поля.
- 401/403 — нет нужного LocalAdmin/Origin/CSRF;404 — нет такой Producer-регистрации,
  в том числе если ID относится только к generic legacy publisher.
- 503 — результат не подтверждён.

В SQLite это одна атомарная адресная операция с проверкой наличия integration
metadata. История/уведомления и Consumer с совпавшим ID не меняются. Следующий
запрос отозванного Producer token отклоняется существующей авторизацией. Другие
Producer и Consumer keys не отзываются и не перевыпускаются.

## Owner API Consumer и прежние политики

`GET /admin/consumers`, ручное owner provisioning, редактирование exact grants и
отзыв Consumer сохраняют прежний [контракт](consumer-owner-api.md). Список включает
и самостоятельные регистрации без grants, и созданные владельцем ключи. Для пустых
grants явно показано отсутствие доступа; это не approval ожидание токена.

`GET /admin/integrations` и notification-policy остаются прежним отдельным
active-only API настроек completion, не полным реестром. Не добавляются поля в
его строгий policy DTO. После отзыва Producer запись остаётся в реестре, но
больше не появляется в списке активных политик. История обращений не стирается.

## Поведение интерфейса при сбоях

Отзыв Producer требует явного подтверждения с ролью/ID. Отмена не вызывает POST.
При неопределённом исходе нет автоматического второго revoke: UI читает актуальный
реестр и политики. Отказ чтения не показывается как пустой список или отзыв;
старые Producer rows скрываются до успешной повторной загрузки, Consumer управление
при этом может оставаться доступным после подтверждённого owner grant.

Подтверждением POST считается только контрактный204. Неожиданный успешный код
(например200) также переводит результат в неподтверждённый и запускает GET-сверку,
а не сообщение об успешном отзыве или автоматический повтор POST.

Навигация, lock и потеря grant скрывают чувствительные данные, ключи обеих ролей
не возвращаются поздними ответами. Существующий unknown state создания Consumer и
одноразовый показ секрета сохраняются; этот срез не меняет Idempotency-Key admission.

## Проверки

Owning verifier: `scripts/verify-integration-registry.ps1 -PlaywrightModule '<installed-playwright>'`
под общей `invoke-verify.ps1` блокировкой с уникальным SessionId. Форматирует только
изменённые Rust/UI файлы, строит свежий staged UI, запускает Clippy/workspace tests/
build и opt-in реальный Rust/SQLite/Angular сценарий с Memory LocalAdmin и видимым
maximized Chrome (`viewport:null`). Повторяет прежние Consumer/policy UI fixtures
на тех же свежих assets. Finally cleanup — только owning choices cache.

Сохранённые сценарии: все регистрации/даты/права/секреты, совпадающие имена и ID
разных ролей, адресный/repeated revoke, auth/Origin/CSRF/валидация и reopen. Native
Chrome использует production routers/storage, а потерянный ACK и outage явно
инъецируются в негативных фазах: реальная revoke-транзакция всё равно выполняется
сервером. Проверяются отдельные роли, общее меню/авторизация, отсутствие повторного
POST, outage/recovery и общая блокировка.

Фактические результаты17.12.2026:

- Owned Rust/UI fmt, Angular build, Clippy,172 default workspace tests и build — PASS;
  общий Rust fmt сохраняет прежний legacy baseline. Новые owner HTTP/SQLite тесты
  проверяют роли/повторы/revoke/защиту/секреты/сохранность и reopen.
- Реальный Rust/SQLite/Angular/Memory LocalAdmin Chrome-сценарий — PASS: обе роли,
  повторные имена, самостоятельный Consumer без grants, общее меню/grant/lock,
  явная отмена/подтверждение, неожиданный200 без мутации, применённый отзыв с потерянным
 503 ACK, GET-сверка без автоповтора, outage/recovery. Chrome/profile закрыты, reopen
  подтверждает независимую сохранность Consumer и Producer revocations.
- Native/Rust evidence: `artifacts/integration-registry/7e5db7bd8d944972ba4eb60ec4d51a43/`.
  Этот owning прогон остановился **после** успешного native-сценария на старом
  request allowlist Consumer fixture: туда не был добавлен новый GET `/admin/producers`.
  Полный wrapper exit0 для этого запуска не заявляется.
- После исправления только точного allowlist обе UI-регрессии повторены на той же
  byte-identical staged сборке:10 Consumer и23 policy checks — PASS, exit0. Rust/UI
  production inputs и кандидат после native-прогона не менялись; повторной Rust
  пересборки не делалось. Итоговый составной receipt и хеши стабильных inputs:
  `artifacts/integration-registry-ui-regressions/6cf4724f8dc241fa8f1aed356445daba/receipt.json`.
- Скриншоты `native-registry-active.png`/`native-registry-revoked.png` относятся к
  fixture, не рабочим данным; последний просмотрен штатным image read.

Нет обращений к рабочим данным/ключам, настоящему Telegram/OpenCode или модели.
Результат не разрешает автоматически перезапустить5220 или включить нового бота.

## Разрешённая установка17.12.2026

После отдельного согласия пользователя проверенный exe SHA256
`fbee84bbdb0a46de22503d264f6bfe1bed3c0cc5bcffd1649d91f9f4e4836507` и новый UI с
понятным feedback проверки owner-доступа установлены на5220, PID49496.
До записи: exact owner/PID/start/path/hash/listener guard, private online SQLite
backup и проверка кандидата на копии. После остановки — финальная online-backup
копия со всеми committed WAL, integrity/FK/history SHA384; после старта все строки
и история БД совпали с ней. БД/WAL/SHM не заменялись, ключи/права не менялись.
Старый exe/UI и обе SQLite-копии сохранены под owner-only ACL:
`%LOCALAPPDATA%/AInbox/backups/registry-2cd22b86cc3c42f79fa81d10cb6ce212/`.

Installed evidence: `artifacts/registry-deployment/2cd22b86cc3c42f79fa81d10cb6ce212/`.
Настоящий Windows owner/visible Chrome check PASS:
`artifacts/local-access/2026-12-17T09-02-58-218Z/receipt.json` — manual401 explanation,
one-time grant, Inbox, обе роли реестра, общее меню/lock без business writes.
Default `scripts/open-settings.ps1` также реально открыл Chrome и consumed grant5220.
Новый Telegram Consumer/actions по-прежнему не включены,5218 не восстанавливался.
