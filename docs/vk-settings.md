# VK в AInbox: подключение и личный получатель

## Что доступно

**Подключения → VK → Настроить VK** (`/#vk`) позволяет проверить и сохранить ключ сообщества, привязать личного получателя и явно отправить ему фиксированное тестовое сообщение. Нужен обычный local owner grant `scripts/open-settings.ps1`; поля не открываются публичному shell. Токен не нужен агенту в чате.

**Автодоставка обращений и ответы VK ещё не включены.** Нет фонового VK poller в AInbox. Канал TodoGraph, его старые кнопки/ID сообщений/черновики пока не мигрированы. Для этого первого среза использовать отдельное сообщество, а не действующее сообщество TodoGraph. Не выдавать подтверждение получателя или успешный тест за готовую доставку Inbox.

## Подключение

1. В VK включить сообщения сообщества, **Bots Long Poll**, версию **5.199** и событие **message_new**. Выпустить **ключ сообщества** с правом **messages**, не ключ личного аккаунта.
2. Ввести положительный numeric community ID (без `club` и минуса) и ключ. AInbox read-only проверяет `groups.getTokenPermissions`, `groups.getById`, `groups.getLongPollSettings`, `groups.getLongPollServer`; сам настройки VK не меняет и события на этом шаге не читает.
3. Перед привязкой остановить все другие polling-потребители выбранного сообщества и явно подтвердить это checkbox. AInbox не умеет безопасно определить их отсутствие и не выключает TodoGraph автоматически.
4. Получить одноразовую `/start …` команду и вручную отправить её сообществу в **личный диалог**. Код действует 5 минут и показывается один раз. В БД хранится только hash. Новый код сбрасывает старую привязку/кандидата. После reload неполученный код нужно выпустить заново.
5. Нажать **Проверить код в VK**. Только это действие выполняет Bots Long Poll с ожиданием до 10 секунд. Неподходящие входящие сообщения игнорируются, а cursor продвигается; это не миграция старых ответов. Код принимается только от прямого свежего входящего `message_new` правильного group, с `from_id == peer_id` положительного личного пользователя, без reply/forward/outgoing. Первое верное подтверждение потребляет код, следующий отправитель не заменит кандидата.
6. Сверить user/peer IDs и отдельно нажать **Подтвердить получателя VK**. До этого любые test sends запрещены. Отображаемые IDs взяты из VK, имя пользователя не угадывается.
7. **Отправить тестовое сообщение VK** отправляет только фиксированный текст в подтверждённый peer. Положительный messageId означает приём VK, не прочтение. При ошибке/потере ответа UI просит проверить чат; нет автоматического повтора. Ещё один тест — отдельная отправка с отдельным random_id, только после дополнительного подтверждения при неизвестном прошлом исходе. Arbitrary replay/долговечная exactly-once доставка тестов не обещаются.

Замена ключа сбрасывает pairing/recipient только после успешной проверки и фиксации нового состояния. Неверный ключ не заменяет рабочее подключение. Удаление подключения убирает VK-состояние и credential AInbox, но не отзывает ключ в VK и не меняет Telegram. В этом settings-only срезе нет delivery jobs, удерживающих старый ключ; при добавлении доставки нужно отдельно обеспечить drain/retention token references до их удаления.

## Хранение и ошибки

`ainbox.vk_settings` — отдельная PostgreSQL строка generation/payload. Открытого токена там нет: только reference на Windows Credential Manager. Generation CAS запрещает молчаливую перезапись изменённого состояния. LocalAdmin/revision проверяются на всех изменениях; уже начатый внешний запрос нельзя отозвать задним числом.

Long Poll key и server URL не сохраняются в UI/БД/логах. Разрешён HTTPS default port на поддоменах `.vk.com`/`.vk.ru`, без credentials/query/fragment и redirects. Loopback-внедрение возможно только явным конструктором в tests, не env-переключателем deployed CLI. `reqwest` использует имеющийся native TLS, form/query features и `retry::never`; версии зависимостей не обновлялись.

