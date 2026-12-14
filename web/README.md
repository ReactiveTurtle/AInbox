# AInbox Web

Angular 22.3, статическая публичная оболочка AInbox без экрана входа.
Показывает настоящий `/health`, ссылку на Swagger и настройки Telegram с локальным
Windows-разрешением. Сам сайт не требует входа; настройки открывает
`powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/open-settings.ps1`
из корня AInbox. Автоматической доставки Inbox пока нет.

Из корня репозитория:

```powershell
npm.cmd --prefix web ci
npm.cmd --prefix web run build
npm.cmd --prefix web run format:check
```

Runtime — Rust, не Node.js. `scripts/run-service.ps1` автоматически подключает
сборку `web/dist/ainbox-web/browser`; сайт: http://127.0.0.1:5218/.
Отдельный `ng serve` не является настроенным стендом API.

Браузерная проверка, ограничения и команда повторного запуска — в корневом
`README.md`, раздел «Angular-сайт». Скрипт: `scripts/check-web-ui.cjs`.
