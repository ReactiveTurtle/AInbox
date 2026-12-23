# TodoGraph: транспорт потребителя AInbox

Здесь находится только исходный код серверного .NET 10 клиента общего consumer API
AInbox и его изолированные проверки. Тестовый manifest относится только к fixture;
устанавливаемого production-пакета и подключения к native host нет. Шагов установки
и подключения пока нет.

Целевая [архитектура Producer/Consumer](../../docs/integration-model.md) различает
две роли TodoGraph: публикация из плагина — Producer, меню «Входящие» — Consumer.
Они имеют раздельные регистрации, API и ключи. Реализация в этом каталоге пока
относится только к Consumer transport; она не даёт прав Producer и не завершает
его общий контракт. Специфика TodoGraph не переносится в ядро AInbox.

## Срез контракта

- `GetPageAsync` запрашивает `/v1/consumer/inbox` с курсором, размером страницы
  и необязательной историей неактивных обращений; возвращает полный текст и
  доступную привязку к источнику. GET не отмечает обращение прочитанным.
- `MarkReadAsync` отдельно отправляет PUT без тела на адрес обращения и ожидает
  запись с отметкой времени прочтения. Ошибки авторизации, прав, отсутствующей
  записи и недоступности не превращаются в пустой список.
- Клиент принимает только явный `http://127.0.0.1:<port>` и отдельный consumer key;
  proxy, redirects и повтор соединения для запроса отключены. Таймаут запроса,
  включая тело, — 5 секунд, предел ответа — 32 MiB; одновременно допускается
  один запрос на экземпляр клиента. При превышении размера можно запросить меньшую
  страницу с тем же курсором.

## Проверка fixture

