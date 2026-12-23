# Producer/Consumer: отдельная регистрация и управление своим подключением

## Статус и согласованный срез

Пользователь подтвердил первый контракт: `/v1/producers` и `/v1/consumers`, совместимые
старые пути и немедленная выдача Consumer-токена **без inbox grants**. Реализация
прошла Clippy, HTTP/SQLite, workspace tests, staged CLI restart и сборку.
17.12.2026 registration/registry exe/UI установлены на5220 с отдельного согласия;
это не завершённый Telegram Consumer или общий API ответов.
Последующий [полный owner реестр UI](integration-registry.md) реализован и проверен
отдельным срезом; [сведения об установке](integration-registry.md#разрешённая-установка17122026).

[Архитектура ролей](integration-model.md), [Consumer read API](consumer-api.md),
[owner/grants](consumer-owner-api.md), [Producer payload и события](core-api.md).

## API-поверхности

| Метод и canonical путь | Авторизация | Результат |
| --- | --- | --- |
| `POST /v1/producers` | Саморегистрация без bearer/approval | `201 {id,token}`; существующий Producer DTO `{name,apiBaseUrl}` |
| `GET /v1/producers/current` | Producer bearer | Метаданные только своего Producer, прежний DTO |
| `DELETE /v1/producers/current` | Producer bearer | `204`, отзыв только своей Producer-роли |
| `POST /v1/producers/current/events` | Producer bearer | Существующие active/obsolete события и receipts |
| `POST /v1/consumers` | Саморегистрация без bearer/approval | `201 {id,token}`; строго `{name}` |
| `GET /v1/consumers/current` | Consumer bearer | Собственная identity и текущие grants, без token/hash |
| `DELETE /v1/consumers/current` | Consumer bearer | `204`, отзыв только своей Consumer-роли |
| `GET /v1/consumers/inbox` | Consumer bearer + inbox grants | Прежний read API, GET не отмечает прочтение |
| `PUT /v1/consumers/inbox/{id}/read` | Consumer bearer + точный grant с `canMarkRead` | Прежняя общая явная отметка прочтения |

Это разные роли интеграций, не один read/publish ключ. Producer-токен не принимается
Consumer API и наоборот, в том числе при одинаковом числовом ID. Producer registration
по-прежнему требует `apiBaseUrl`; Consumer не предоставляет callback URL для чтения.

## Регистрация Consumer

```http
POST /v1/consumers
Content-Type: application/json

{"name":"Telegram"}
```

Имя обрезается по краям; затем1–120 символов без controls, Unicode допускается.
Лимит registration JSON16KiB. Неизвестные поля отклоняются: нельзя передать ID,
роль, grants, permissions, inbox или provider URL. Consumer endpoints отклоняют
Origin/Sec-Fetch-Site как browser requests; они предназначены для серверного адаптера,
не передачи ключей в JavaScript браузера. Все ответы сохраняют `Cache-Control: no-store`.

Токен генерируется существующим CSPRNG256-bit механизмом и возвращается один раз,
в SQLite сохраняется только SHA-256. Identity создаётся транзакционно; ошибка
хранения не подтверждается успешным201. В initial grants всегда пустой набор.
Действующий token сразу разрешает собственные GET/DELETE; ожидания approval нет.
Без inbox grants read API возвращает403, а не успешный пустой inbox.

Начальные права не выбираются анонимным клиентом и не наследуются от одноимённого
Producer. Владелец отдельно назначает разрешённые inbox через существующий
защищённый `/admin/consumers/{id}/grants`. Эти полномочия не следуют из Consumer bearer.
Регистрация видна в существующем owner listing даже без grants; полный общий реестр
Producer/Consumer UI остаётся отдельным срезом.

Каждый **явный** registration POST создаёт отдельную identity, как текущий Producer
API. Это не идемпотентное восстановление предыдущего секрета. При потерянном ответе
нельзя автоматически повторять регистрацию или обходить отзыв новым ключом.
Обязательный `Idempotency-Key` существующего **owner provisioning** не является
контрактом саморегистрации; здесь нет обещания replay выдачи секрета. Регистрационные
клиенты должны сохранять identity/token безопасно и переиспользовать при reload/restart.

Основные статусы:400 — некорректное имя;403 — browser request;413 — превышение
16KiB;422 — неверная структура/schema/неизвестные поля;400 также возможен при
синтаксически некорректном JSON;503 — сохранение не подтверждено.

## Собственное подключение и отзыв

`GET /v1/consumers/current` возвращает ровно собственные данные:

```json
{
  "id": 42,
  "name": "Telegram",
  "createdAtMillis": 123,
  "revokedAtMillis": null,
  "grants": []
}
```

После выдачи grants элемент имеет прежний вид `{inbox,canMarkRead}`. Это только
действительно выданные права, без перечисления чужих inbox или provider credentials.
Имена не доказывают подлинность/online, числовой ID не заменяет авторизацию.

`DELETE /v1/consumers/current` принимает тот же Consumer bearer, не произвольный ID.
Актуальность identity повторно проверяется внутри write-транзакции; stale cached
principal не может переписать отзыв. Следующие GET/DELETE/read получают401.
Повтор DELETE с уже отозванным токеном также401, как у Producer. Обращения, grants
в истории и другая роль того же приложения не удаляются. Уже начатый snapshot
может закончиться; отзыв не обещает отменить любой исполняющийся внешний запрос.

GET self:200/401/403/503. DELETE self:204/401/403/503. Доступа к owner/admin или
возможности самому расширить grants эти endpoints не дают.

## Совместимость и OpenAPI

Старые пути работают без HTTP redirect, через те же handlers и сохранённые identities:

| Старый путь | Canonical путь |
| --- | --- |
| `/v1/integrations` | `/v1/producers` |
| `/v1/integrations/current` | `/v1/producers/current` |
| `/v1/integrations/current/events` | `/v1/producers/current/events` |
| `/v1/consumer/inbox` | `/v1/consumers/inbox` |
| `/v1/consumer/inbox/{id}/read` | `/v1/consumers/inbox/{id}/read` |

Ключи не перевыпускаются, ID/права/история не копируются. Смена пути не создаёт новую
регистрацию и не требует перезагрузки установленного плагина. Прежние publisher
notification/choice/text маршруты в этом срезе не переименовываются и не становятся
общим Consumer action API.

Core OpenAPI показывает canonical Producer группу с `producerBearer`, Consumer
с `inboxConsumerBearer`. Совместимые старые Producer пути сохраняют прежнюю схему
`consumerBearer` — историческое название, не новый Consumer-токен. Shared schemas
дублирующим API не расходятся. Swagger остаётся GET-only, без сохранения bearer.

## Границы проверки

Owning verifier: `scripts/verify-role-registration.ps1`, только под общей
`invoke-verify.ps1` блокировкой с уникальным SessionId. Использует disposable SQLite/
loopback HTTP и копию native executable, не рабочие credentials/БД/бота/модель.
`-FormatOwned` форматирует только затронутые Rust-файлы; `-TargetedOnly` запускает
адресные HTTP-тесты без полного Clippy/workspace/build. Finally cleanup сохраняет
receipt/exe и очищает только owning choices cache по существующей политике.

Фактические результаты17.12.2026:

- До реализации4 новых сценария воспроизвели отсутствие canonical API/описания
  (404 и отсутствующие OpenAPI paths), не ошибку компиляции.
- После реализации4/4 HTTP/SQLite сценария PASS: регистрации/repeats/hash/no-grants,
  несовместимость ролей, canonical/старые пути, общий mark-read, self-revoke/reopen,
  stale principal, неизвестные поля/browser/размер/rollback/concurrency и OpenAPI.
- Весь default workspace, включая прежние source/consumer/admin тесты, PASS.
  Расширенный `tests/core_runtime.rs` запускает отдельную копию executable с другой
  cwd, регистрирует обе роли, перезапускает только свой процесс и проверяет Consumer
  metadata/no-grants/отзыв плюс совместимость Producer aliases — PASS.
- Owned fmt, Clippy и build PASS; общий fmt сохраняет прежний legacy baseline,
  не исправленный и не скрытый этим срезом. Default graph без SQLx/parking_lot.
- Receipt: `artifacts/role-registration-verify/69598ba329b84f708ca08d733d8a472d/receipt.json`.
  Finally cleanup завершён, кандидат сохранён, но **не установлен**. Рабочий5220
  не перезапускался, старый5218 не восстанавливался; реальные сообщения/модель/
  PostgreSQL не использовались. UI-функции в этом срезе не изменялись.

Это проверка первого API-среза, не подтверждение Telegram/нового реестра UI/
provider callbacks/production deployment. Для рабочего обновления нужен отдельный
согласованный lifecycle и проверка установленного приложения.
