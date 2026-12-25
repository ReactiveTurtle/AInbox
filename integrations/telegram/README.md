# Telegram — внешний Consumer AInbox

Отдельный Rust integration package `ainbox-telegram`; runtime не зависит от
библиотеки AInbox и не читает её SQLite. Root `ainbox` использует его только как
dev-dependency для HTTP/SQLite сквозных fixtures. Workspace default-member остаётся
core, обычный `cargo build --locked` не устанавливает/не включает Telegram.

## Подготовленный R054: прочтение и очистка — не установлен

Адаптер читает `readAtMillis` из полного существующего API history snapshot, не
из core DB. Journal v9 добавляет nullable timestamp после project context v8.
Подтверждённое прочтение запускает eligible cleanup в том же tick: неотправленные
части отменяются, известные карточки удаляются. При запрете удаления снимаются
кнопки и показывается «Прочитано… это не ответ агенту», не статус устаревания.
Состояние cleanup переживает restart/outage; отсутствие записи или ошибка связи не
доказывают закрытия источника. Submitted/unknown действие reconciled без повторного
native ответа. Мгновенное удаление в Telegram не гарантируется. Проверка —
`artifacts/explicit-read/tester-20261225-a/REPORT.md`; реальный бот не использовался.
Рабочий пакет v7 не заменён.

## Историческое добавление R053: контекст проекта v8

Optional Consumer `projectContext{title,iconText?}` показывается текстом в первом
сообщении вопроса и typed-шаге: например, `📁 AInbox`. Контекст приходит от Producer
через общий API; адаптер не читает core DB и не ищет последний проект/OpenCode.
Картинки/URL не скачиваются, parse_mode не включается, IDs/права ответа прежние.
Journalv8 добавляет nullable project_context к черновикам (сохраняется в v9); legacy content identity
и отсутствие контекста сохраняются без повторной доставки. Shared display context
используется начальным сообщением, формой и временными пояснениями. Полный прогон PASS;
описанный ниже установленный v7 не заменён. Контракт/команда проверки:
[R053](../../docs/question-publication-proposal.md).

## Экспериментальный hub/device transport — не выбранный вариант R046

Реализован и изолированно проверен отдельный hub/device transport в том же executable:
[контракт, CLI и ограничения](../../docs/telegram-multi-device-proposal.md).
Последующее уточнение владельца требует прямого получения Telegram на каждом ПК,
без общего узла. Поэтому этот эксперимент не соответствует R046 и не предназначен
для его рабочего включения. Пакет не установлен; не выдавать PASS его tests за
выполнение уточнённого сценария.
Один бот и один подтверждённый Telegram-пользователь; у каждого ПК свои core DB,
Consumer grants, delivery/action journal и очередь ответов. Hub не получает
Consumer/native credentials, не синхронизирует AInbox и не выбирает последний ПК.
Связь messageId→deviceId сохраняется; подпись ПК добавляется только для человека.

Режим включается явно, single-device не требует hub. Новый device key хранится в
OS-store; Bot token остаётся на hub. Public exposure — только отдельно настроенный
HTTPS front к loopback listener. Первый CLI host — Windows. Рабочий direct профиль
с отправленными карточками не переключается автоматически; установка, перенос
mappings/cursors и единоличное владение polling согласовываются отдельно.

Изолированный runtime двух core/SQLite и native fixtures прошёл финальный полный
прогон:12multiDevice/11questionFlow, fmt/Clippy/workspace/build/CLI PASS, включая
boundary/server-lifecycle checks. Receipt fa88ace66592403dae9bab68acfb62cf,
exe91A04D97… сохранён, cache8.3GiB очищен. Рабочую установку direct v7 этим
срезом не меняли, это не live
multi-device deployment. Guarded verifier: `scripts/verify-telegram-multi-device.ps1`.

## Вопросы — 23.12.2026

**Актуальное поведение с 24.12.2026 (журнал v7):** после успешного ответа
отдельное постоянное подтверждение бота не отправляется. Распознанные текстовые
ответы подтверждённого пользователя удаляются после обработки; посторонние сообщения
не затрагиваются. Перед первым POST ответа адаптер заново читает точное обращение,
а Producer проверяет исходный native request перед применением. Устаревший ответ
не применяется; карточка очищается, пояснение ставится на удаление через5секунд.
Сбой связи не означает устаревание и не разрешает повторное применение действия.

