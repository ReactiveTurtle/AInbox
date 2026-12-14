# Пассивное наблюдение и окружения OpenCode

Статус: исправление прошло обычные тесты, Clippy и native regression на OpenCode
2.2.7. Локальный AInbox обновлён 2026-12-03: installed SHA256 совпал с проверенным,
один serve/listener, health200; OpenCode PID не менялся. Подробные evidence и
ограничения — `.agent-work/tasks/idle-location-reload/ITR-002-avoid-passive-permission-location-boot.md`.

## Причина

На OpenCode 2.2.7 GET `/api/session/{id}/permission` поднимает location services,
даже если permission requests нет. Metadata GET и forms GET этого не делают.
Фоновая сверка всех неархивированных сессий поэтому регулярно возвращает уже
выгруженные старые каталоги в loaded locations, включая watchers и MCP.

В native permission service pending requests находятся в памяти location. Её
shutdown отклоняет ожидающие requests и очищает pending. Неактивная сессия при
**загруженной** location при этом может иметь настоящий ожидающий permission.
Поэтому нельзя заменять проверку location фильтром session.active/возрастом.

Владелец изменения — OpenCode adapter AInbox, не TodoGraph Inbox. Ни metadata
исторических сессий, ни их архивность, ни разрешения пользователя не переписываются.

## Граница исправления

Пассивная `passive_interactions` проверяет native `/api/debug/location` перед чтением
permissions. Для выгруженного окружения permission GET не вызывается, forms
по-прежнему читаются. Ошибка/отказ/невалидный ответ каталога не означает пустой
результат: сохранённые запросы не должны закрываться по неуспешной сверке.

Явный CLI `pending` и адресные consumer-native permission операции сохраняют
прежний контракт. Новых endpoint/прав/таблиц, второго poller или native DB access нет.

Loaded snapshot и последующий GET не атомарны с eviction внутри OpenCode. Это
устраняет систематический опрос уже выгруженных окружений, но не гарантирует
отсутствие повторной загрузки при любой конкурентной lifecycle-гонке. Для строгой
гарантии нужен отдельный read-without-boot контракт владельца OpenCode; самовольная
замена общего сервера не является частью этого исправления.

## Проверки

Из корня `<local-verification-workspace>`:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-idle-location.ps1'' -Native -TargetDirectory ''C:/Example Work/ainbox-verify-target'''
```

Отдельный Cargo output не перезаписывает работающий debug exe. Обычные HTTP
fixtures не используют Telegram или БД. Opt-in native regression создаёт только
собственную архивированную session в новом пустом Temp/opencode каталоге, не
посылает prompt, не вызывает модель, не отправляет ответы/permissions. Загружает/
выгружает только своё окружение и удаляет только свои ресурсы. Общий server PID
должен остаться прежним. JSON evidence остаётся в `artifacts/idle-location-reload/`.

Live PostgreSQL/Telegram проверки остаются opt-in и требуют отдельного согласия.
