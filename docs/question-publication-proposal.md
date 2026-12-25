# Контракт: сохранение вопросов Producer без исполнения ответов

## Контекст проекта R053 — реализован и проверен, не установлен

Active-публикация и разрешённая Consumer-проекция получили необязательный
`projectContext: { "title": "AInbox", "iconText": "📁" }`. Нужен непустой
`sourceRef.projectId`; он остаётся идентификатором, а контекст — только отображением.
Title:1–240символов, optional iconText:1–16, непустые, без управляющих символов;
лишние ключи не принимаются. Это не URL, asset API, callback или новый action grant.
URI/aliases, прежние поля, ID, токены и права сохраняются. Owner UI не расширяется.

Снимок неизменяем, как прочее содержимое обращения: повторы идентичны; добавление,
изменение или удаление контекста у уже сохранённого active даёт409. Старая история
не обогащается и не доставляется заново. Поздний active после tombstone может
сохранить display snapshot, но не оживить обращение/доставку. Core добавляет только
`202612240001_project_context.sql`;36прежних SQL-файлов сохраняются по хешам.

OpenCode-плагин читает Project API своего проверенного host2.2.7 и выбирает только
точный Location.project.id/canonical, не первый/последний активный проект. Если имя
не задано, берётся basename подтверждённой canonical-папки, не полный путь/worktree.
Если нет пригодного текстового emoji, используется общий📁; картинки/data URI/URL
не скачиваются. Контекст фиксируется при первом снимке вопроса; rename/reopen не
меняют публикацию. Ошибка чтения display metadata не подавляет сам вопрос.

Telegram показывает проект в исходном полном сообщении и во всех шагах typed
ответа, включая подтверждение. Журнал адаптераv8 хранит context рядом с черновиком;
переход v7→v8 добавляет nullable-колонку, сохраняя bindings, IDs, флаги, черновики,
операции и старые fingerprint layouts. Наличие контекста не меняет адрес ответа
и не выдаёт права. Рабочая установка этим изменением исходников не обновляется.

`scripts/verify-project-context.ps1`: только через общую invoke-verify блокировку;
`-BackendOnly` — лишь core, `-TargetedOnly` — адресные core/adapter/fake Bot/native
проверки. Полный режим также Node workspace и существующий Rust quality gate.
Полный результат: `artifacts/telegram-project-context/b645e0e7b9ca4110a99d1d8e0152b0dd/receipt.json`
(`passed-not-installed`), Rust quality `6b54611d6dfb4c189abde61db0245497`:
fmt/строгий Clippy/архитектура/352 workspace tests PASS,15 opt-in ignored, build.
Node240 и адресные HTTP/SQLite/source/adapter/fake Bot сценарии переиспользованы
по проверенным хешам. Рабочие OpenCode/Telegram не обновлены; live-показ нового
контекста не проверен. Старые SQL сохранены, проверочный кэш очищен.

## Native binding — 23.12.2026

Для OpenCode 2.2.7 отдельно реализован `native-question-client.mjs` с официальным
`@opencode/client` строго 2.2.7 (MIT). `Service.discover`/`Service.headers` используют
штатную локальную регистрацию и auth; `ensure`/`stop` не вызываются. До forms
проверяются PID текущего процесса, версия и явная location/project. Чужой процесс
или проект отклоняется без fallback. Credentials не попадают в plugin options,
storage или diagnostics; forms-запросы не следуют redirects и не повторяют POST.
Локальная регистрация сервиса при этом считается доверенной; её discovery-probe
выполняет сама библиотека до прикладных guards.

Адаптер отдельно проверен **внутри private OpenCode**: pending/detail, точные
singleChoice/text/multipleChoice ответы root и текстовый ответ child, отказ при
parent SID + child form ID, повторе после settlement; обе свои session удалены.
Model/core/Telegram calls отсутствуют. WorkspaceID и standalone host без штатной
регистрации пока не поддерживаются; проверенный путь — managed loopback host.