Ошибки содержат только фиксированное объяснение, имя вызванного метода, фактический numeric VK code/HTTP при наличии. Raw error_msg/request_params и reqwest errors наружу не выходят. Локальная проверка настройки не выдумывает numeric VK code. Long Poll failed=1 обновляет cursor (при необходимости повторить неподтверждённую команду), failed=2 запрашивает новый key при следующей ручной проверке; failed=3 отменяет текущий pairing и требует нового кода. Это не replay потерянной истории.

## LocalAdmin HTTP API

Все ответы — `Cache-Control: no-store`. JSON mutations требуют точные Host/Origin, X-AInbox-Admin:1 и живую cookie; это не consumer bearer API и не способ для агента обойти `/v1`-права.

- `GET /admin/vk` → `{revision,group:{id,name}|null,recipient:{userId,peerId}|null,pairing:{id,expiresAt,candidate}|null}`.
- `PUT /admin/vk` ← `{groupId,token,expectedRevision}` → тот же view. Изначально expectedRevision=null; после этого — ранее полученная revision.
- `POST /admin/vk/pairing` ← `{revision,pollingOwnershipConfirmed:true}` → `{settings,command}`. Это явное разрешение на последующие ручные pairing polls, не на фоновую доставку.
- `POST /admin/vk/pairing/check` ← `{revision}` → view с кандидатом, если доказательство получено.
- `POST /admin/vk/pairing/confirm` ← `{revision,pairingId,userId,peerId}` → view. Повтор точного confirmation идемпотентен; чужой/stale/expired кандидат отвергается.
- `POST /admin/vk/test` ← `{revision}` → `{sent:true,messageId}` при подтверждённом приёме. Это VK message ID теста, не conversation_message_id workflow-запроса и не адрес ответа.
- `POST /admin/vk/disconnect` ← `{revision}` → пустой view.

Секретов, hash pairing, token_ref, cursor и Long Poll key в view нет. При 401 заблокировать/очистить интерфейс; при 409 перечитать статус и не повторять mutation вслепую. Недоступность AInbox/VK не разрешает локальный fallback/poller в TodoGraph.

## Повтор проверок

Из любой папки PowerShell, все проверки под общей блокировкой:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File ''C:/Example Projects/AInbox/scripts/verify-vk-settings.ps1'' -PlaywrightModule ''C:/Example Tools/node_modules/playwright'''
```

`scripts/verify-vk-settings.ps1` запускает fmt/clippy/tests, Angular format/build в staged directory (не перезаписывает runtime UI), затем `tests/vk_settings_http.rs` с видимым maximized Google Chrome/viewport:null и регрессию рабочего пространства. Браузерный сценарий: `scripts/check-vk-ui.cjs`; вызывается тестовым Rust host, не отдельной командой против рабочего сервиса. Artifacts: `artifacts/vk-settings/browser/`.

Тест использует настоящий Rust HTTP/LocalAdmin/settings pipeline, но memory repository/secrets и локальный VK HTTP fixture, без PostgreSQL и настоящих VK/OpenCode запросов. Проверяет безопасные ошибки всех фаз, предыдущее подключение при ошибке, CAS cleanup credential, proof guards/код/подтверждение, failed=1/2/3, истечение, целевого test peer, disconnect и сохранность Telegram sentinel. Serialization/reload не выдаются за реальный PostgreSQL restart. Opt-in тестовая БД и реальное подключение VK требуют отдельного согласия/ввода ключа непосредственно пользователем.

Локальная публикация этого среза проверена отдельно: `http://127.0.0.1:5218/#vk`, `/health` ok и защищённый `/admin/vk` прочитан из настоящего PostgreSQL после startup migration, установленная форма открыта в Chrome. Сообщество остаётся неподключённым. Manifest/backup — `artifacts/vk-settings/runtime.json`; read-only deployed evidence — `artifacts/workspace-ui/deployed/result.json`. Это не проверка реального VK или сохранения пользовательского ключа. Перезапуск приложения сбрасывает browser grants, нужно новое обычное локальное разрешение.
