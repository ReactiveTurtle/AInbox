# Архитектура AInbox

## Цель и статус

Для R057 пользователь выбрал вариант C: модульный монолит с отдельными
`ainbox-domain` и `ainbox-application`, а API, Infrastructure и Bootstrap —
в корневом пакете `ainbox`. Telegram остаётся внешним Consumer-адаптером и
отдельным workspace member `integrations/telegram`, а не частью ядра.

Это целевая организация, внедрённая ограниченно для саморегистрации Consumer
(R057-01), порта хранения секретов (R057-03), композиции Bootstrap (R057-04),
переходного порта транспорта Producer actions (R057-05), Consumer self-access
(R057-06), owner-управления Consumer (R057-07), Consumer inbox list/read (R057-08),
Consumer actions/receipts (R057-09), Application dispatch (R057-10) и Producer
identity (R057-11) и reverse enrollment/disable Producer actions (R057-12).
Остальные модели и сценарии не объявлены перенесёнными: прежние пути остаются.
R057 не завершён. Ограниченный review R057-01 пройден без новых actionable findings;
его code/tests остались неизменными при R054. Другие границы ещё предстоит рассмотреть.

## Границы и зависимости

Три core-пакета и их compile-time зависимости:

```text
ainbox (root) ──→ ainbox-application ──→ ainbox-domain
      └────────────────────────────────→ ainbox-domain
```

Domain сейчас использует только стандартную библиотеку; Application зависит
от локального Domain. Это границы пакетов, а не новые процессы: ядро остаётся
одним приложением и не требует отдельного runtime для каждого слоя. Внешний
Telegram-адаптер взаимодействует с AInbox как Consumer общего API; его
размещение не следует выводить из графа core-пакетов.

Пять логических слоёв: Domain содержит предметные правила; Application —
сценарии и необходимые им порты; API преобразует внешний запрос и ответ;
Infrastructure реализует порты и работу с внешними ресурсами; Bootstrap
собирает зависимости. Предметные модули, например Consumers и Inbox, относятся
к ответственности внутри этих слоёв, а не требуют отдельного процесса на модуль.
Это описание цели, не утверждение, что вся существующая кодовая база ей следует.

Отдельные crates сами по себе не гарантируют SOLID или 9 GRASP: важны реальные
обязанности и направление зависимостей. Information Expert относит проверку
предметного значения к Domain; Controller — координацию сценария к use case;
Creator — сборку конкретных зависимостей к Bootstrap. DIP/ISP выражаются узкими
портами потребностей сценария; Infrastructure отвечает за атомарность хранения,
не перенося детали SQLite в Domain. Это краткая привязка принципов, а не
доказательство соответствия всего приложения.

## Внедрённый срез R057-01

Для `POST /v1/consumers` текущая цепочка:

```text
API route → register_consumer → ConsumerRegistrationStore → SqliteInbox
          → существующая атомарная операция admission
```

`ConsumerName` в Domain проверяет имя; Application определяет use case и узкий
порт. Новый HTTP handler получает именно registration store, без необходимости
`InboxService` или полного `InboxRepository`. Реализация порта в Infrastructure
использует существующий SQLite admission с пустыми initial grants; композиция
находится в `src/service/http.rs`. Прежние registration handler и use case
удалены; на тот момент остальные операции Consumer оставались в старых компонентах.
Новый API пока частично использует корневой `ServiceError`.

Публичный wire и права в этом срезе не менялись: самостоятельная регистрация
сразу создаёт отдельную Consumer identity и действующий токен, без initial inbox
grants, Producer/admin прав или ожидания approval. Секрет возвращается один раз;
проверочный хеш хранится, GET секрет не возвращает. Собственные GET/DELETE
доступны с токеном; чтение inbox без grants даёт 403. Существующие aliases и
контрактные assertions проверены, но побайтовое сравнение всего OpenAPI отдельно
не выполнялось. Подробнее о регистрации: [role-registration-api.md](role-registration-api.md).

## Срез R057-03: порт секретов

Application владеет `SecretStore: Send + Sync` с операциями get/set/delete и
`SecretStoreError::Unavailable`; `WindowsSecrets` в root Infrastructure сохраняет
прежнюю логику keyring. `src/secrets.rs` сохраняет совместимые re-export. Ошибка
порта преобразуется в root `ServiceError::Unavailable`; сам `ServiceError` и его
HTTP-преобразование остаются в root, включая явные преобразования admin и VK.
В этом срезе service callers и bootstrap не переносились. Отдельный
порт секретов `ainbox_telegram` не менялся; wire, права, данные и зависимости
этого среза не менялись.