Source scheduler теперь подключён в исходном коде: public form events и startup
pending snapshot проходят через durable question bridge. Completion-флаги и
includeChildSessions на вопросы не действуют. Ошибка native binding не останавливает
completion. После повторного запуска известные формы сверяются адресно; отсутствие
в списке или ошибка связи не означает закрытия. Дубли не создают новую публикацию.
Root/child active и terminal cleanup проверены private native→fake core при global
completion OFF и пустой completion selection; Node207 PASS, frozen package loader PASS.

Callback `answerQuestion` теперь тоже подключён в исходном коде: existing action
ledger выбирает точную опубликованную пару externalId/sourceRef, проверяет native
content и значения полей, затем отправляет один адресный form reply. Успех требует
подтверждённого точного native answer; uncertain outcome остаётся `unknown` без
повторного применения. Private root/child callback и dedup проверены, Node220 PASS.

Telegram input/rendering также подключены в исходном коде и проверены сквозными
fake Bot→real core/Node→fake native tests (Rust309/Node220): journalv5/drafts,
buttons/text/explicit submit, parallel root/child/restart/unknown/cleanup.
Отдельное setup UI consent на canAnswerQuestions подключено и проверено в видимом
Chrome: старый completion consent не расширяется, task/read права сохраняются,
будущие источники не получают права автоматически. Рабочие grants не менялись.
В ITR141 пакет UI/adapter/r026 отдельно установлен локально с согласия владельца.
Journal v5 и сохранность данных, served UI hashes и active r026 в AInbox/boy-scout
проверены без core/OpenCode restart. В ITR146 по отдельному согласию владельца
replies/polling включены, action rights выданы только 137 текущим read-granted inbox
без расширения чтения и process restart. Настройки подтверждены GET; реальный
Bot/model E2E и все прежние клиентские окна не подтверждены.
Повтор из корня проекта
через общую `invoke-verify.ps1` блокировку с новым SessionId:
`scripts/verify-native-questions.ps1 -Callback` (включает publication). Он запускает Node tests и собственный native
host, не устанавливает приложение и не использует рабочие sessions/credentials.

## Publication-first контракт

**Статус: контракт согласован, AInbox-only реализация проверена (ITR-067), не установлена.** Пользователь выбрал порядок
publication-first: сначала сохранить вопрос и его актуальность, затем отдельно
спроектировать ответы через исходный Producer. Этот документ описывает конкретный
wire первого среза. Пользователь отдельно согласовал его AInbox-only реализацию
с изолированными HTTP/SQLite tests. Рабочая установка и следующие действия не
разрешены этим согласием.

## Рекомендуемый вариант

Существующий `POST /v1/producers/current/events` расширен необязательным объектом
`question` **только у active**. Существующий alias `/v1/integrations/current/events`
использует тот же handler и формат. Не вводить второй lifecycle/namespace запросов.

Преимущества: сохраняются текущие токены, immutable content, tombstones, атомарное
сохранение и receipt. Обычные active/obsolete completion payload не меняются.
Альтернатива — отдельный `/current/questions`, но тогда потребуется согласовать
взаимодействие двух lifecycle-поверхностей и коллизии их IDs; для этого среза
отдельного поведения он не даёт.

## 1. Producer: active вопрос

Bearer — своей Producer-регистрации, не Consumer или owner cookie. Namespace и
inbox определяются сервером. Нельзя передать Producer ID, callback URL, credentials,
native-команду или адрес назначения ответа.

```json
{
  "externalId": "question-stable-id",
  "state": "active",
  "title": "Выбор окружения",
  "message": "Перед публикацией нужно уточнить параметры.",
  "sourceRef": {
    "projectId": "opaque-project-id",
    "sessionId": "opaque-session-id",
    "requestId": "opaque-original-question-id"
  },
  "question": {
    "fields": [
      {
        "key": "target",
        "type": "singleChoice",
        "title": "Куда публиковать?",
        "required": true,
        "options": [
          {"value": "test", "label": "Тестовое окружение"},
          {"value": "prod", "label": "Рабочее окружение"}
        ],
        "allowCustom": false
      },
      {
        "key": "comment",
        "type": "text",
        "title": "Комментарий",
        "required": false
      },
      {
        "key": "checks",
        "type": "multipleChoice",
        "title": "Какие проверки нужны?",
        "required": true,
        "options": [
          {"value": "smoke", "label": "Короткая проверка"},
          {"value": "regression", "label": "Регрессия"}
        ],
        "allowCustom": true
      }
    ]
  }
}
```