Состояние очистки сохраняется и переживает restart. Сеть и ограничения Bot API
могут задержать удаление; постоянный запрет отмечается `blocked`, не превращается
в фиктивный успех и не останавливает все ответы. Сообщения пользователя не
редактируются в bot fallback. История AInbox/OpenCode сохраняется. При переходе
v6→v7 удаляются известные прежние подтверждения бота; старые пользовательские
ответы без сохранённых message IDs найти автоматически нельзя.

Временный JSON5xx `getMe` теперь даёт retryable unavailable, не ложный bad-token
stop. Настоящие401/403 и чужая bot identity по-прежнему не разрешают обработку.
Проверка: `scripts/verify-telegram-identity.ps1 -FormatOwned` только под общей
invoke-verify блокировкой;3identity/11questionFlow, fmt/Clippy/workspace/build PASS,
включая реальный5секундный timer/restart на disposable fixtures.
Рабочий пакет установлен отдельно по разрешению владельца: exe C29FF43C…,
journalv7, core/native/plugin/autostart не менялись. Ниже — история прежних срезов.

Typed question теперь доставляется полным текстом, не как completion. При отдельном
question grant и включённом replies/polling consent новый вопрос получает пошаговую
карточку: single/multiple choice, свой вариант обычным Reply, optional skip/back и
явное «Отправить». Большие описания не обрезаются, варианты идут страницами по10.
Reply адресуется текущей карточке, не «последнему вопросу»; callback содержит короткий
непрозрачный token/revision/option index, не source ID, ключ поля или JSON.

Журнал v5 сохраняет черновик, stable operation и начатую передачу. Unknown не
повторяется POST; только GET того же результата. Подтверждённое inactive отменяет
не начатое, очищает known message IDs; при запрете удаления снимаются кнопки.
Read-only grant даёт текст, не возможность ответа; права и просмотр не означают
общую отметку прочтения. Старые учтённые сообщения после выдачи прав не переотправляются.

309 Rust/220 Node/Clippy/build и сквозные fake Bot→real core/Node→fake native tests
прошли. Native OpenCode2.2.7 forms/callback отдельно проверены без модели. Реальный
бот/model E2E не выполнялся. **Question-capable пакет установлен локально** вместе
с UI и OpenCode r026; journal v5 и сохранность прежних данных проверены. Core и
OpenCode не перезапускались. После отдельного согласия владельца рабочие replies/
polling включены через owner UI; canCreateTask/canAnswerQuestions выданы только 137
текущим уже read-granted inbox, без новых прав чтения или process restart.
Сохранённые настройки подтверждены; настоящий Telegram/native E2E не выполнялся.
В setup UI добавлено
отдельное явное согласие canAnswerQuestions для текущих read-granted inbox, без
изменения task/read прав, polling и будущих источников; visible Chrome PASS.
Прежнее согласие на ответы итогам это право не включает.

Повтор кода/fixtures — `scripts/verify-consumer-actions.ps1 -MinimumReply -CallbackBinding -GlobalCompletion`
из корня только под общей invoke-verify блокировкой с новым SessionId.
Ниже — исторические срезы; их старые статусы не описывают рабочую установку.

## Native Windows entry — подготовлен, не установлен

`ainbox-telegram-background.exe --state-dir <absolute-directory> serve` использует
тот же managed host и single-owner lock, что console `ainbox-telegram serve`, но
с Windows GUI subsystem: без console/shell/PowerShell child. Профиль должен уже
существовать; entry не создаёт credentials, не выдаёт grants, не включает polling
и не управляет реестром. Обычный CLI остаётся default-run.

20 узких package/host/native tests, Clippy и build прошли; реальный disposable
native процесс проверил protected control HTTP, restart, duplicate-owner refusal
и сохранность своего состояния. Реальные Bot/model/рабочие Startup не затронуты.
Windows logoff/logon не выполнялись. У background entry нет console Ctrl+C;
завершение процесса сохраняет прежнюю обработку uncertain sends как unknown,
а не обещает graceful drain при выходе Windows.

Владелец выбрал **оставить подготовленным**. Нового exe в рабочей установке и Run
записи нет; рабочий console adapter продолжает прежний запуск. Для будущей установки
нужно отдельное согласие, готовый пакет сам её не выполняет. Повтор узкой проверки:
`scripts/verify-native-background.ps1` под общей invoke-verify блокировкой с новым
SessionId (свой временный OS credential, без реального Telegram).