## Срез R057-04: Bootstrap

`src/bootstrap.rs` экспортирует канонические точки входа; private `core` владеет
композицией и lifecycle, private `routes` собирает owner routes с переданными
repository, портом секретов, origin и control. `service/core.rs` оставлен как
совместимый re-export, CLI вызывает `crate::bootstrap::serve` напрямую. Bootstrap
зависит от прежних низкоуровневых HTTP builders и service use cases: они не стали
автоматически частью чистого Application. Архитектурная проверка выделяет Bootstrap
вне Application и запрещает зависимость model от него; прежние запреты pure crates
сохранены. Это разделение сборки зависимостей Creator/Controller, а не доказательство
всех SOLID/GRASP. Wire, CLI, auth, БД, зависимости и security policy не менялись.

## Срез R057-05: транспорт Producer actions

В R057-05 root `service::action_dispatch` определял `ProducerActionTransport`, а
generic `DispatchCoordinator` планировал через порты без зависимости от reqwest.
Тогда job, состояния, source, ошибка и Tokio run loop оставались в root: это была
переходная граница. Её последующее изменение описано в R057-10; тогда `callback_base` и
`hex_key` находились в legacy `producer_actions`, их перенос описан в R057-12. Wire, auth, БД, URI,
schema и зависимости в R057-05 не менялись.

За проход выполняется не более одного GET и одного нового POST после durable claim;
неизвестный исход сверяется через GET без повтора мутации. Адрес исходного запроса,
лимиты и настройки транспорта сохранены. Это не свидетельство чистоты всех границ
или полного соответствия SOLID/GRASP.

## Срез R057-06: Consumer self-access

Domain проверяет borrowed `ConsumerCredential`: 71 байт, `ainbox_` и ASCII hex
с сохранением точных байтов без нормализации регистра и пробелов. Application
содержит `current_consumer`, `revoke_current_consumer`, узкий `ConsumerSelfStore`
и профиль с grants. GET/DELETE `/v1/consumers/current` зависят только от этого
порта, не от `InboxService` или широкого repository. Общая политика заголовков
сначала отклоняет наличие Origin/Sec-Fetch-Site, затем требует единственный UTF-8
Authorization с регистрозависимым `Bearer `.

SQLite adapter использует существующие hash/lookup и транзакционные операции с
повторной проверкой активного Consumer; отзыв подтверждается после commit и отмены
подлежащих отмене заданий. Root DTO, ошибки и операции OpenAPI переиспользуются;
старые self handlers удалены. В этом срезе feed/actions/admin и совместимые
service/repository методы оставались в legacy. SQL, миграции, зависимости, wire и права не менялись.
Это не перенос всех моделей и не завершение R056 или R057.

## Срез R057-07: owner-управление Consumer

Domain владеет правилами `CreationId` (канонический lowercase UUIDv4) и точных
имён grants: уникальные непустые имена длиной 1–120 Unicode-символов без control,
без trim/casefold; пустой список допустим, лимит в 100 grants не введён.
Application определяет пять сценариев и узкий `ConsumerOwnerStore`, переиспользуя
типы Consumer profile/grant/registration. Создание до порта проверяет только ID;
в атомарном SQLite admission повтор сначала отклоняется, затем проверяются имя,
grants и inbox, создаётся ключ и фиксируется транзакция.

API сохраняет LocalAdmin authority, заголовки, 64 KiB limit, no-store и прежние
JSON/ошибки; фабрика owner routes использует узкий порт. Bootstrap подключает её,
старый service repository и тонкий re-export routes остаются совместимыми.
Infrastructure использует прежние SQL helpers и транзакционные правила замены,
отзыва и отмены ещё не начатой доставки. SQL, зависимости, URI, wire, auth и
права не менялись. В этом срезе feed/actions и другие модели не переносились;
это не завершение R056 или R057.

## Срез R057-08: Consumer inbox list/read

Domain проверяет целочисленные границы пагинации и положительный ID обращения.
Application владеет узким `ConsumerInboxStore`, сценариями list/явного read и
полными типизированными query projections без serde, runtime и root-зависимостей.
Root Infrastructure и API явно перемещают поля между прежними repository/wire DTO
и этими проекциями; общая API `PageQuery` доступна старому HTTP-пути через re-export.
Новая фабрика маршрутов требует только inbox-порт; старые list/read handlers удалены,
canonical и legacy aliases сохранены.