`title` и `message` — заголовок и пояснение обращения; поля не дублируют их
автоматически. `question` описывает, что спрашивается, **не доступное действие**.
Его отсутствие означает прежний текстовый event, независимо от вопросительных
знаков. Числами/именем приложения тип обращения не угадывается.

### Адресация и границы

- Для вопроса обязательны `sourceRef` и его `requestId`. Другие существующие поля
  `projectId/sessionId/executionId/messageId` передаются при наличии проверенных IDs.
  Для OpenCode обязательны sessionId и requestId, где requestId = native form.id.
  Для другого Producer sessionId не выдумывается, если у него нет сессий.
- Source IDs сохраняются точно, не trim/перекодируются и не дают прав ответить.
  Непустые строки до200символов, без controls, как текущий SourceReference.
- `externalId` стабилен для одного исходного вопроса в пределах одной регистрации
  Producer. Native requestId сам по себе не глобальный ID AInbox. В плагине
  externalId выводится из binding/location/session/form IDs и сохраняется при reload.
- В одном namespace `(Producer, externalId)` нельзя заменить уведомление вопросом
  или вопрос иным содержимым. Это409, не автоматическая миграция.
- `title` — текущие1–240символов после trim, без controls; `message` — непустой
  точный текст до1MiB UTF-8, без NUL. Общий body limit остаётся2MiB.

### Минимальная форма вопроса

Все поля ниже принадлежат общему контракту AInbox, не native DTO OpenCode.
Имена `key/value/label` не меняются искусственно: они нужны для адресного выбора
поля и значения будущим клиентом; source metadata/tool payload не передаются.

| Поле | Правило |
| --- | --- |
| `question.fields` | Упорядоченный массив1–32полей |
| `key` | Уникальная внутри вопроса точная непустая/не whitespace-only строка1–200символов, без controls; без trim |
| `title` поля | Непустая строка1–240символов, без controls; без trim |
| `description` поля | Необязательный непустой поясняющий текст, без NUL |
| `required` | Обязательный boolean, без неявного default |
| `type` | `text`, `singleChoice` либо `multipleChoice` |
| `options` | Только у choice:1–100вариантов, порядок сохраняется |
| `options[].value` | Уникальная в поле точная непустая/не whitespace-only строка1–200символов, без controls; без trim |
| `options[].label` | Непустая строка1–240символов, без controls; без trim |
| `options[].description` | Необязательный непустой текст, без NUL |
| `allowCustom` | Обязательный boolean у choice; разрешён ли ответ вне вариантов |

У text нет options/allowCustom; у choices оба обязательны. Непустые отображаемые
строки не могут состоять лишь из пробелов; исходный текст не обрезается/не trim.
Суммарный размер UTF-8 строковых значений внутри question — до1MiB;
вместе с envelope всё равно действует body limit2MiB. Неизвестные/лишние поля,
повторяющиеся keys/values и пустые options отклоняются целиком. Keys/values
регистрозависимы. Arrays сравниваются с учётом порядка; порядок JSON-ключей неважен.

В первом контракте **нет** произвольной JSON Schema, числовых/external полей,
условий видимости, defaults, pattern/format и дополнительных ограничений ввода.
Это намеренно ограниченный срез обычных вопросов, не универсальный forms framework.
Добавлять такие возможности позже — отдельное согласование, не JSON escape hatch.

## 2. Подтверждённая неактуальность

Прежний payload, без question/sourceRef:

```json
{
  "externalId": "question-stable-id",
  "state": "obsolete",
  "reason": "answeredElsewhere"
}
```

Прежний набор reasons не меняется. Для вопроса нормальные основания — исходный
ответ, отмена/закрытие владельцем, замена или отзыв. Продолжение выполнения само
по себе не доказывает закрытие конкретного вопроса. Сбой связи, пустой ответ
с ошибкой, закрытие браузера или completion OFF не являются obsolete.