## Текущий срез ITR-073

Реализован и изолированно проверен delivery engine: собственные Consumer bearer и Bot token в памяти,
общий `GET /v1/consumers/current`/`inbox` через literal-loopback HTTP; фиксированный
`api.telegram.org` для production Bot API, loopback injection только для fixtures.
Proxy/redirect/автоматические HTTP retries выключены; transport diagnostics не
выводят URLs/credentials/body. Нет Producer/native/admin credentials и mark-read.

Собственный файл `telegram-consumer.sqlite3`, отдельные application ID/version и
identity binding, WAL/FULL, один владелец через OS file lock. Foreign database,
изменение origin/Consumer/bot/recipient и второй владелец не сбрасывают состояние.
До `enable` доставка OFF. Повтор ON не меняет cutoff, pause отменяет не начатые
части. Replay/reopen не повторяют подтверждённые части. `sending` после restart
становится `unknown`, не pending; unknown/rejected не повторяются автоматически
и блокируют продолжение частей того же обращения.

Каждый tick повторно читает всю разрешённую историю `includeInactive=true` от0;
`nextAfter` — только пагинация прохода, не change cursor. Перед каждой частью
перечитывается страница с after=id-1 и проверяется точный ID/active. Отсутствие,
403 или outage не объявляют obsolete. Confirmed inactive отменяет pending и
очищает известные messageIds, включая receipt отправки, начатой до inactive.
При запрете delete — явный статус и пустая keyboard; неудача остаётся retryable.

Title/source/session attribution + полный точный message передаются plain text,
без parse_mode/link previews/подсказки ответить. Части≤4000UTF-16 units, без потери
текста. Questions/requestId entries пропускаются, не превращаются в completion.
Для выбранных completion-only Producers это информационные итоги; тип не
угадывается по словам в тексте или имени источника.

ITR-074 добавляет проверенный standalone executable и локальный setup.
Саморегистрация хранит attempted marker до POST,
Consumer key и bot token — в отдельном Windows Credential Manager namespace
`AInbox Telegram Consumer`. Не поддерживается plaintext/env fallback. Metadata и
hash/TTL pairing — в отдельном `telegram-setup.sqlite3` того же owned state-dir.
Он не заменяет journal `telegram-consumer.sqlite3` и не читает core DB.

## Локальные команды ITR-074

Все команды требуют `--state-dir <absolute-owned-directory>`. Только `init <core-origin>`
создаёт профиль; просмотр статуса не создаёт профиль, не читает keyring и не делает
внешних запросов. Origin — literal-loopback HTTP, pinned на весь профиль.

| Команда | Действие |
|---|---|
| `init <http://127.0.0.1:port/>` | Новый локальный профиль, без регистрации/бота |
| `status` | Локальные metadata/pairing и delivery counters/deadlines; registered не означает grants/online |
| `bot --token-stdin` | Проверка getMe/webhook и сохранение token из redirected stdin |
| `register` | Явный POST Consumer только для нового marker; initial grants пусты |
| `pair --polling-ownership-confirmed` | Выдать одноразовый `/start` code с TTL5мин; ещё без getUpdates |
| `poll-pair` | Один getUpdates long poll только для действующего challenge, после webhook check |
| `confirm <pairing-id> <user> <chat>` | Подтвердить показанного private candidate, не произвольный ID |
| `enable` / `pause` | Явное включение только новых уведомлений / отмена pending |
| `run-once` | Один явный discovery/delivery/cleanup tick |
| `run` | Явно запущенный непрерывный worker; Ctrl+C завершает текущий I/O и сохраняет результат |

Сохранённые identity/key переиспользуются при restart. Потерянная регистрация не
повторяется новым POST; если token уже сохранён, recovery только через свой GET.
Отозванный/потерянный key не обходится новой регистрацией. Bot ID/получатель не
переключаются неявно в существующем профиле. У pairing хранится только hash code;
после первого правильного свежего private human proof candidate не подменяется
вторым пользователем, требуется отдельное явное confirm. Произвольные chat IDs
в init/config/notification не дают адреса доставки.

