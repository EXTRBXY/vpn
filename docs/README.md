# Документация Nothing VPN

**[Продолжить переход на Rust и Slint](RUST-MIGRATION.md)** — ветка, инструкции для другого ПК,
карта кода, снимки интерфейса, проверенные сценарии и план замены службы.

| Документ | О чём |
| --- | --- |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Слои и проекты, composition root, служба и установка, сценарии: подключение, подписки, обновления, настройки, потоки, журнал |
| [SINGBOX-CONFIG.md](SINGBOX-CONFIG.md) | Как строится конфигурация sing-box для каждого режима: inbounds, outbounds, порядок правил, DNS, rule-set |
| [STORAGE.md](STORAGE.md) | Каталог данных, формат DPAPI-файлов, схемы `profiles.json` / `subscriptions.json` / `state.json` |
| [SUBSCRIPTION-RELIABILITY.md](SUBSCRIPTION-RELIABILITY.md) | Аудит подписок 0.8.5, сценарии потери профилей и критерии приёмки исправлений |
| [SECURITY.md](SECURITY.md) | Защита секретов, валидация входных данных, привилегии, известные риски |
| [TESTING.md](TESTING.md) | Состав тестов, запуск, smoke-test, что не покрыто, что добавить перед рефакторингом |
| [adr/0001-privileged-service.md](adr/0001-privileged-service.md) | Решение: служба Windows вместо повышения клиента; протокол, установка, переход со старых версий |
| [adr/0002-xray-outbound-engine.md](adr/0002-xray-outbound-engine.md) | Решение: Xray как выход к серверу для XHTTP и REALITY рядом с sing-box; выбор движка по профилю |
| [adr/0004-nothing-brand.md](adr/0004-nothing-brand.md) | Имя Connecting Bridge, иконки и совместимость при обновлении и откате |
| [adr/0003-rust-migration.md](adr/0003-rust-migration.md) | Переход на Rust и Slint, совместимость клиента и службы, этапы замены |
| [REFACTORING.md](REFACTORING.md) | Инварианты внешних контрактов (действуют для любых изменений), найденные риски, технический долг и история завершённого рефакторинга |
| [UPDATE-HANDOFF.md](UPDATE-HANDOFF.md) | Запуск установщика обновления из интерфейса: порядок, защита от наследования прав, история помощника |
| [SERVICE-INSTALL-CHECKLIST.md](SERVICE-INSTALL-CHECKLIST.md) | Ручная проверка установки службы, подключения без UAC, обновления, удаления и перехода с 0.6.8 |
| [UI-REGRESSION-CHECKLIST.md](UI-REGRESSION-CHECKLIST.md) | Исправления WPF UI и ручная проверка перед релизом |
| [WPF-MIGRATION.md](WPF-MIGRATION.md) | Исторический: план перехода с WinForms на WPF (завершён, `NothingVpn.Tray` удалён на шаге 9) |
| [../DEVELOPMENT.md](../DEVELOPMENT.md) | Сборка, публикация, установщик, CI и релизы |