Сохраняется текущая [семантика lifecycle](integration-lifecycle-proposal.md):

| Условие | Результат |
| --- | --- |
| Первый active |201после commit вопроса/уведомления/необходимого delivery admission |
| Повтор равного валидированного active |200, без второй записи/доставки |
| Иной active с тем же externalId |409, включая изменение question или sourceRef |
| Obsolete после active |200, терминальный переход; история/структура сохраняются |
| Obsolete раньше active |201, tombstone; поздний active заполняет только историю |
| Active после tombstone |200, остаётся obsolete, без доставки/доступных действий |
| Повтор obsolete |200, первая причина/время сохраняются |

Receipt остаётся `{externalId,state,changed}`, state=`active|obsolete`.
Obsolete скрывает запись из активной выдачи, отменяет pending delivery и сохраняет
cleanup admission в одной транзакции. Это не готовый Telegram cleanup worker и не
подтверждение уже выполненного действия. Ничего физически не удаляется.

Ошибки сохраняют текущую семантику:400invalid values,401key,403scope/browser
guard,404не Producer,409immutable/namespace conflict,413body limit,422schema/
unknown fields,503нет подтверждённого сохранения. Публичный bind/CORS не добавляются.

## 3. Consumer: только чтение

В существующий entry `GET /v1/consumers/inbox` (и совместимый старый alias)
добавлено **необязательное** поле `question` с той же структурой fields.
У обычных/прежних entries поле отсутствует, а не превращается в обязательный null.
Имеющиеся id/source/title/message/sourceRef/readAtMillis/state/canMarkRead
сохраняют свои значения. PUT `/inbox/{id}/read` возвращает тот же расширенный entry.

`state=active|inactive` остаётся видимостью записи, не разрешением на ответ.
При includeInactive сохраняется question исторической записи. Права чтения —
прежние явно выданные inbox grants, initial grants саморегистрации по-прежнему пусты.
Типизированное содержимое не требует отдельного права читать уже разрешённое обращение.
GET ничего не закрывает/не отмечает read; read не отвечает и не отменяет вопрос.
Явное read не запускает очистку ещё актуального вопроса и не отменяет его pending
delivery. Терминальная актуальность и общее прочтение независимы.

Не добавляются canReply, ответ, pending operation, callback URL и route действия.
Consumer не получает Producer-токен. Native Form.Answer, metadata и внутренний
storage плагина не выдаются. `nextAfter` остаётся пагинацией, **не feed изменений**.
Существующие clients должны быть проверены на additive field до установки:
строгий deserializer может его не принять. Старый клиент, игнорирующий question,
не считается поддерживающим просмотр полной формы или отправку ответа.

Owner UI/API этим контрактом не получают новый renderer/forms. Если отображают
лишь title/message, это только заголовок/пояснение, не доказательство показа полного
вопроса. Отдельная доработка UI не должна добавлять неработающие кнопки ответа.

## 4. Граница будущего OpenCode-адаптера

- Публиковать только из явно включённого/разрешённого source/location scope.
  Наличие регистрации не расширяет scope на все доступные серверу проекты.
- Внутри этого scope вопросы root/child принимаются независимо от session watch,
  includeChildSessions и completion cutoff. Не использовать completion-selected
  sessions как request allowlist. Детали включения source scope при подключении
  адаптера сверить отдельно; этот документ не меняет global config.
- Обрабатывать form.created/replied/cancelled через public plugin API. Подписку
  и адресную сверку известных IDs строить без окна между snapshot и событиями.
- В первом mapping поддерживать только формы, полностью представимые указанными
  text/singleChoice/multipleChoice. Native key/options.value сохраняются точно.
  Неявные defaults native required/custom можно нормализовать только после проверки
  их семантики в поддерживаемой версии; отсутствие boolean в native не угадывать.
- Если native содержит неподдержанные constraints, defaults, hidden/when, numeric
  или external fields, **не публиковать частичный вопрос** и не превращать его
  молча в произвольный текст. Явная безопасная диагностика unsupported form;
  исходная форма остаётся в OpenCode. Это ограничение первого mapping, не полнота
  поддержки всех native forms. Ни URLs, ни произвольный metadata не исполняются.