Помощник `scripts/telegram-consumer.ps1` поддерживает те же действия. Для bot token
используется скрытый Read-Host/SecureString→redirected stdin; token не передаётся
в command arguments/environment/log. Pair/Confirm требуют ввода `YES`; Confirm
сам читает сохранённый candidate, пользователю не нужно собирать JSON/ID payload.
Новый default state folder помощника создаётся owner-only; существующие ACL не
переписываются. Существующий webhook не удаляется. Отсутствие webhook не доказывает
отсутствие другого polling клиента, поэтому отдельное согласие обязательно.

Пример формы команды (не разрешение подключить реального бота):

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/telegram-consumer.ps1 -Action Status -Executable '<verified-absolute-path-to-ainbox-telegram.exe>'
```

**Рабочий Telegram ещё не подключён.** Нет интеграции управления в общий UI и
установки/autostart. CLI — operational backend, не отдельный browser root и не
замена общих «Каналов». Доверенный setup подтверждает private recipient до создания
engine. Рабочий AInbox/бот не изменены.

## Непрерывный режим ITR-075

Реализован и изолированно проверен. `run` не регистрирует
Consumer и не включает delivery: нужны уже выполненные setup/grants/явный enable.
Один последовательный snapshot pass, затем2s ожидания; транспортные/read ошибки
дают backoff2→4→…→60s. Ошибки авторизации/grants/state/storage останавливают worker.
Нет native OpenCode poller, скрытого fallback или параллельных passes.

За pass начинается максимум одна отправка. Части разных обращений чередуются,
порядок внутри обращения сохраняется. Journal v2 хранит pacing не менее1100ms и
bot flood deadline; v1 обновляется additively после проверки identity binding.
Только подтверждённый HTTP429/ok=false/error_code429/положительный retry_after
разрешает повтор той же части. Malformed/overflow429 не разрешает повтор;
unknown/rejected не переотправляются. Во время flood wait чтение core и отмена
pending по inactive продолжаются, Bot API не вызывается до deadline.

Ctrl+C наблюдается между I/O: уже начатая операция завершается в пределах HTTP
timeout20s, результат сохраняется; после stop следующий HTTP/part не начинается.
Hard kill может оставить unknown. Stop/restart не меняют ON/cutoff; чтобы явно
отключить новые отправки, сначала остановите run, затем выполните pause. Setup и
journal имеют одного writer; `status` доступен read-only без сети/секретов/writer
lock/миграций, включая counters sending/unknown/cleanup и deadlines. Наличие
enabled не доказывает, что worker сейчас запущен или Telegram доступен.

Helper поддерживает `-Action Run`; отдельная установка и настоящий запуск требуют
согласия. Физический Ctrl+C в рабочей Windows console и настоящий Bot API пока
не проверены; controlled watch-stop/subprocess fixture не заменяют эти проверки.

Финальный ITR-075 receipt:
`artifacts/telegram-consumer-verify/b334ced1da4e4a95afb3af3fbddba22b/receipt.json`.
34HTTP/file-SQLite +1unit +explicit CLI/own temporary Windows credential PASS;
workspace222passed/0failed/9ignored, Clippy/standalone+core build/owned fmt PASS.
Whole fmt — прежний baseline7legacy files. Source/candidate hashes сверены после
restart, расхождений0. Проверены реальное истечение короткого429, persistent flood
wait/reconciliation, stop в send и между delete/fallback edit, subprocess stop/resume,
pacing/rotation и journal migration. Candidate не установлен:
`artifacts/telegram-consumer-verify/b334ced1da4e4a95afb3af3fbddba22b/candidate/ainbox-telegram.exe`.
SHA256: `98DBB0C2F7339350528D47B8A56B839FF1670C844B0E9EBCD31D901B405CEA28`.

## Проверка

Сохранённый сценарий, только через общую verify блокировку:

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ([guid]::NewGuid().ToString('N')) -Command "& 'C:/Users/denis.aktuganov/Desktop/AInbox/scripts/verify-telegram-consumer.ps1'"
```

`-FormatOwned` форматирует только adapter и его тест. Полный прогон включает
fmt/Clippy/default workspace tests/core build, finally очищает owning choices-target.
`-TargetedOnly` ограничивает прогон fixture tests; `-AllowLockUpdate` нужен лишь для
первого admission нового workspace package, registry lock entries менять нельзя.
Финальный guarded receipt:
`artifacts/telegram-consumer-verify/1cd0e1e3e0944d739ccb4dc8ee9b54b5/receipt.json`.
14HTTP/file-SQLite scenarios и1unit PASS, workspace202passed/0failed/7ignored,
Clippy/core build/owned fmt PASS. Full fmt exit1 — проверенный baseline7legacy
files (BSR-b9a53097b1857e18897e0fa5712b7bd2), не ошибки новых файлов. Input hashes
stable, finally cleanup5.9GiB PASS. Registry dependencies Cargo.lock не обновлялись.