Нужны Windows PowerShell, .NET 10 SDK и общий wrapper по указанному ниже пути;
каталог `artifacts/todograph-client-itr-024` должен отсутствовать, а каталог
`artifacts` — быть доступным для записи. Скрипт создаёт и удаляет собственный
каталог fixture. Выберите новый уникальный SessionId; команда ниже использует
пути данного рабочего пространства. При замене путей сохраняйте кавычки; внутри
`-Command` одинарные кавычки вокруг пути к скрипту удваиваются. Вариант с другими
путями, включая пути с пробелами, отдельно не проверялся:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:/Example Tools/boy-scout/scripts/invoke-verify.ps1' -SessionId '<unique-session-id>' -Command 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File ''C:/Example Projects/AInbox/integrations/todograph/tests/verify.ps1'''
```

Независимый запуск на .NET 10.0.15 завершил шесть групп fixture с PASS и сборку
без предупреждений и ошибок: local verification log (not included).
Проверка использует локальный HTTP fixture, а не работающие AInbox и TodoGraph.
Она не подтверждает реальные grants, persistence, подключение к host, UI, защищённое хранение
или выдачу ключей, установку либо готовность функции к использованию.

## Изолированный smoke реального TodoGraph host

ITR-025/026 smoke запускает disposable fixture через настоящий `PluginCatalog`
и `isolated-v1`: private GET и явный mark-read проходят через consumer client к fake AInbox. Оба
listener используют разные динамические порты `127.0.0.1`; это не проверка
авторизации владельца. Тестовый ingress отклоняет OPTIONS и посторонний GET до
catalog. Неверный проект и выключенный плагин дают 403, некорректный маршрут —
404, отсутствие тестовой конфигурации — 503 без дополнительного запроса к fake.
Ошибки fake: некорректный JSON, отказ и недоступность отображаются как 502, 403
и 503. До явного действия проверены четыре аутентифицированных GET без тела и
ни одного PUT. Затем один аутентифицированный bodyless PUT отправлен на точный
raw-путь `/v1/consumer/inbox/11/read`; следующий GET получил ту же отметку из
памяти fake. Всего пять GET и один PUT. Посторонний PUT отклонён ingress;
чужой проект, отключённый плагин, неверный ID, тело и отсутствие конфигурации
не вызвали дополнительных запросов к fake. Bearer не обнаружен в проверенных
телах ответов.

Для повторения нужны Windows PowerShell, совместимый .NET SDK и runtime,
checkout TodoGraph с его `scripts/invoke-verify.ps1`, существующий обычный
каталог `artifacts` в AInbox и пакет `McMaster.NETCore.Plugins` 2.0.0 в локальном
NuGet cache. Независимый запуск использовал SDK 11.0.100 и .NET/AspNetCore
10.0.15. Скрипт изолирует build/restore и удаляет собственный scratch; при
принудительном сбое очистка не проверялась. В новом сеансе PowerShell из checkout
TodoGraph введите абсолютный путь к AInbox и подставьте новый уникальный SessionId.
Переменная окружения доступна дочернему wrapper только в этом сеансе; закройте
сеанс после проверки:

```powershell
$todoGraph = (Get-Location).Path
$ainbox = (Resolve-Path -LiteralPath (Read-Host 'Абсолютный путь к AInbox')).Path
$env:AINBOX_ITR025_VERIFY = Join-Path $ainbox 'integrations/todograph/tests/IsolatedHostSmoke/verify.ps1'
$command = '& $env:AINBOX_ITR025_VERIFY -TodoGraphRoot (Get-Location).Path'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $todoGraph 'scripts/invoke-verify.ps1') -SessionId '<уникальный-session-id>' -Command $command
```

Wrapper устанавливает текущий каталог в заблокированный checkout TodoGraph;
пути передаются как данные, а не включаются в текст команды. Эта форма независимо
запущена с буквальным путём вместо интерактивного ввода и завершилась с кодом 0;
это не подтверждает поддержку произвольных путей сборкой. Независимые smoke
ITR-025/026 и отдельный regression ITR-024 завершились с кодом 0. Mark-read через
host проверен только на fake в памяти; ITR-024 проверял его отдельно в standalone
fixture. Нормальные stop/dispose и очистка scratch проверены; принудительный отказ,
повторный или конкурентный PUT и ошибки upstream при PUT — нет. Реальные auth, persistence,
установка, reload, сборка выгруженной assembly, UI, хранение ключа и идентичность
listener не проверены. Это не production wiring и не проверка работающих сервисов.

## Opt-in проверка native project.content

ITR-027 дополнительно проверен в видимом развёрнутом Chrome: настоящий заранее
собранный shell TodoGraph используется как snapshot в disposable host с fixture,
а не как установленный плагин. Обычный HTTP smoke выше также прошёл. В браузере
непрочитанное синтетическое обращение стало прочитанным после явного нажатия и
корректного подтверждения; после reload состояние сохранилось в памяти fake.
При некорректном подтверждении обращение осталось непрочитанным, кнопка была
отключена и показано предупреждение; после reload новый GET восстановил состояние
без второго PUT. Для каждого сценария использовался отдельный свежий fake: два
аутентифицированных GET и один аутентифицированный PUT без тела. В проверенных
браузерных запросах и состоянии bearer и cookies не обнаружены. Обычная очистка
scratch прошла, inventory и SHA256 исходного shell не изменились.

Для opt-in запустите следующую команду в новом сеансе Windows PowerShell из
корня checkout TodoGraph. Введите абсолютные пути к существующим локальным
файлам. Нужны prebuilt shell в `src\TodoGraph.Api\wwwroot` этого checkout,
Playwright `index.mjs`, `chrome.exe`, Node.js и локальные зависимости сборки
fixture UI. Пути передаются через переменные окружения, не подставляются в
текст `-Command`. Если входы отсутствуют или несовместимы, проверка останавливается:
скрипт не собирает shell заново и не использует fallback.

```powershell
$todoGraph = (Get-Location).Path
$ainbox = (Resolve-Path -LiteralPath (Read-Host 'Абсолютный путь к AInbox')).Path
$env:AINBOX_ITR027_VERIFY = Join-Path $ainbox 'integrations/todograph/tests/IsolatedHostSmoke/verify.ps1'
$env:AINBOX_ITR027_SHELL = Join-Path $todoGraph 'src\TodoGraph.Api\wwwroot'
$env:AINBOX_ITR027_PW = Read-Host 'Абсолютный путь к локальному Playwright index.mjs'
$env:AINBOX_ITR027_CHROME = Read-Host 'Абсолютный путь к локальному chrome.exe'
$command = '& $env:AINBOX_ITR027_VERIFY -TodoGraphRoot (Get-Location).Path -Browser -ShellRoot $env:AINBOX_ITR027_SHELL -PlaywrightModule $env:AINBOX_ITR027_PW -ChromeExecutable $env:AINBOX_ITR027_CHROME'
$sessionId = 'itr-027-native-' + [Guid]::NewGuid().ToString('N')
powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $todoGraph 'scripts/invoke-verify.ps1') -SessionId $sessionId -Command $command
$wrapperExit = $LASTEXITCODE
Write-Host "Wrapper exit: $wrapperExit"
```

Snapshot не привязан этой проверкой к ревизии исходников и не подтверждает свежую
сборку shell или совместимость произвольного UI. Не проверены установка, реальная
авторизация, рабочий listener, production БД и подключение работающих сервисов.