- Из native form contract гарантированы sessionID/id/title/fields, а не execution/
  message IDs. Дополнительную адресацию не выводить из произвольного metadata.
- Хранить очередь публикации/obsolete до HTTP receipt; повтор/restart не создают
  новую регистрацию/новый externalId. При сбое источника pending не закрывать.
  Перепроверять подтверждённое состояние известных форм адресно на стороне плагина;
  не возвращать обход сессий в ядро. Уже исчезнувшие неизвестные вопросы могут
  быть невосстановимы: stream не replay-журнал.

## 5. Проверяемый следующий результат после согласования

Первый implementation patch: только AInbox schema/domain + SQLite admission +
read-only Consumer projection + OpenAPI. Изолированные HTTP/file-SQLite проверки:
три вида полей, invalid payloads, дубли/порядок/tombstones, cross-role/source/grants,
общее read без закрытия/cleanup/pending-delivery cancellation, сохранность после
reopen, атомарный rollback и unchanged completion payload/aliases.
Новые миграции additive, прежняя история `_sqlx_migrations` не переписывается.

OpenCode normalizer/подписка/очередь — следующая отдельная итерация после этого,
с fixtures параллельных sessions/root/child OFF, событий во время сверки,
unsupported forms и restart. Реальные model calls не требуются для fixtures.

Нет новых dependencies, reply/permission/provider wire, Telegram polling/send,
рабочей установки/restart, commit/push или обещания сквозной готовности.

## Решение владельца

Согласованы additive question в existing events/read projection, явно ограниченные
три вида полей и описанный AInbox-only срез с изолированными HTTP/SQLite tests.
Расширение native forms/actions и рабочая установка отдельно.

## Фактическая проверка ITR-067

- `tests/questions_sqlite.rs`:9реальных loopback HTTP/file-SQLite сценариев PASS.
  Три вида полей и точные тексты/IDs проходят roundtrip; read общий для двух
  Consumers, не закрывает вопрос, не отменяет outbox и не создаёт cleanup.
  Проверены canonical/alias пути, отсутствие question у прежних уведомлений,
  schema/errors/limits, source-neutral requestId без выдуманной session,
  immutable conflicts и изменение порядка полей/вариантов, дубли и гонки,
  tombstone-before-active, obsolescence и структура истории после reopen.
  Fault triggers подтверждают rollback admission, late fill и cleanup.
  Grants/отзыв/роли/browser guard и отсутствие нового reply API проверены.
-4domain question tests и2добавленных migration tests входят в полный default
  workspace:187passed,6ignored,0failed. Старые семь migration history rows/checksums
  сохранены, новая колонка откатывается при ошибке фиксации истории. Ignore не
  является подтверждением live native/UI/PostgreSQL-проверок.
- Owned fmt, Clippy `--workspace --all-targets --locked --no-default-features`,
  build и20schema/shared-SQL checks PASS. Whole-workspace fmt сохраняет прежний
  baseline семи legacy files (BSR-b9a53097b1857e18897e0fa5712b7bd2); они не исправлялись.
- Первый прогон6/8выявил неверное имя allow_custom в generated OpenAPI и неверный
  test body старого text-reply. Явный serde rename и исправление fixture проверены
  повторно; первоначальный failure сохранён, не переобозначен.
- Evidence: `artifacts/questions-verify/cd1a85278a044b4ebee785f9e3332352/receipt.json`.
  Проверочные кэши очищены finally hook; exe/PDB и receipts сохранены.
- Сборка не устанавливалась. Подключение native producer mapping, показ формы в owner UI,
  реальные вопросы/permissions/ответы и Telegram новым путём не проверены и не готовы.