Проверены длинный точный текст/адреса разных сессий, независимое общее read,
пустые grants/роль Producer, pause/no-history/re-enable, unknown/rejected без
повторов, race obsolete во время send, delete→status fallback и outage cleanup,
foreign DB/binding/single owner и fault rollback intake/receipt. Два реальных
дочерних процесса тестового executable исполнили engine по одному разу:1send,
после restart0, без core DB access. Internal subprocess worker помечен ignored
для прямого запуска, но вызывается родительским PASS-тестом; прочие opt-in ignored
не являются доказательством native/UI/live paths.

Первый прогон1d792a5bb75f44e484955927c9229939 был failed1/9 из-за неверного
URL join с colon bot token; исправлен, исходный failure сохранён. Все Bot calls
были только в loopback fixture; реальные Telegram/native/model/OS-store writes0.
Проверка packaged executable/setup/Windows pairing UI/Linux/macOS не выполнена.
В частности, scheduler/pacing/429 retry policy для реального длинного ответа
остаётся до рабочего запуска: engine сейчас не повторяет definitive rejection.

План оставшихся границ — [предложение](../../docs/telegram-consumer-mvp.md).

Новая проверка ITR-074 дополнительно собирает standalone exe и запускает его
`help/init/register/status` против disposable core. Для проверки Windows-store
создаётся **одна собственная случайная временная запись** с fixture Consumer key;
тест проверяет её отсутствие до записи и удаление после использования. Memory
stores — только инъекция в tests, не fallback executable. Реального bot API/token
этот CLI probe не использует. Candidate exe/PDB перемещаются с проверкой SHA256
в receipt/candidate перед общим cleanup; allowlist очистки не расширяется.

Финальный ITR-074 receipt:
`artifacts/telegram-consumer-verify/fd5fbb50e60d4e2391e039fcaf97e69d/receipt.json`.
21HTTP/file-SQLite scenarios +1unit +explicit CLI/native OS-store probe PASS;
workspace209passed/0failed/8ignored, Clippy/standalone+core build/owned fmt PASS.
Whole fmt сохраняет прежний baseline7legacy files, не общий PASS. Проверены lost
HTTP registration receipt, marker-before-POST rollback, saved-key GET recovery,
missing/revoked key без reenrollment, proof TTL/ownership/private-first-candidate,
webhook/poll conflict и batch100updates. Sources/candidate SHA стабильны, cleanup6GiB PASS.

Candidate: `artifacts/telegram-consumer-verify/fd5fbb50e60d4e2391e039fcaf97e69d/candidate/ainbox-telegram.exe`.
SHA256: `166ED87BA83671CBB0E8EBBE8E4B13ECB58EB0F399977FD013CD05CBF56842A5`.
Это локальный проверенный candidate, **не установленное приложение**.

Helper operational probe (без пересборки):
`artifacts/telegram-consumer-verify/fd5fbb50e60d4e2391e039fcaf97e69d/helper-112212a6431b400c9cd5fe3863679eff/receipt.json` PASS.
Windows PowerShell5.1: Init с путём с пробелами/owner-only ACL, Status не меняет
DB SHA, чужой core origin и junction отвергаются без изменения target fixture.
Повтор только этих локальных проверок (не bot/polling/send):

```powershell
& 'D:/Projects/boy-scout/scripts/invoke-verify.ps1' -SessionId ([guid]::NewGuid().ToString('N')) -Command "& 'C:/Users/denis.aktuganov/Desktop/AInbox/artifacts/telegram-consumer-verify/fd5fbb50e60d4e2391e039fcaf97e69d/check-helper.ps1'"
```

Не проверены: реальный bot/pairing/send, интерактивный скрытый ввод token человеком,
Linux/macOS/сетевое файловое хранилище, общий UI и установка. Используйте отдельную
локальную owned папку. Native-store проверка касается собственного временного
Consumer key; bot-token OS-store и настоящий бот не подключались. Один run-once
не является постоянно работающим каналом. Допуск рабочего запуска — отдельно.