Ошибка извлечения Query предшествует auth; затем идут browser/header и ключ,
аутентификация в БД, семантическая проверка чисел и транзакционная перепроверка
identity/grants. GET не отмечает прочтение, доставку или закрытие и не выполняет
действие источника. Явное read требует текущий `canMarkRead`, сохраняет общее
идемпотентное состояние и атомарную очистку. В этом срезе actions/receipts и правила
публикации Question оставались в legacy; совместимые service/repository методы сохранены.
SQL, миграции, зависимости, wire, URI, auth и UI не менялись; это не завершение
R056 или R057 и не перенос всех моделей в Domain.

## Срез R057-09: Consumer actions/receipts

Domain владеет action draft/value/kind/state и базовой проверкой draft; root wire
делегирует borrowed-проверке без клонирования строк payload. Application владеет
auth-first admission/receipt и узким `ConsumerActionStore`; Infrastructure передаёт
данные в прежнюю SQL-транзакцию и явно преобразует все шесть состояний. API использует
тот же root wire DTO и узкий порт. Старый private HTTP-модуль удалён, core router
больше не требует широкий `ConsumerRepository`; legacy service/repository методы
остались для совместимых вызовов. Все выбранные Consumer HTTP-семейства теперь
используют узкие Application-порты, но это не перенос всего приложения или Producer.

Path/JSON extraction предшествует auth; затем идут точный ключ и DB auth, проверка
entry ID, базовая проверка POST draft и транзакционные grants/repeat/admission.
Точный повтор требует текущих read и action grants; изменённый payload даёт 409,
новое действие — 202 после commit outbox. Receipt GET требует авторизацию и доступ
на чтение, но не action grant; GET и admission не исполняют внешнюю мутацию.
Проверка сохранённого Question и правила его публикации остаются в legacy; на момент
R057-09 dispatch coordinator находился в root. SQL, зависимости, wire, URI, auth и
права не менялись; R056 и весь R057 не завершены.

## Срез R057-10: Application dispatch

Application теперь владеет типизированным dispatch job, портами хранения,
проверенных credentials и транспорта, а также recover/tick, fairness, claim и
результатами. Он зависит только от std и Domain, без root, Tokio и I/O. Domain
содержит общие пять необязательных ID `SourceReference` без новых правил проверки.
Bootstrap напрямую собирает Application coordinator; root runtime отвечает за
recover перед stop, watch, drain и секундный таймер. Прежний root facade сохраняет
совместимые вызовы, делегируя единственному алгоритму Application.

Infrastructure сохраняет HTTP guards, сериализацию payload, проверку credentials
и SQLite транзакции; borrowed payload не клонирует строки ради адаптации. Правила
публикации и проверки source и семантика сохранённого Question не переносились;
остальной Producer workflow в этом срезе оставался legacy. SQL, зависимости, wire,
auth и права не менялись. Это не завершение R056 или всего R057.

## Срез R057-11: Producer identity

Domain владеет отдельными `ProducerName` и `ProducerCredential`; общий с Consumer
private primitive разделяет только синтаксис, не ключи, principals, grants или права.
Application содержит `ProducerIdentityStore` и сценарии register/current/revoke;
API factory использует узкий порт и прежние aliases/DTO. Infrastructure сохраняет
Source lookup, hash и SQL, а также прежний перенесённый URL normalizer. Events,
reverse enrollment и owner Producer policies на тот момент оставались в legacy.

Регистрация: JSON extraction, затем Origin/Sec-Fetch-Site, имя и нормализация URL,
затем атомарное создание отдельной identity и одноразовая выдача токена; исходящий
HTTP и owner approval не требуются. Self GET/DELETE сохраняют отличную от Consumer
политику: Origin и первое UTF-8 Authorization с регистрозависимым `Bearer `.
После auth любого активного legacy Source права read/publish проверяются до поиска
регистрации. SQL, wire, URI, auth-политики и зависимости не менялись. Это не
перенос всего Producer, завершение R056/R057 или принятие человеком.

## Срез R057-12: Producer action connection

Domain владеет borrowed-проверкой 64 lowercase hex; чистый Application — единственным
сценарием авторизации, подготовки, enrollment/retry и disable через узкие порты и
существующий `SecretStore`. API сохраняет DTO и заголовки и владеет общей внешней
Tokio-блокировкой. Infrastructure содержит строгий callback parser, hash/reference и
делегирует прежним SQL-операциям; Bootstrap собирает новую API factory, legacy root
оставляет тонкую factory/re-export. Dispatch импортирует parser и grammar из новых
границ. Публикация Producer events, семантика Question и owner policies остаются в
legacy; SQL, connection metadata, wire, URI, auth, права и зависимости не менялись.

