# Ответы Consumer исходному Producer — предложение

Статус: **контракт согласован владельцем через question** для кода и изолированных
проверок; не разрешение на рабочую установку, выдачу прав, polling, вызовы модели
или Telegram. Completion/title и core admission/status/grants проверены
изолированно в ITR-121/122; callback enrollment проверен с injected Memory store
в ITR-123 (не рабочий Windows store). Dispatcher проверен с fake Producer HTTP
в ITR-124. Standalone plugin handler/ledger проверен на injected native fixtures
в ITR-125. ITR-129 соединяет newTask runtime и Telegram reply input: сквозной
fake Bot→core HTTP/SQLite→Node runtime→fake native и общий UI consent проверены;
рабочая установка позднее обновлена, но replies/polling остались OFF до отдельного
owner consent. В ITR134–136 официальный client2.2.7, questions publication и
answerQuestion callback подключены в исходном коде и проверены private native
root/child без модели/рабочего бота (Node220 PASS). Telegram questions UI/input
подключены в ITR137/138 на fixtures: durable draft/buttons/text/explicit submit,
root/child и cleanup, Rust309/Node220 PASS. Question-capable UI/adapter/r026
установлены локально в ITR141, journal v5/preservation/served UI/native active PASS,
без core/OpenCode restart. Отдельный UI consent на canAnswerQuestions проверен
visible Chrome на disposable Rust/SQLite. Затем в ITR146 владелец отдельно
разрешил и включил через owner UI replies/polling и canCreateTask/canAnswerQuestions
только 137 уже read-granted текущим inbox. Read/прочие права сохранены; settings GET
подтверждены. Без тестовых сообщений, model calls, restart и реального reply E2E.
Этот документ описывает полный выбранный контракт, не обещает
готовность незавершённых срезов.
Parent: R032/R030; решение ITR-120. Старые маршруты и ключи остаются совместимыми.

## Пользовательский результат

- Итог в Telegram: `✅ Выполнение завершено`, затем `💬 <название сессии>` и
  полный итоговый пользовательский текст. Это завершение выполнения, не сессии.
- Reply на любую часть такого сообщения — новое поручение строго в исходной
  сессии. Название служит отображению, не маршрутизации.
- Вопрос: `❓ <заголовок вопроса>` и название сессии, варианты кнопками,
  свободный ответ обычным текстом, множественный выбор с явным подтверждением.
  Адаптер последовательно собирает поля одной формы; человек не вводит JSON.
- Permissions — другое действие и в эти два контракта не входят.

## 1. Явный тип и отображение обращения

В существующий `active` Producer event добавляются optional поля:

- `completion: {}` — явный маркер успешного завершения выполнения;
- `sessionTitle: string` — снимок названия исходной сессии, 1–240 символов,
  без управляющих символов; применяется к completion и вопросам.

`completion` и `question` взаимоисключающие. Completion требует
`sourceRef.sessionId` и `sourceRef.messageId`; вопрос по-прежнему требует
`sourceRef.requestId`. Маркер не выводится из имени Producer, заголовка,
пунктуации или наличия messageId. Обычные и старые события остаются уведомлениями.
Новые поля — часть immutable content: повтор с изменёнными данными даёт409,
переименование сессии не переписывает прежний снимок. Сохранявшиеся ранее outbox
события не обогащаются задним числом, их IDs и payload сохраняются.

Consumer projection возвращает те же optional поля и
`availableActions: ["newTask" | "answerQuestion"]`. Список вычисляется по
типу, актуальности, текущим правам и наличию подключения обратного API.
Он не заменяет повторную проверку при отправке действия.

## 2. Отдельные права

Inbox grant расширяется двумя independent optional boolean полями,
отсутствие означает false:

- `canCreateTask` — новое поручение по completion;
- `canAnswerQuestions` — ответ на структурированный вопрос.

`canMarkRead` и read grants не дают этих прав. Миграция всех существующих
grants устанавливает false; саморегистрация по-прежнему с пустыми grants.
Защищённый общий UI управления Consumer показывает отдельные флажки.
Telegram setup предлагает отдельное согласие на ответы только для текущих
inbox, без автоматического расширения на будущие регистрации.
Это предложение не разрешает включить эти флажки в рабочей установке.

## 3. Consumer action API

`POST /v1/consumers/inbox/{entryId}/actions`, Consumer Bearer:

```json
{"operationId":"36-символьный UUIDv4","type":"newTask","text":"Поручение"}
```

или

```json
{"operationId":"36-символьный UUIDv4","type":"answerQuestion","answer":{"target":"test","checks":["smoke"]}}
```

В `answer` используются exact keys сохранённой question: text/singleChoice —
строка, multipleChoice — массив уникальных строк. Проверяются required,
options/allowCustom и отсутствие лишних полей. Текст сохраняется без trim;
пустой/пробельный newTask, NUL и суммарный текст свыше1MiB отклоняются.
HTTP body ограничен2MiB. Unknown DTO fields отклоняются.

Consumer не передаёт sessionId, sourceRef, Producer ID, callback URL или
credentials: AInbox получает их только из сохранённого обращения/подключения.

Новая операция:202 после фиксации действия и outbox одной транзакцией.
Повтор того же ID/entry/type/payload:200 с текущим receipt, без нового задания.
Тот же ID с другим payload:409. ID находится в namespace Consumer; действующий
доступ проверяется и при повторе. Ошибки:401 revoked/invalid token,403 нет
нужного action grant,404 entry вне read grants/не существует,409 inactive,
несовместимый тип или уже занятое действие;503 при невозможности сохранить.
Ошибки не выдают чужое обращение.

`GET /v1/consumers/inbox/{entryId}/actions/{operationId}` читает receipt
только собственной операции при сохранённом read-доступе. Для сверки ранее
принятой операции дополнительный action grant не требуется; повторно применить
действие после отзыва прав нельзя.

