# Адресные native read-only permissions

Потребитель использует HTTP API, не БД или LocalAdmin. Маршруты доступны только явно настроенному `AINBOX_NATIVE_PERMISSION_CONSUMER` с read-publish ключом inbox `personal`. Требуются настроенный OpenCode V2, его аутентификация и проверенная адресация конкретной native session. Происхождение чата (TodoGraph, ручной или иной агентский) не ограничивает показ разрешений: `metadata.ainbox.createdBy` применяется к completion, не к permissions. Метаданные сессии не меняются. Вопросы и обычный текст не являются разрешениями.

- `GET /v1/native/sessions/{session}/permissions` сверяет ровно указанную сессию с native pending и возвращает сохранённые `read`, `glob`, `grep`, `external_directory` requests. GET не отвечает и не означает доставки/прочтения.
- API остаётся адресным и read-only по видам действий: это не выдача всех сессий или разрешение на shell/write. Неизвестная/недоступная сессия или чужой sessionID в pending не превращаются в успешный пустой список и не закрывают сохранённые запросы. Проектные границы UI-потребитель проверяет до обращения к этому API.
- `POST /v1/native/sessions/{session}/permissions/{id}/reply` принимает `{ "decision": "once" }` либо `reject`. `always` запрещён. ID — адресная запись AInbox из списка, native request ID не подменяется клиентом.
- В OpenCode V2 `reject` отклоняет также **все остальные pending permissions этой native-сессии** и может прервать её текущий шаг. Клиент обязан показать последствия до отказа, не обещать продолжение того же шага и не запускать новый prompt автоматически. Список сохраняет terminal receipt с `decision=reject`, `state=sent` для восстановления host-состояния после исчезновения native pending; это не новый запрос и не кнопка повторного ответа.
- После неизвестного исхода человек может явно выбрать `reconcile`: только прежнее сохранённое решение, тот же native request и свежая проверка pending. Автоматического повтора нет; противоположное решение не заменяет исходное. `canReconcile` показывает доступность этого действия, `parameters` сохраняет исходные параметры поиска как данные.

API и Telegram используют одну PostgreSQL запись и общий dispatch claim. `sent` означает подтверждение native HTTP, не доказательство успешного чтения инструментом или прочтения человеком. `unknown`/прерванная отправка не выдаются за успех. Native OpenCode владеет итоговой проверкой pending ID и исполнением; API не создаёт/продолжает сессию, не открывает shell или запись. Host TodoGraph дополнительно проверяет актуальность собственного workflow перед передачей решения.

## Проверка

Из `<local-verification-workspace>`, под общей блокировкой:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-native-permissions.ps1'' -Postgres'
```

`-Postgres` требует отдельного согласия на `ainbox_test`: HTTP/native fixtures, авторизация, once/reject/stale, Telegram claim, restart/unknown, явная сверка, неизменность исходного решения. Без флага ignored PostgreSQL тест не доказывает persistence.

Живая проверка дополнительно требует **явного согласия на одну модельную сессию** и возможные Telegram permissions общего OpenCode:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-native-permissions.ps1'' -Postgres -Native -SharedOpenCode -TodoGraphDirectory ''C:/Example Tools/boy-scout'''
```

Она создаёт отдельный HTTP router AInbox/test consumer в `ainbox_test`, не второго Telegram poller; модель/variant не меняются. TodoGraph создаёт/удаляет только свою native session и проверяет два своих файла: до once нет marker, reject не раскрывает второй. Не запускать повторно без проверки прежнего исхода и границ согласия. Без `-SharedOpenCode` выбран отдельный private process; автоматического fallback и переноса авторизации нет.