Auth, оба права и регистрация предшествуют обработке JSON rejection; здесь политика
единственного Bearer и двух browser indicators отличается от Producer self. Ключи
проверяются до блокировки; под ней повторно читается регистрация, проверяется callback
и binding до обращения к секрету. Protected get/set предшествует SQL activation;
совпадение не вызывает лишней записи, сохранённая opaque reference используется
повторно. Неизвестный результат записи и SQL orphan допускают точный retry без
молчаливой ротации, перезаписи или удаления секрета. Disable под той же блокировкой
отменяет только pending/unstarted, сохраняя начатые/unknown, чужую работу, историю,
ключи и grants; он не отмечает read и не вызывает callback. Границы source и
мутирующего dispatch не менялись.

Developer и независимый tester каждый выполнили 221 PASS/6 ignored; независимый fmt
CHECK прошёл. Disposable HTTP/SQLite проверки охватывали restart, concurrency,
ошибки секретов/SQL и сохранность после disable; адресная сверка неизвестного исхода
выполнила GET без повторного применения. Исторический inner Rust gate прошёл все
10 фаз, 500 PASS/16 ignored, но outer audit завершился ошибкой восстановления
environment. Коррекция и её отдельная проверка не превращают старую запись в PASS;
полный исправленный runner не повторялся. Детали и пределы — в
[ITR-169](../.agent-work/tasks/ainbox/ITR-169-clean-architecture.md).

## Проверки и ограничения

Compile-time зависимости и архитектурные тесты защищают часть границ. API и
Infrastructure находятся в одном root crate, поэтому компилятор сам по себе не
доказывает независимость API от Infrastructure: для этих границ нужны arch tests.
`arch-lint` анализирует синтаксис и не доказывает полное разрешение macro,
re-export или транзитивных зависимостей; статический аудит не доказывает SOLID,
GRASP или корректность runtime всех сценариев.

Независимая адресная проверка R057-01: 31 уникальный тест прошёл, 0 failed/ignored;
в том числе narrow HTTP и disposable real HTTP/SQLite/restart, изоляция ролей и
прав, пустые grants, hash, rollback и concurrency. Owned fmt, scoped strict Clippy
и сохранение внешней части Cargo.lock прошли. Новых product bugs не обнаружено.
Исторический gate R057-01 остановился на R054 (692 строки при budget 690 и
отдельно пять fmt-файлов). После доработки R054 без повышения budget developer
full gate прошёл: 370 workspace PASS, 15 opt-in ignored, fmt/strict Clippy/
architecture/quality/build PASS. Независимый tester сверил 178 inputs и candidate
hashes и переиспользовал gate, не запускал его заново:
`artifacts/rust-quality/99b85d7b45774c03be9cab2a3b203b41/receipt.json`.
Это не завершение или принятие всего R057; рабочая установка не обновлялась.

Для R057-03 developer и независимый tester отдельно проверили Windows credential
CRUD на собственном уникальном имени и очистку, а также loopback admin с ошибкой
порта: прежний 503 JSON без cookie и утечки grant/backend. Независимый прогон —
81 успешное выполнение тестов, возможны пересечения; один OS opt-in был пропущен
в обычном запуске и затем выполнен явно. Первый full gate завершился ошибкой E0053
в двух test fakes; после исправления свежий gate прошёл: 376 PASS, 0 failed,
16 ignored, все 10 фаз exit 0. Tester повторно gate не запускал, а сверил 184 входа
и immutable candidate: [receipt](../artifacts/rust-quality/2be1cb7481724529873491d97e969766/receipt.json).
Отчёты: [developer](../artifacts/architecture/R057-03/818984a2b93b45288524fa22cac5e0ca/REPORT.md),
[tester](../artifacts/architecture/R057-03/tester-6a71de939f7d4da3af0720dcd50f062b/REPORT.md).
Non-Windows, отдельный MSRV, принудительный отказ реального OS backend, свежий live UI,
production integration, установка и lifecycle не проверялись. Это не сертификат
SOLID/GRASP, завершение R057 или принятие человеком; R056 остаётся открытым.

Свидетельства: [отчёт разработчика](../artifacts/architecture/R057-01/sol-20261224-a/REPORT.md),
[независимая проверка](../artifacts/architecture/R057-01/tester-20261224-a/REPORT.md),
[запись итерации](../.agent-work/tasks/ainbox/ITR-169-clean-architecture.md).
