# Очистка проверочных сборок

Пользователь выбрал очистку **после каждой проверки**, включая неуспешную.
Это экономит SSD за счёт повторной сборки зависимостей при следующем запуске.
Новых зависимостей, scheduled task и изменения работающего сервиса нет.

До успешной проверки и адресной разовой очистки `scripts/build-cache-policy.json`
сохраняет `enabled:false`: уже ожидающие сессии не исполняют непроверенное удаление.
После проверки `clean-build-caches.ps1 -Apply` выполняет разовую очистку и атомарно
включает согласованную политику. `enabled:false` отключает будущие finally-cleanups без отмены
обычных проверок. Временный статус не выдаётся за работающую автоочистку.
Если разовая очистка уже завершилась, но включение было прервано, используйте
`clean-build-caches.ps1 -ActivateOnly` под тем же verify wrapper: этот шаг меняет
только политику, не повторяет cargo clean. Атомарная замена использует временный
same-directory backup, который удаляется после подтверждения нового JSON.

## Границы

Автоматическая очистка включена в `finally` восьми существующих сценариев:

| Кэш в artifacts | Сценарии |
| --- | --- |
| choices-target | verify-choices, verify-screenshot-attachments, verify-sqlite-foundation, verify-text-workflow, check-telegram-cleanup |
| native-permission-target | verify-native-permissions, verify-external-permissions |
| workspace-target | verify-vk-settings |

Очищается только Cargo dev/debug profile этих трёх явно разрешённых каталогов.
Основной `target` работающего сервиса, другие `artifacts`, внешние prepared targets,
receipts и результаты вне debug profile не удаляются. Custom `-TargetDirectory`
других сценариев не подключается автоматически: там могут находиться необходимые
следующему этапу публикации материалы. Это не глобальный сборщик мусора Rust.

`debug/ainbox.exe` и `ainbox.pdb` временно сохраняются вне очищаемого profile,
проверяются SHA256 и возвращаются по прежним путям. Это оставляет готовый кандидат
для публикации и не ломает существующие receipts. Исходники, основной executable
сервиса и пользовательские данные не копируются и не меняются.

## Безопасность и ошибки

- Все операции, включая ручную очистку, выполняются через существующий общий
  `boy-scout/scripts/invoke-verify.ps1` с уникальным SessionId.
  Этот dev-lock нужен для координации с остальными сессиями; runtime AInbox
  не зависит от TodoGraph и не выполняет очистку сборок.
- Проверяются exact allowlist, Cargo CACHEDIR.TAG, отсутствие reparse points,
  неизвестных top-level profile entries и файлов БД/WAL/SHM внутри profile.
- Активный executable из выбранного cache, открытые Cargo lock handles или любой
  обнаруженный cargo/rustc/rustdoc процесс откладывают очистку. Проверки процессов
  повторяются непосредственно перед cargo clean. Не останавливать их ради очистки.
- Используется встроенный `cargo clean --frozen --target-dir ... --profile dev`;
  build.build-dir также принудительно ограничен выбранным cache. Cargo clean
  без -p сам не получает build lock, поэтому внешняя координация обязательна.
  Не запускайте конкурентные сборки в обход wrapper: это не sandbox против
  неподчиняющегося внешнего writer.
- Cleanup не превращает неуспешную проверку в успешную. При блокировке/ошибке
  выводится причина и команда повторного запуска, исходный exit code сохраняется.
- При неудаче удаления/восстановления резервная копия candidate остаётся в
  `artifacts/build-cache-maintenance/<UUID>`. Не чистить этот каталог как кэш;
  сравнить hashes и завершить восстановление адресно. Автоматического скрытого
  overwrite изменившегося executable нет.

## Ручной запуск и повтор

Из корня boy-scout, по умолчанию preview:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/clean-build-caches.ps1'''
```

Для согласованного удаления трёх кэшей **и включения post-check cleanup** — тот же вызов с `-Apply` после имени
`clean-build-caches.ps1`. Для адресного повтора внутри защищённой команды:
dot-source `scripts/ainbox-build-cache.ps1`, затем
`Clear-AInboxBuildCache -Name choices-target` (либо другой ID из таблицы).

Проверка реализации:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command '& ''C:/Example Projects/AInbox/scripts/verify-build-cache-cleanup.ps1'''
```

Она создаёт маленький disposable Cargo-проект без внешних dependencies, проверяет
реальный cargo clean, запуск сохранённого exe, hashes/receipts, отказ для runtime
target/неизвестного файла/junction/активного процесса/lock, а также реальные finally
hooks успешной и неуспешной проверки. Сервис, БД и внешние провайдеры не используются.