Повтор из корня AInbox, только через общую локальную verify блокировку:

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ([guid]::NewGuid().ToString('N')) -Command "& 'C:/Users/denis.aktuganov/Desktop/AInbox/scripts/verify-questions.ps1'"
```

## Изолированный native mapper ITR-071

### Уточнения отображения R044 / ITR157 (исходники проверены, ещё не установлены)

Вопрос и его карточка начинаются с «❓ Вопрос от агента» и показывают имя исходной
сессии. Плагин заполняет существующий sessionTitle из адресно проверенной native
metadata; старые события/названия не переписываются. Wizard показывает выбранные
человеческие labels перед «Отправить»; длинная сводка явно обозначена как preview,
точный typed answer сохраняется полностью. Завершение выбора не отправляет ответ.

После подтверждённого результата остаётся отдельный receipt с ID вопроса, именем
сессии и выбором. Accepted не означает выполнение агентом нового поручения;
unknown/stale/rejected не выглядят как успех. Очистка устаревшей карточки не задерживается.
Own adapter journal v6 сохраняет receipts, не backfill-ит старые ответы; неизвестный
Bot outcome/crash не переотправляет notice/action, явный429 учитывает cooldown.

Проверки: `artifacts/question-feedback/d549bc17b54140c5aebea115351ccebf/receipt.json`,
232Node/317Rust,7question-flow fixtures, fmt/Clippy/build PASS. Рабочее применение
нового adapter/source и настоящий Telegram тест этого отображения ещё не выполнены.
Повтор только под общей блокировкой:
`scripts/verify-question-feedback.ps1 -FormatOwned`.

### История mapper

**Уточнение R044 / ITR155:** live встроенный `question` в OpenCode2.2.7 передаёт
поле string/options/custom без `required`. Прежний mapper отвергал его как
`unsupported_native_question`, поэтому прежние fixtures с явным boolean не
подтверждали настоящий сценарий. Изолированная проверка native2.2.7 установила:
для string/multiselect отсутствие required эквивалентно false — missing/empty
answer принимаются (204), при явном true отклоняются (400). В исправленных
исходниках это нормализуется в явный `required:false` AInbox; его wire-контракт
не меняется. Title/custom omissions и прочие неподдержанные constraints не
разрешаются этим изменением. Исправление r028-question-required-20261224 применено
по отдельному согласию:83loaded sources, без restart/reload. Live ответ пользователя
из Telegram вернулся в точную native форму, GET подтвердил answered и ожидаемое
значение. Владелец отметил отсутствие понятного подтверждения у бота: этот feedback
ещё не исправлен; не считать весь UX завершённым. Ниже — исторические границы ITR071.

`integrations/opencode/src/question-normalizer.mjs` содержит чистый
`normalizeQuestion(form, nativeVersion)` для проверенного контракта2.2.7.
Возвращает только `{title, sourceRef, question}`; `sessionId/requestId` берутся из
native `sessionID/id`, execution/message IDs не извлекаются из metadata.
String без options становится text, string с options — singleChoice,
multiselect — multipleChoice. Точные field keys/values/labels/order сохраняются;
обрезается только внешний title по существующей нормализации envelope AInbox.

Отсутствующие required/title/custom не получают выдуманного default. Unsupported
constraints/types/unknown properties отвергают всю форму, settled Detail не
становится активным вопросом. Статические диагностические коды не раскрывают
native metadata/ответы. Это ограниченный mapper, а не поддержка всех native forms.

Guarded `scripts/verify-question-normalizer.ps1`:12targeted и130full Node tests PASS,
оба child exit0. Receipt:
`artifacts/question-normalizer/2803caea6dfc40dd983ae612e17d7d84/receipt.json`.
Проверены exact mapping, параллельная адресация, отсутствие mutation/aliases,
unsupported/malformed/settled snapshots, границы counts/Unicode/UTF-8 и версии.
Прежний нестабильный oversized HTTP test здесь прошёл; это не исправление его BSR.

Mapper **не импортирован в entrypoint/source**, не создаёт externalId/outbox,
не подписывается на события и не публикует данные. Он не подтверждает liveness,
не обходит completion gates в работающем plugin и не активирован в OpenCode.
Реальных native/model/Telegram calls не было. Новый core question API по-прежнему
не установлен; source eligibility, stable IDs, durable публикация и сверка —
следующая отдельная граница, permissions/actions/Telegram — отдельно.

Повтор проверки из корня:

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ([guid]::NewGuid().ToString('N')) -Command "& 'C:/Users/denis.aktuganov/Desktop/AInbox/scripts/verify-question-normalizer.ps1'"
```
