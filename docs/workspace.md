# Личный интерфейс AInbox

Разделы **Входящие** (`/#inbox`) и **Подключения** (`/#connections`) разделяют обращения и настройку каналов. Старый `/#telegram` открывает настройки Telegram. Настройки сворачиваются, а состояние канала остаётся на его карточке.

## Доступ и данные

Публичный shell не раскрывает обращения и секреты. Существующее локальное разрешение через `scripts/open-settings.ps1` теперь открывает **настройки и просмотр личных обращений всех inbox этого экземпляра** на 30 минут. Это разрешение владельца компьютера, не consumer key. Права, отдельная авторизация и Origin-защита consumer `/v1` API не меняются. Cookie остаётся HttpOnly, SameSite=Strict, Path=/admin; потребительские ключи в браузер не передаются.

Без разрешения кнопки **Настроить Telegram / Настроить VK** раскрывают инструкцию доступа и переводят фокус к ней, а не открывают форму, которая сразу исчезает при 401. После получения разрешения кнопки открывают обычные настройки. Разрешение по-прежнему выдаёт локальный helper, не сама веб-страница.

`GET /admin/inbox?limit=10&history=false&before=q%3A123`:

- та же LocalAdmin-проверка Host, Origin, Fetch Metadata и живой cookie, что у настроек;
- `limit` от 1 до 20; `before` — непрозрачный курсор из `nextBefore` предыдущей страницы;
- `{items: [{id,kind,status,source,title,message,sessionId,createdAtMillis}],nextBefore}`;
- `q:` — сохранённый native вопрос/permission, `n:` — notification/completion/text/choice;
- native вопросы идут первыми по убыванию ID, затем уведомления по убыванию ID; native дата отсутствует, её не выдумывают;
- без истории: активные native запросы без подтверждённого ответа и не superseded уведомления/незавершённые workflow; с историей — сохранённые записи независимо от закрытия;
- точный текст уведомлений не сокращается; native формы отображаются из сохранённого typed payload, не из transport-черновика;
- read-only: GET не отмечает прочтение, не закрывает запрос, не отправляет ответ, не возобновляет сессию и не выдаёт permission;
- Cache-Control: no-store. UI не сохраняет личные данные в browser storage. При явной блокировке данные скрываются немедленно, при внешнем отзыве/истечении — при следующем запросе/проверке доступа (период 30 сек в активном браузере; фоновые вкладки могут ограничивать таймеры).

Фильтр «Нужен ответ» и счётчики относятся только к загруженной части; «Загрузить ещё» работает и при фильтре. Сохранение ответа отдельно от его применения и от permission. Источник читается из сохранённой записи, а не угадывается по тексту.

## Ограничения среза

Это просмотр. Ответы, permissions и отметка прочтения из нового UI ещё не реализованы; использовать исходный интерфейс или уже подключённый Telegram. Источник OpenCode не признаётся доступным только по успешному health PostgreSQL. Показываются лишь уже сохранённые обращения, не гарантируется полнота не наблюдавшейся истории.

VK теперь имеет [настройки, одноразовую привязку личного получателя и test send](vk-settings.md). Автодоставка обращений/ответы пока НЕ включены. Нет фонового VK poller в AInbox, автоматического переключения TodoGraph и миграции старых VK-кнопок. Telegram остаётся независимым.

## Проверки

Все команды сборки/проверки — через `boy-scout/scripts/invoke-verify.ps1` с уникальным стабильным `-SessionId`. Запускать цепочку из каталога AInbox внутри защищённой команды.

- `cargo test --locked --test workspace_http --target-dir artifacts/workspace-target` — реальные HTTP/LocalAdmin, memory repository/secrets; нет PostgreSQL и мессенджеров.
- `npm.cmd --prefix web run build -- --output-path dist/workspace-verify` — staged UI, не заменяет runtime-файлы.
- `node scripts/check-workspace-ui.cjs '<installed-playwright-module>'` — видимый Chrome, start-maximized и viewport:null; изолированный HTTP fixture, включая узкое реальное окно, loading/ошибку/401, фильтр, курсор, историю, точный полный текст и блокировку. Артефакты: `artifacts/workspace-ui/browser`.

Тестовый PostgreSQL не используется без отдельного согласия. Сборка и fixtures сами по себе не доказывают SQL на рабочем экземпляре; runtime-проверку описывать отдельно без печати личных текстов.

Точный повтор из PowerShell (не меняет рабочие обращения, только изолированный fixture):

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command 'Push-Location ''C:/Example Projects/AInbox''; try { node scripts/check-workspace-ui.cjs ''C:/Example Tools/node_modules/playwright'' } finally { Pop-Location }'
```

Скрипт — `scripts/check-workspace-ui.cjs`. Проверка установленного процесса — `scripts/check-workspace-deployed.cjs` с теми же аргументами; выдаёт и затем отзывает только свой временный local grant, проверяет действительное чтение PostgreSQL и не нажимает business-действия. Артефакты этого прогона — `artifacts/workspace-ui/deployed/result.json`. Локальное обновление данной сессии и резервная копия — `artifacts/workspace-ui/runtime.json` (это не новый установщик/автостарт).