Receipt: `{operationId, state, reason?}`. Состояния:
`pending`, `dispatching`, `accepted`, `stale`, `rejected`, `unknown`.
`accepted` означает native admission нового поручения либо применение ответа
источником; это НЕ завершение нового выполнения агента.
При успешном ответе вопрос закрывается общим состоянием для всех Consumers.
При успешном newTask прежний completion становится inactive; история остаётся.
Пока исход операции неизвестен, конкурентное действие на то же обращение
не исполняется. Ответ из native UI проверяет и окончательно разрешает Producer.

## 4. Обратное подключение и credentials

Используется уже зарегистрированный Producer `apiBaseUrl`. Для первого среза
действия поддерживаются только для literal `http://127.0.0.1:<port>/`;
остальные Producer-регистрации продолжают работать без actions.
Не добавляются разрешение произвольных outbound адресов, DNS, redirects, proxy
или fallback на прямой native API из ядра/Telegram.

`PUT /v1/producers/current/action-connection`, Producer Bearer:
`{routeKey, token}`. `routeKey` — стабильный64-символьный lowercase hex scope
конкретного подключения; token — отдельный случайный256-битный секрет,
не Producer/Consumer key и не пароль OpenCode. Плагин создаёт и сохраняет его
в OS store ДО PUT; AInbox хранит обратимо необходимую копию в OS store,
а в SQLite только ссылку/проверочные метаданные. GET/UI/logs секрет не возвращают.
Одинаковый PUT безопасно повторяется; смена routeKey/секрета существующего
подключения требует отдельного explicit rotation flow, не неявного reload.
DELETE от того же Producer отключает callback; отзыв Producer тоже блокирует его.
После reload используется тот же connection/secret, без новой регистрации.

Адреса callback относительно этого base:

- `POST /ainbox/v1/connections/{routeKey}/actions`;
- `GET /ainbox/v1/connections/{routeKey}/actions/{dispatchId}`.

AInbox создаёт собственный глобально уникальный durable `dispatchId`; callback
получает `{dispatchId, externalId, sourceRef, action}` и отдельный Bearer token.
`action` содержит только type и text/answer из Consumer DTO, без operationId.
Shared listener маршрутизирует только к владельцу routeKey и проверяет его
credential; чужой scope, Host и browser Origin/Fetch Metadata отклоняются.
Одно исходное обращение/действие не может быть исполнено другим location handler.

Producer до native-вызова фиксирует dispatchId/payload и повторно проверяет
source ownership, exact session/message/question, location и актуальность.
Повтор ID с другим payload даёт409; одинаковый возвращает сохранённый результат.
Принятый native prompt не выдаётся за ответ модели. Адресацию и отсутствие
повторного применения проверяем fixtures, не настоящими model calls.

Отдельно согласованный response wire POST/GET:
`{dispatchId, state}`, где state — pending/dispatching/accepted/stale/rejected/unknown.
Ответ200/202 должен соответствовать exact dispatchId; unknown/лишние поля или
неожиданный HTTP ответ не подтверждают применение. В AInbox не копируется сырой
текст ошибок Producer: причины — собственные безопасные коды.

Сеть не даёт exactly-once: потеря ответа после native-вызова или падение между
вызовом и записью receipt означает `unknown`, не автоматическое применение снова.
Сверка GET того же dispatchId безопасна. Уточнение владельца для первого worker:
после начатого POST автоматических POST-повторов нет вообще, только GET того же
результата;404 GET не означает `notStarted` и не разрешает исполнение снова.
После restart `dispatching` без подтверждённого
receipt становится unknown. Отзыв прав отменяет ещё не начатый dispatch;
уже начатый внешний вызов нельзя объявлять отменённым задним числом.
Постоянные retries/retention этим первым срезом не выбираются.

## 5. Telegram transport

Единственный существующий coordinator владеет также polling ответов;
параллельный getUpdates worker не добавляется. Рабочее владение polling
и его включение отдельно согласовываются, чужой webhook не удаляется.

Incoming message/callback принимается только от подтверждённых private
userId/chatId; reply mapping берётся из собственного durable журнала
`bot/chat/message → entry`, не из текста Telegram. Все части длинного итога
связаны с одним entry. Незнакомые/старые сообщения и посторонние пользователи
не вызывают AInbox action. Telegram update/завершённый draft получает стабильный
operationId до HTTP-запроса, offset продвигается после durable сохранения.
Повтор update не создаёт второе поручение. Callback data — короткий непрозрачный
идентификатор draft/field/option, не JSON, source ID или секрет.

Подтверждённое закрытие/ответ извне блокирует draft/buttons и запускает прежний
cleanup; связь не считается закрытием. `unknown` показывается явно и не
обходится новым ID. При невозможности удалить — снять кнопки/показать статус.

## Границы следующих итераций

1. Completion marker/session title: storage/projection, producer и Telegram presentation.
2. Actions/grants: core HTTP/SQLite durable admission, fixture callback.
3. Producer callback enrollment/dispatch и native newTask adapter с тестовыми вызовами.
4. Telegram reply mapping/polling на локальных Bot API fixtures.
5. Вопросы: отдельно проверить binding HTTP к исходному OpenCode2.2.7 и его
   авторизацию, затем подключить publication bridge и answerQuestion handler.
   Отсутствующий plugin forms API не подменять внутренней БД/логами.
6. Native Windows autostart, README, итоговая проверка, затем отдельное согласие
   на установку/рабочие grants/polling и push конкретных коммитов.

Текущие зависимости уже покрывают HTTP, JSON, SQLite и OS secrets. Новая
библиотека на этапе предложения не нужна; dependency changes отдельно.
