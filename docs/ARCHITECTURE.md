# Архитектура Nothing VPN

Nothing VPN — Windows-клиент VLESS. Приложение не реализует туннелирование само: оно генерирует JSON-конфигурацию
[sing-box](https://sing-box.sagernet.org/), запускает `sing-box.exe` дочерним процессом и управляет системным
окружением (WinINET-прокси, трей). Всё остальное — хранение профилей и подписок, политики маршрутизации,
обновления — живёт в .NET-коде.

Платформа: .NET 10, Windows x64, WPF. WinForms-клиент `NothingVpn.Tray` удалён на шаге 9 рефакторинга; от него
осталось только имя каталога данных `%LOCALAPPDATA%\NothingVpn.Tray`.

Параллельно идёт [переход на Rust и Slint](adr/0003-rust-migration.md). В
[`experiments`](../experiments/Cargo.toml) клиент и обработчик службы используют общий модуль
протокола v5. Rust-клиент передаёт установленной службе .NET команды `getStatus`, `connect` и `disconnect`.
В [desktop.rs](../experiments/rust-ui/src/desktop.rs) один рабочий поток обслуживает окно и трей.
Он проверяет состояние через канал раз в 2 секунды во время подключения или при ошибке и раз в 6 секунд
в простое. При неизменном статусе файлы повторно не читаются. Диагностика использует отдельный запрос.
[Connection](../experiments/rust-ui/src/connection.rs) управляет сессией, откатом и восстановлением WinINET.
В [service.rs](../experiments/rust-ui/src/service.rs) сосредоточены открытие и проверка канала.
Клиент не запускает движки. Генераторы конфигурации и валидация остаются у действующей службы.

Для будущей службы библиотека [rust-service](../experiments/rust-service/src/lib.rs) читает один
кадр и передаёт типизированную команду тестовому обработчику. Проверки профиля, параметров сети
и правил выполняются до его вызова. Общие с клиентом политики находятся в
[rust-domain](../experiments/rust-domain/src/lib.rs). У библиотеки службы нет зависимости от
`rust-storage`, доступа к каталогу профилей и собственного хоста SCM.

[config::generate](../experiments/rust-service/src/config.rs) компилирует проверенный запрос в
план конфигурации sing-box и опциональный Xray. Общие правила TUN и адресация профиля вынесены в
`rust-domain/routing.rs`. План содержит секреты и назначенные службой имена файлов rule-set, но
не имеет побочных эффектов. [Runtime](../experiments/rust-service/src/runtime.rs) выдаёт локальный
SOCKS, материализует план, проверяет конфиги и управляет запуском/остановкой. WindowsBackend
создаёт процессы в отдельном Job Object и проверяет владельца listener. Хост должен сериализовать
команды Runtime, периодически вызывать poll, передавать события и журнал и закрывать сессию до выхода.
[host.rs](../experiments/rust-service/src/host.rs) реализует worker, очередь мутаций, снимок статуса, журнал и события;
[host/windows](../experiments/rust-service/src/host/windows.rs) реализует SCM, ACL, 8 постоянных экземпляров канала,
закрытие соединений, отмену при остановке и уборку известных временных файлов. Штатный установщик пока не изменён.

Клиентский модуль [rust-storage](../experiments/rust-storage/src/lib.rs) работает с профилями и настройками
в контексте пользователя. Снимок для просмотра отделён от рабочего режима. При обычном запуске
[instance.rs](../experiments/rust-ui/src/instance.rs) захватывает общий мьютекс WPF до открытия
хранилища. Повторный запуск передаёт аргументы в `NothingVpn.Desktop.Wpf.pipe` и завершается.
Первое окно принимает запросы во время загрузки. [startup.rs](../experiments/rust-ui/src/startup.rs)
разбирает аргументы, а `desktop.rs` передаёт их по очереди в поток сессии после загрузки профилей.
Проверка службы предшествует применению выбора. Повторный `--start` оставляет работающий VPN включённым.
При выходе клиент закрывает канал окна до освобождения мьютекса.
`vless.rs` отвечает за импорт и форматирование, `management.rs` за редактирование и выбор,
`feed.rs` за загрузку и разбор ответа, `subscriptions.rs` за состояние подписок и согласованное
сохранение. Служба не зависит от хранилища пользователя.

В Slint [panels.slint](../experiments/rust-ui/src/panels.slint) отображает настройки и журнал.
Черновик собирается в `rust-ui/src/preferences.rs`, проверяется и сохраняется в `rust-storage/src/preferences.rs`.
[discovery.rs](../experiments/rust-ui/src/discovery.rs) по запросу собирает программы TUN в фоновом потоке.
Источники — `Uninstall` и `App Paths` в HKLM и HKCU (32 и 64 бита), ярлыки программ и рабочего стола
пользователя и всех пользователей, а также запущенные процессы. Ярлыки читаются через `IShellLinkW`.
Уже выбранные пути исключаются. Поиск можно отменить, устаревшие результаты в окно не попадают.
Журнал читает события `subscribeLog`, `log` и `logCleared` через отдельное проверенное соединение.
[archive.rs](../experiments/rust-ui/src/archive.rs) записывает очищенные строки в формате WPF через
ограниченную очередь. При штатном выходе клиент завершает запись до освобождения мьютекса.
За расписание релизов отвечает `updates.rs`, за проверку источника, загрузку и запуск — `installer.rs`.
Сценарий выхода описан в [UPDATE-HANDOFF](UPDATE-HANDOFF.md).
Ниже описана штатная сборка.

## Проекты и слои

| Проект | TFM | Назначение |
| --- | --- | --- |
| `NothingVpn.Domain` | `net10.0` | Модели настроек и чистые политики: режимы, DNS, TUN, rule-set, подписки, версии и файлы обновлений. Зависимостей нет. |
| `NothingVpn.Application` | `net10.0` | Use-case сервисы (`VpnConnectionService`, `SettingsService`, `SubscriptionService`, …), DTO-модели, **порты** (`I*Port`) — интерфейсы к внешнему миру — и граница ядра (`Engine/`: `IVpnEngine`, контракт запроса, `SingBoxVpnEngine`). |
| `NothingVpn.Presentation` | `net10.0` | UI-независимые контроллеры экранов (`*Controller`) и снимки состояния для любого фронтенда. |
| `NothingVpn.Infrastructure` | `net10.0-windows` | Реализации портов: sing-box (генератор + раннер), DPAPI-хранилище, WinINET, GitHub-обновления, поиск приложений. Содержит composition root `ApplicationServicesFactory`. |
| `NothingVpn.Desktop.Wpf` | `net10.0-windows` | Упаковываемый клиент: окна, view model'и, трей, single-instance, тема, обработка исключений. UI-композиция — `Composition/DesktopCompositionRoot`. |
| `NothingVpn.Service` | `net10.0-windows` | Служба Windows, хост ядра и канала `NothingVpn.Service`. Установщик регистрирует эту службу .NET. Будущая [служба Rust](RUST-MIGRATION.md) пока существует как библиотека. |
| `tests/NothingVpn.Application.Tests` | `net10.0-windows` | Единственный тестовый проект; покрывает все слои, включая WPF. |

### Направление зависимостей

```text
Domain  ←  Application  ←  Presentation  ←  Desktop.Wpf
                ↑                                │
          Infrastructure  ←──────────────────────┘ (только Composition/DesktopCompositionRoot)
```

UI зависит от Presentation/Application через интерфейсы; Infrastructure WPF-клиент видит только в composition root
(шаг 5 рефакторинга, REFACTORING.md 3.5). Журнал view model'и читают через порт `ILogPort`, поиск приложений для
TUN — через `IAppDiscoveryPort` (`AppCandidate` — модель Application). Иконка трея — UI-код и живёт в WPF
(`Platform/TrayStatusIconBuilder`). Правило проверяет `WpfLayerBoundaryTests`: анализ
сигнатур и IL всех типов сборки WPF (включая лямбды и async-методы) и текстов XAML.

Infrastructure не зависит от WinForms и WindowsDesktop (шаг 9): DPAPI берётся из пакета
`System.Security.Cryptography.ProtectedData`, поэтому служба не несёт WindowsDesktop runtime. `System.Windows.Forms`
(иконка трея `NotifyIcon`) и `System.Drawing` использует только WPF-клиент.

## Граница «интерфейс ↔ ядро»

Запуск sing-box отделён от остального клиента портом `IVpnEngine` (`Application/Engine/`, шаг 6 рефакторинга,
[ADR-0001](adr/0001-privileged-service.md)). Это же контракт канала привилегированной службы:

```text
UI / Presentation ──► VpnConnectionService (оркестрация, процесс интерфейса) ──► IVpnEngine
                       профиль и state.json, проверка прав                        │
                       (только для ядра в процессе), WinINET и                    ├─ PipeVpnEngine → канал → служба (по умолчанию, шаг 7б)
                       runtime-флаги, откат, восстановление                       └─ SingBoxVpnEngine (в процессе, NOTHINGVPN_ENGINE=inprocess)
```

- **Команды**: `ConnectAsync(EngineConnectRequest)`, `DisconnectAsync`, `GetStatus`; событие `StatusChanged(EngineStatus)`.
  Свойство `TunRequiresElevatedCaller`: у ядра в процессе — да (TUN работает, только если интерфейс запущен от имени
  администратора; иначе оркестрация отклоняет подключение ошибкой), у службы — нет.
- **`EngineConnectRequest`** — типизированный и сериализуемый (System.Text.Json, явные camelCase-имена, строки enum'ов
  те же, что в state.json): параметры VLESS-профиля (`EngineProfile`), режим, уровень журнала, порт mixed-inbound,
  DNS (`EngineDnsSettings`), TUN (`EngineTunSettings`), пути `.exe` для `tun_apps`, включённые rule-set
  (`EngineRuleSet`: tag, простое имя `.srs`, действие, для службы — содержимое). Ни готового JSON sing-box, ни путей, куда ядро пишет.
  `ProxyOverride` не передаётся: это настройка WinINET, её применяет интерфейс.
- **Версия контракта** — `EngineContract.Version` (сейчас 4) в каждом запросе и статусе; ядро отклоняет чужую версию
  ошибкой «Обновите приложение». v3 — движок профиля, поля XHTTP и XMUX по умолчанию (ADR-0002).
- **Rule-set**: внутри процесса — по ссылке, имя файла в общем `rulesets\` пользователя (`ReferencedRuleSetStore`).
  В службу — содержимым (контракт v2): его дописывает `PipeVpnEngine`, служба пишет файлы в свой каталог
  (`ServiceRuleSetStore`). Ядро получает имена файлов через порт `IEngineRuleSetStore`.
- **Журнал** отдельной подпиской в порте не передаётся: ядро пишет в `ILogPort`, который читает интерфейс. Внутри
  процесса это общий `InMemoryLogStore`; клиент канала (`PipeVpnEngine`) записывает в тот же порт строки, полученные
  по `subscribeLog` (уже замаскированные службой). Ни view model'и, ни оркестрация от этого не меняются.

`SingBoxVpnEngine` работает поверх `ISingBoxPort` и не доверяет нормализации интерфейса: переводит запрос в
`VpnProfile`/`AppStateModel` (`EngineRequestMapper`), прогоняет через `AppStateNormalizer` и Domain-политики
(`VlessEndpointPolicy`, `ConnectionPolicy.EnsureTunAppsHasTargets`, `RuleSetPolicyValidator`), строит конфиг тем же
`SingBoxConfigGenerator`, делает `sing-box check`, запускает и ждёт процесс, в режиме proxy проверяет порт
mixed-inbound. При ошибке сам останавливает sing-box и удаляет конфиг. О state.json, WinINET и правах интерфейса ядро не знает.
Нормализация идемпотентна, поэтому конфиг из запроса совпадает с конфигом из состояния напрямую
(`EngineContractTests` прогоняет матрицу эталонов генератора через JSON запроса).

### Движок выхода: sing-box или Xray ([ADR-0002](adr/0002-xray-outbound-engine.md))

```text
приложения ─► sing-box (mixed / TUN, DNS, route, rule-set) ─► outbound "proxy":
                ├─ vless → сервер                                   (движок sing-box)
                └─ socks → 127.0.0.1:<порт> ─► Xray ─► vless → сервер (движок Xray: XHTTP, REALITY)
```

- sing-box всегда вход: режимы, DNS, rule-set и `tun_apps` одинаковы для обоих движков, отдельных наборов настроек
  нет. Специфичное для Xray — только XMUX по умолчанию (раздел настроек «Xray (XHTTP)»).
- Движок выбирает `OutboundEnginePolicy.Resolve` (Domain) по предпочтению профиля `engine` (`auto` | `sing-box` |
  `xray`, выбирается в окне профиля), транспорту и безопасности. Ядро вызывает политику при валидации запроса, список
  профилей показывает её результат (`Presentation/ProfileEngineLabel`).
- Внешний движок — порт `IOutboundEnginePort` (`Infrastructure/Ports/XrayOutboundPort`): конфиг, `xray run -test`,
  запуск в Job Object, событие выхода. `SingBoxVpnEngine` запускает его первым, ждёт порт SOCKS, затем sing-box;
  выход любого из процессов останавливает оба. Новый движок — ещё одна реализация порта и значение `OutboundEngine`.
- Общий код процессов — `Infrastructure/Windows/` (`ChildProcess`, `SupervisedProcess`, `ExecutableLocator`) и
  `Infrastructure/Diagnostics/ProcessOutputPump` (журнал stdout/stderr с маскированием).

### Служба и транспорт по каналу (шаг 7а)

```text
процесс интерфейса (пользователь)                    служба NothingVpn (LocalSystem)
VpnConnectionService ─► PipeVpnEngine ══ \\.\pipe\NothingVpn.Service ══► ServicePipeServer ─► SingBoxVpnEngine
                         │ проверка сервера                                │ ACL, FIRST_PIPE_INSTANCE    │
                         │ rule-set содержимым                             │ события status/log          ├─ SingBoxRunner (только свой каталог)
                         └─ строки журнала → ILogPort                      └─ InMemoryLogStore (маскирование)
                                                                                                         └─ ServiceRuleSetStore, %ProgramData%\NothingVpn
```

- `Infrastructure/ServiceChannel/`: протокол (`ServiceProtocol`, `ServiceMessage`, `ServiceFrameCodec` — кадр с длиной
  и JSON с версией контракта), сервер `ServicePipeServer`, клиент `PipeVpnEngine`, ACL `ServicePipeSecurity` и
  проверка сервера `LocalSystemPipeServerVerifier`.
- `Infrastructure/ServiceHost/`: `ServiceEngineHost` (композиция ядра службы и сервера канала),
  `ServiceDataDirectory` (`%ProgramData%\NothingVpn` с ACL), `ServiceRuleSetStore`.
- `src/NothingVpn.Service`: `ServiceBase`, который создаёт `ServiceEngineHost` при старте и освобождает при остановке
  (ядро останавливается).
- `PipeVpnEngine.GetStatus` не ходит в канал: возвращает последнее состояние из ответов и событий службы. При обрыве
  клиент переподключается; если служба недоступна, ядро считается остановленным, и `VpnConnectionService`, как при
  выходе sing-box, восстанавливает системный прокси.

### Подключение через службу (шаг 7б)

- **Старт интерфейса.** `ApplicationServicesFactory` до 3 с ждёт `PipeVpnEngine.RefreshStatusAsync` (подключение к
  каналу, проверка сервера, подписка на журнал), затем вызывает `RecoverStaleRuntimeState`. Служба недоступна —
  предупреждение в журнал, ядро считается остановленным; ошибку пользователь увидит при подключении («Служба
  Nothing VPN не отвечает…» или «…не прошла проверку подлинности…»). Отката на ядро в процессе нет.
- **Подключение proxy/tun/tun_apps** — одинаково: `VpnConnectionService` строит запрос, `PipeVpnEngine` дописывает
  rule-set содержимым, служба запускает sing-box. UAC не запрашивается. В режиме proxy интерфейс после ответа службы
  включает WinINET в HKCU пользователя и пишет runtime-флаги в его state.json.
- **Перезапуск интерфейса при работающем VPN.** Сессии в памяти нет, но статус службы — «работает»:
  `GetStatus` берёт режим и профиль из статуса ядра, `RecoverStaleRuntimeState` ничего не трогает (флаги
  `ProxyWasEnabledByUs`/`PreviousProxySettings` остаются в state.json, прокси остаётся включённым). Интерфейс
  показывает «подключено»; отключение останавливает ядро службы и восстанавливает прокси по флагам. Если статус
  «работает» пришёл событием без своей сессии (переподключение к службе), поднимается `ConnectionStateChanged(true)`.
- **Остановка службы при работающем VPN** (services.msc, установщик). sing-box живёт в Job Object службы и
  останавливается с ней. Клиент канала теряет соединение, трижды пытается переподключиться и сообщает «остановлено»;
  `VpnConnectionService` восстанавливает прокси и снимает флаги, интерфейс показывает «отключено».
- **Несколько пользователей.** VPN один на машину. Интерфейс другого пользователя увидит работающую сессию и может
  её отключить; прокси WinINET и флаги — в HKCU/state.json того, кто подключал.

### Установка (шаг 7б)

Per-machine установщик Inno Setup (`build/installer/NothingVpn.iss`, `PrivilegesRequired=admin`, AppId прежний):

```text
C:\Program Files\NothingVpn\                 ← запись только администраторам; выбор каталога отключён
  NothingVpn.Desktop.Wpf.exe  интерфейс (всегда с правами пользователя)
  NothingVpn.Service.exe      служба NothingVpn (LocalSystem, автозапуск, перезапуск при сбое)
  sing-box.exe, wintun.dll    запускает только служба
%ProgramData%\NothingVpn\                    ← данные службы, ACL SYSTEM и администраторы
%LOCALAPPDATA%\NothingVpn.Tray\              ← данные пользователя, не меняются
```

- **Установка/обновление**: `PrepareToInstall` останавливает службу и ждёт выхода её процесса → замена файлов →
  `sc create`/`sc config` (путь в кавычках, `start= auto`, `obj= LocalSystem`), описание, `sc failure` (перезапуск
  через 5 с, 10 с, затем раз в минуту; сброс через сутки), `sc failureflag 1` → запуск службы → миграция
  пользователя → интерфейс запускается `runasoriginaluser`.
- **Миграция пользователя** — `NothingVpn.Service.exe --migrate-user-install [--autorun]`, запущенный
  `ExecAsOriginalUser` (от имени того, кто запустил установщик, без прав): удаляет старую per-user копию ≤ 0.6.8
  (известные файлы в каталоге из `HKCU\...\Uninstall\{A2D610D2-…}_is1`, ярлыки, запись деинсталляции; старый
  деинсталлятор не запускается — в тихом режиме он стёр бы данные) и пишет/переносит `HKCU\...\Run\NothingVpn` на
  новый exe (`Infrastructure/Installation/LegacyUserInstallMigration`).
- **Ярлыки** — для всех пользователей (`{group}`, `{autodesktop}`): программа ставится на машину, а при UAC от
  другого администратора личные папки установщика принадлежали бы администратору.
- **Деинсталляция**: остановка и удаление службы и её источника журнала событий, удаление автозапуска текущего
  пользователя, `%ProgramData%\NothingVpn`; вопрос об удалении `%LOCALAPPDATA%\NothingVpn.Tray` — как раньше (тихо —
  удаляется без вопроса). Удаляется профиль того, кто запустил деинсталляцию.
- **`%ProgramData%\NothingVpn`** любой пользователь может создать раньше службы. Служба (`ServiceDataDirectory`)
  принимает каталог, только если его владелец — SYSTEM или администраторы и это не ссылка; иначе откладывает его в
  сторону и создаёт новый сразу с защищённым ACL.

Формат кадров, команды, ошибки, тайм-ауты и проверка сервера — в
[ADR-0001](adr/0001-privileged-service.md#шаг-7а--служба-и-транспорт-по-каналу-сделано-19102026).

## Composition root

`ApplicationServicesFactory.CreateDefault()` (`src/NothingVpn.Infrastructure/Composition/ApplicationServicesFactory.cs`)
вручную создаёт все порты и сервисы и возвращает `ApplicationServiceBundle`. DI-контейнера нет. Создаётся один
`AppStateStore` на процесс — его делят `SettingsService`, `VpnConnectionService` и `DiagnosticsService`. Ядро —
`PipeVpnEngine` (или `SingBoxVpnEngine` поверх `SingBoxPort`, см. ниже) — передаётся в `VpnConnectionService` как
`IVpnEngine`. При создании
сразу вызываются `AppStateStore.SaveMissingBuiltinRuleSets()` (явная миграция: недостающие встроенные rule-set
дописываются в `state.json`) и `VpnConnectionService.RecoverStaleRuntimeState()` — если предыдущий запуск оставил
включённый системный прокси, а ядро не работает, прокси восстанавливается. Работающая в службе сессия застрявшей
не считается.

Второй, UI-уровень композиции — `DesktopCompositionRoot.CreateAsync` (`src/NothingVpn.Desktop.Wpf/Composition/`). Он
запускает фабрику сервисов в пуле потоков, затем на UI-потоке из
`ApplicationServiceBundle` собирает контроллеры Presentation и view model'и и отдаёт наружу `DesktopComposition` —
только типы Application/Presentation и view model'и. Действия оболочки (выход, уведомление об обновлении, окно
«Что нового») приходят в него делегатами `DesktopShell`. DI-контейнера нет и здесь.

`App` (`App.xaml.cs`) только запускает, связывает и завершает части клиента (классы — в `Platform/`):

1. `SystemThemeWatcher` — тема Windows (событие `UserPreferenceChanged` и контрольная проверка при показе окна).
2. `SingleInstance.Acquire` — мьютекс, пересылка аргументов первому экземпляру.
3. `DesktopCompositionRoot.CreateAsync` и создание `MainWindow`. Если инициализация занимает ещё более 200 мс,
   показывается ожидание без доступных команд. Статус службы проверяется до восстановления прокси.
4. `GlobalExceptionHandler.Attach`, привязка модели окна и `TrayIcon`. Запрос закрытия во время инициализации
   обрабатывается после проверки сессии, до автоподключения.
5. При `--smoke-test` — выход с кодом 0. Иначе: сообщение о повреждённых файлах, `UpdateCheckScheduler`
   (проверка при старте + таймер 30 мин), `ApplyStartupAsync` (`--start`/`--mode`/`--profile`),
   `SubscriptionRefreshScheduler` (через 5 с после старта + таймер 15 мин), сервер single-instance.

Деревья представлений профилей, настроек и диагностики создаются при первом показе через `DeferredPage`.
Список редактора профилей загружается при первом входе. Обновления подписок по-прежнему обновляют главную.

Ядро выбирается там же: `PipeVpnEngine` (служба) по умолчанию, `SingBoxVpnEngine` внутри процесса — только при
переменной окружения `NOTHINGVPN_ENGINE=inprocess` (разработка без установленной службы; для TUN клиент нужно
запустить от имени администратора). Любое другое значение — служба. Composition root службы — `ServiceHost/ServiceEngineHost`.

`LegacyRuntimeContext` — внутренний контейнер, который делят `SingBoxPort` и `LogPort`: пути, общий `InMemoryLogStore`
и единственный экземпляр `SingBoxRunner`.

## Модель данных

Одна модель на Application-уровне — она же формат хранения (шаг 3 рефакторинга, см. REFACTORING.md 3.1):

| Application-модель | Файл на диске | Как сериализуется |
| --- | --- | --- |
| `AppStateModel` (+ `UserRuleSetModel`, `ProxySettingsSnapshotModel`) | `state.json` | напрямую, имена — `[JsonPropertyName]` |
| `VpnProfile` | `profiles.json` | напрямую, имена — `[JsonPropertyName]` |
| `SubscriptionModel` + `SubscriptionUserInfoModel` | `subscriptions.json` | через плоский DTO `Store/SubscriptionRecord` |

Имена JSON-свойств зафиксированы атрибутами, поэтому переименование свойства в C# не меняет формат. Единственный
ручной маппинг — `SubscriptionRecord` ↔ `SubscriptionModel` в `Ports/SubscriptionStorePort.cs` (формат на диске
плоский, модель — вложенная). Пропуск поля ловят `StorageRoundtripTests` (roundtrip каждого поля и сверка набора полей
модели и `SubscriptionRecord`) и `StorageFormatCompatibilityTests` (замороженные имена полей).

Новое поле состояния или профиля добавляется в одно место — Application-модель (с `[JsonPropertyName]`) — плюс
заполнение в `StorageRoundtripTests`; поле подписки — ещё в `SubscriptionRecord` и оба метода `SubscriptionStorePort`.

`SingBoxConfigGenerator`, `VlessLinkParser`, `WinInetProxyController` и `BuiltinGeositeRuleSets` работают с теми же
Application-моделями; `SingBoxPort.WriteConfig` передаёт их генератору без преобразований.

Domain содержит отдельное представление групп настроек (`DnsSettings`, `TunSettings`, `ProxyConnectionSettings`) для
политик; `ConnectionSettingsMapper` (Application) раскладывает его в плоский `AppStateModel` и обратно.

### Типизированные значения настроек

Перечислимые настройки — enum'ы (шаг 4, REFACTORING.md 3.3): `ConnectionMode`, `DnsMode`, `DnsDetour`,
`RuleSetAction`, `TunStack`, `LogLevel`, `DnsPreset` (Domain/Models) и `AppCloseBehavior` (Application/Models).
`LogLevel` — общий для уровня журнала sing-box в настройках и уровня записей `InMemoryLogStore`/`ILogPort`.

Строковое представление каждого enum'а — `SettingValueMap<T>` в соответствующей политике (`ConnectionPolicy.Modes`,
`DnsPolicy.Modes`/`Detours`, `RuleSetPolicyValidator.Actions`, `TunSettingsPolicy.Stacks`,
`SingBoxLogLevelPolicy.Levels`, `AppCloseBehaviors.Values`). Карта задаёт каноническую строку (`ToValue()`), толерантный
разбор (регистр и пробелы не важны, неизвестное → значение по умолчанию) и `Normalize` для неопределённых числовых
значений. Эти же строки попадают в state.json, аргумент `--mode` и конфиг sing-box.
Никогда не пишите enum в строку через `ToString()` или интерполяцию — только `ToValue()`.

Domain не содержит UI: подписи значений — `Presentation/SettingLabels`; WPF привязывает `ComboBox` к enum-значениям
через `Tag="{x:Static …}"`.

### Нормализация и значения по умолчанию

- Значения по умолчанию — константы Domain-политик (`ConnectionPolicy.DefaultMode`, `DnsPolicy.Default*`,
  `TunSettingsPolicy.Default*`, `ProxyConnectionPolicy.DefaultProxyOverride`, `SingBoxLogLevelPolicy.DefaultLevel`);
  модели Application и Domain ссылаются на них.
- Нормализация состояния — одна точка, `AppStateNormalizer` (Application): режим, DNS detour, `CloseBehavior`, уровень
  журнала sing-box, пути TUN-приложений (`IPathPolicyPort`), DNS/TUN/proxy-настройки через Domain-политики. Её
  вызывают `SettingsService.UpdateState` (каждая запись), `VpnConnectionService.ConnectAsync` (снимок перед
  запросом к ядру) и `SingBoxVpnEngine` (повторно, при приёме запроса — ядро не доверяет интерфейсу).
- Генератор sing-box нормализованные значения не исправляет, только переводит в конфиг и проверяет то, без чего конфиг
  некорректен (SNI для DoH, rule-set, `tun_apps` без приложений). Значения, производные от Id профиля (имя интерфейса,
  адреса TUN) и «стек по умолчанию», — `TunInterfacePolicy` (Domain).

`SingBoxPort.WriteConfig` определяет наличие IP-условий по структуре `.srs` (`SrsRuleSetInspector`, Infrastructure)
и передаёт набор соответствующих тегов в генератор и `RuleSetRoutingPolicy` (Domain). Политика исключает такие
списки из split DNS, сохраняя маршрутизацию. Чтение структуры не выполняет сопоставление доменов/IP — это остаётся
за sing-box. Метаданные живут только при генерации конфига; новых полей хранения и контракта службы нет.

## Основные сценарии

### Подключение

`MainViewModel.ToggleConnectionAsync` → `ConnectionController.StartAsync` → `VpnConnectionService.ConnectAsync`
(оркестрация) → `IVpnEngine.ConnectAsync` (ядро):

1. Захват `_sessionLock` (один connect/disconnect одновременно), инкремент `_sessionGeneration`.
2. Загрузка профиля и снимка состояния из `AppStateStore`. Снимок нужен только для запроса к ядру и обратно
   целиком не сохраняется — настройки, изменённые за время подключения, не теряются.
3. Нормализация снимка (`AppStateNormalizer`); `ConnectionPolicy.EnsureTunAppsHasTargets`; `RuleSetPolicyValidator.ValidateEnabled`
   (теги, имена файлов, действия); наличие `.srs` на диске — через `IRuleSetFileService.Exists` (Domain файловую систему
   не трогает).
4. TUN без прав администратора и ядро в процессе (`TunRequiresElevatedCaller`) → `InvalidOperationException`
   «Ядро в процессе: для TUN запустите клиент от имени администратора.» (см. «Права для TUN»). С ядром в службе шага нет.
5. Если ядро уже работает — полный disconnect (с восстановлением прокси).
6. `EngineRequestMapper.CreateRequest(profile, state)` → `IVpnEngine.ConnectAsync` (по умолчанию — через канал в
   службу, см. «Служба и транспорт по каналу»). Ядро (`SingBoxVpnEngine`):
   проверка версии контракта и запроса Domain-политиками, нормализация, `ISingBoxPort.WriteConfig` →
   `configs/{profileId}.{mode}.json`; `ValidateConfig` (`sing-box check`); `Start`; ожидание `IsRunning` до 3 с;
   в режиме прокси — проверка, что `127.0.0.1:{LocalMixedPort}` слушает (2 с). Любая ошибка внутри ядра — stop и
   удаление конфига там же, исключение уходит в оркестрацию.
7. Режим прокси: снимок текущих настроек WinINET; включение системного прокси; сразу же `AppStateStore.Update`
   записывает `ProxyWasEnabledByUs = true` и снимок.
8. Ошибка на шаге 7 → `RollbackFailedConnectAsync` (`IVpnEngine.DisconnectAsync`; если прокси включила эта попытка —
   восстановление и сброс флагов).
9. Если за время подключения началась другая сессия (generation изменился) — откат и `OperationCanceledException`.
10. В состоянии меняется только `ActiveProfileId`; режим и профиль запоминаются как текущая сессия в памяти (их отдаёт
    `GetStatus`), поднимается `ConnectionStateChanged(true)`.

`GetStatus()` / `ConnectionController.IsRunning` диск не читают: процесс — `IVpnEngine.GetStatus()` (у in-process ядра —
`ISingBoxPort.IsRunning`), режим и профиль — сессия оркестрации в памяти, а без неё — из статуса ядра
(`EngineStatus`): так перезапущенный интерфейс узнаёт о VPN, поднятом службой (без сессии и без работающего ядра —
`proxy` и `null`).

`ConnectionController.StartAsync` при любом исключении дополнительно вызывает `DisconnectAsync`.

### Отключение и восстановление

`DisconnectCoreAsync` (оркестрация) сначала ждёт успешного `IVpnEngine.DisconnectAsync`. Ядро завершает sing-box и
Xray (`ChildProcess`/`SupervisedProcess`: kill дерева, ожидание выхода; отказ или тайм-аут — исключение, процесс
остаётся под наблюдением). Только после подтверждённой остановки оркестрация сбрасывает сессию, восстанавливает
WinINET (если прокси включали мы), одним `AppStateStore.Update` снимает runtime-флаги и `ActiveProfileId`, затем
`ConnectionStateChanged(false)`. При сбое остановки профиль и флаги прокси сохраняются — можно повторить отключение.
`GetStatus` считает ядро остановленным, только если не бегут ни sing-box, ни Xray. Это проверка завершения процесса,
а не гарантия очистки маршрутов TUN/WFP Windows; механизм принудительной остановки (kill) не менялся.

Неожиданный выход sing-box: раннер поднимает `ProcessExited` → ядро удаляет конфиг, сбрасывает свою сессию и
поднимает `StatusChanged(IsRunning = false)` → оркестрация вызывает `RecoverStaleRuntimeState` (восстановление
прокси, сброс флагов и `ActiveProfileId`, `ConnectionStateChanged(false)`). Тот же `RecoverStaleRuntimeState`
вызывается при старте. Если занят лок ядра или `_sessionLock` оркестрации — идёт собственный connect/disconnect, и
обработчики ничего не делают.

`SingBoxRunner` привязывает процесс к Job Object с `KILL_ON_JOB_CLOSE` (`Windows/ProcessJobScope.cs`): при падении
клиента sing-box завершается вместе с ним.

### Права для TUN

Интерфейс никогда не повышает себя сам (шаг 8, ADR-0001): UAC-перезапуска (`runas`, `--takeover`) нет. С ядром в
службе (по умолчанию) права интерфейсу не нужны: TUN поднимает служба (`IVpnEngine.TunRequiresElevatedCaller = false`).

С ядром в процессе (`NOTHINGVPN_ENGINE=inprocess`, только разработка) sing-box запускается от имени интерфейса, и
TUN требует администратора. Если интерфейс запущен без прав, `VpnConnectionService` до обращения к ядру отклоняет
подключение ошибкой «Ядро в процессе: для TUN запустите клиент от имени администратора.» — она показывается
пользователю, `ConnectionController` откатывает попытку. Разработчик сам запускает клиент от имени администратора
([DEVELOPMENT.md](../DEVELOPMENT.md)). Обновление из такого повышенного клиента отклоняется (см. «Обновления
приложения»).

### Single instance и аргументы командной строки

- Мьютекс `Global\NothingVpn.Desktop.Wpf`, именованный канал `NothingVpn.Desktop.Wpf.pipe` (ACL — только текущий
  пользователь). Второй экземпляр пересылает аргументы построчно и выходит; первый показывает окно и применяет
  `StartupOptions`.
- Аргументы: `--start`, `--mode <proxy|tun|tun_apps>`, `--profile <id>` (также `--key=value`),
  `--smoke-test` (поднять UI и выйти с кодом 0; ошибка пишется в `wpf-smoke-error.txt` рядом с exe).
- Установщик (`AppMutex` в `.iss`) проверяет также мьютекс `Global\NothingVpn.Tray` удалённого WinForms-клиента:
  запущенный старый клиент из per-user установки держит файлы, которые убирает миграция.

### Подписки

`SubscriptionService.RefreshAsync` загружает полный HTTP 200 по HTTPS через `SubscriptionHttpFetcher` (до 4 МиБ,
90 с на запрос, прямой маршрут по умолчанию). `SubscriptionBodyDecoder` читает обычный текст или Base64.
`SubscriptionLinkExtractor` пропускает комментарии и отдельно считает ссылки других протоколов. Первое появление
каждого StableId сохраняется, а дубли считаются пропущенными. Пустой, неполный или некорректный список сохраняет
предыдущие профили. Резкое сокращение списка проверяется второй загрузкой с тем же набором StableId.

`SubscriptionHeadersParser` читает `Subscription-Userinfo`, `Profile-Update-Interval` и `Profile-Title`.
Актуальный результат обновляет только версии своего источника, затем метаданные подписки и при необходимости
выбор профиля. Порядок блокировок и откат описаны в [STORAGE.md](STORAGE.md).
Отмена ручной загрузки и отмена устаревшего запроса не записывают ошибку. Причина отклонения сохраняется в `LastError`.

Автообновление: `SubscriptionRefreshScheduler` проверяет подписки через 5 с после старта и затем каждые 15 минут
(`RefreshAllDueAsync`). Наличие, включение и срок следующего обновления проверяются перед каждой загрузкой.
Сбой одной подписки не останавливает очередь. Ручная загрузка доступна с выключенным автообновлением.

### Обновления приложения

`UpdateViewModel` + `AppUpdateController`: при старте чистится кэш установщиков, записывается установленная версия,
проверка `GET api.github.com/repos/EXTRBXY/vpn/releases/latest` раз в ~23,5 ч (таймер каждые 30 мин). Новая версия
показывается balloon-уведомлением трея один раз на тег. Установка: загрузка `NothingVpnSetup.exe` в
`%TEMP%\NothingVpn\NothingVpnSetup-x.y.z.exe` (allowlist хостов GitHub, проверка финального URL после редиректов) →
`InstallerLaunchService.Prepare` (процесс не повышен, имя и наличие файла; ошибка VPN не трогает) →
`App.ExitThenLaunch`: штатный выход (VPN отключён, мьютекс освобождён), затем `InstallerLaunchService.Launch` —
установщик запускается напрямую (`Process.Start`, `UseShellExecute=false`) с тихими аргументами
(`/SILENT /SP- /SUPPRESSMSGBOXES /CLOSEAPPLICATIONS /NORESTART`). Подробности, выбор порядка и граница безопасности — в
[UPDATE-HANDOFF.md](UPDATE-HANDOFF.md).

Манифест установщика Inno — `asInvoker`; с `PrivilegesRequired=admin` он сам перезапускается с запросом UAC,
останавливает службу, заменяет файлы, запускает службу и снова открывает интерфейс (`runasoriginaluser`).
Появление UAC в тихом режиме проверено вручную на шаге 7в ([SERVICE-INSTALL-CHECKLIST.md](SERVICE-INSTALL-CHECKLIST.md)).
Помощника PowerShell и протокола `READY/COMMIT` с шага 8 нет.

### Настройки

Все чтения и записи `state.json` идут через общий `AppStateStore` (`Application/Services/AppStateStore.cs`):
`Update(Action<AppStateModel>)` — load → изменить → save под одним локом процесса. Записи целого объекта, полученного
раньше, нет: каждый писатель меняет только свои поля в свежей копии.

`SettingsService` — единственная точка, через которую UI меняет `state.json`:

- `UpdateState(Action<AppStateModel>)` — `AppStateStore.Update` + нормализация. Runtime-флаги подключения
  (`ConnectionRuntimeState`: `ProxyWasEnabledByUs`, `PreviousProxySettings`) переносятся из свежей копии, поэтому
  сохранение настроек их изменить не может. Их пишет только `VpnConnectionService`.
- Нормализация (`AppStateNormalizer`) всегда приводит режим, DNS detour (`DnsDetourPolicy`), `CloseBehavior`, уровень
  журнала, пути TUN-приложений, DNS/TUN/proxy-настройки к допустимым значениям.
- `ActiveProfileId` хранит выбор интерфейса. При остановке сессии он переносится в `DisconnectedProfileId`
  до следующей загрузки экрана. Если подписка удаляет последнюю версию выбранного профиля,
  `ProfileSelectionRequired` исключает автоматический выбор первого узла до явного выбора пользователя.
  Если указанный через `--profile` узел отсутствует, клиент не подключает другой сервер. Во время работы VPN экран показывает
  режим и имя текущей сессии из `GetStatus`. Для подхваченной сессии службы имя ищется по Id в уже
  загруженных профилях. Если узел исчез, выводится нейтральное описание.

`SettingsViewModel` редактирует черновик и сохраняет всё одной операцией через `ConnectionSettingsController.Save`
(валидация → `UpdateState` с merge только редактируемых полей). Файлы rule-set, помеченные на удаление, удаляются
только после успешного сохранения.

Черновик разбит по разделам страницы (`ViewModels/Settings/`): `DnsSettingsViewModel`, `TunSettingsViewModel`,
`TunAppsSettingsViewModel`, `RuleSetsSettingsViewModel`, `ProxySettingsViewModel`, `AppBehaviorSettingsViewModel`
(поведение окна и уровень журнала); обновления — `UpdateViewModel`. Каждый раздел загружает свои поля
(`Load(state)`) и отдаёт свою часть черновика (`ToSettings`/`BuildForSave`). Сохраняет только `SettingsViewModel.Save`:
сначала собирает все разделы (ошибка MTU — до любой записи), затем одна запись `UpdateState`, затем удаление файлов
rule-set. Сообщения разделы показывают через `SettingsViewModel` (`ISettingsFeedback`). XAML привязывает каждую
карточку к своему разделу (`DataContext="{Binding Dns}"` и т. д.).

## Потоки и асинхронность

- Сервисы Application не привязаны к UI-потоку (`ConfigureAwait(false)`). События `ConnectionStateChanged` могут
  прийти из пула; `MainViewModel` маршалит их через `Dispatcher.Invoke`.
- Синхронные операции с диском и DPAPI (`AppStateStore.Load/Update`) вызываются в том числе из UI-потока; частый
  опрос статуса (`IsRunning`) диск не трогает.
- `SingBoxRunner.ValidateConfig` синхронно ждёт `sing-box check` (`GetAwaiter().GetResult()`), тайм-аут 2 с.
- Таймеры WPF (`DispatcherTimer`): тема — каждые 15 с только при видимом окне, обновление журнала — каждую
  секунду только при видимой диагностике и сразу при её открытии (снимок
  берётся, только если изменилась `ILogPort.Version`; строка состояния архива — если сменился её текст), проверка обновлений — 30 мин (`UpdateCheckScheduler`),
  подписки — 15 мин (`SubscriptionRefreshScheduler`), встроенные rule-set — 15 мин опроса
  (`BuiltinRuleSetRefreshScheduler`, due по `builtinRuleSetsUpdateIntervalHours`, по умолчанию 24 ч).

## Логирование

`InMemoryLogStore` — кольцевой буфер ≈ 1 МБ, общий для sing-box и UI. Каждая запись проходит `LogRedactor`
(UUID, `vless://`, путь `/sub/…`, `pbk`/`sid`/`uuid`, токены, `Authorization: Bearer`). Уровни — enum `LogLevel`
(Trace…Panic, значения 0..6). `SingBoxRunner` разбирает уровень из строки sing-box и понижает до WARN типичные «connection closed».
Буфер очищается при каждом старте sing-box. Кнопка «Сохранить» записывает текущий снимок в выбранный файл.
Флажок на той же странице включает архив между подключениями (`developer.log` в каталоге журналов, см. STORAGE.md):
по умолчанию выключен, очистка экрана его не стирает, на диск пишет фоновый поток.

Порт `ILogPort` (Application) — то, чем журнал видят сервисы и WPF: `Version` (меняется при записи и очистке; по ней
диагностика понимает, что снимок устарел), `SnapshotText(minLevel)`, `TryGetLatestMessage`, `Append`, `AppendAt`
(время исходной строки; его ставит канал службы), `Clear` и `SetPersistentLogging`. Реализация без архива оставляет
сохранение выключенным.

Диагностика показывает журнал с фильтром минимального уровня (`DiagnosticsViewModel.MinLevel`: «Ошибки»,
«Предупреждения», «Информация» — по умолчанию, «Отладка (всё)» = `Trace`). Фильтр — только вид: в буфере остаются все
записи, выбор живёт до закрытия клиента и в `state.json` не пишется (так было и в WinForms-клиенте; это не настройка,
а способ смотреть журнал, и формат состояния не меняется). «Копировать» берёт видимый текст с фильтром, «Сохранить» —
весь журнал (`FullLogText`). Уровень записей самого sing-box задаётся отдельно, в настройках («Журнал»).

События самого клиента (источники — `Application/Ports/AppLogSources`):

| Источник | Кто пишет | События |
| --- | --- | --- |
| `app` | `App.xaml.cs`, `GlobalExceptionHandler`, `ApplicationServicesFactory` | запуск с версией, выход, необработанные исключения, недоступная служба, ядро в процессе |
| `app/connection` | `VpnConnectionService` | подключено (режим и имя профиля), отключено, ошибки подключения и отключения, включение и восстановление системного прокси, неожиданная остановка ядра, сброс прерванного сеанса, подхват сессии службы |
| `app/subscriptions` | `SubscriptionService`, `SubscriptionRefreshScheduler` | обновление подписки (число добавленных, обновлённых, удалённых профилей), ошибки, итог автообновления |
| `app/rule-sets` | `BuiltinRuleSetUpdateService`, `BuiltinRuleSetRefreshScheduler` | автообновление встроенных `.srs`, ошибки загрузки отдельных списков |
| `app/update` | `UpdateViewModel` | результат проверки, переход на новую версию, загрузка, запуск установщика, ошибки |
| `app/storage` | `StorageHealthService.DrainIssues` | повреждённые файлы данных (только имя файла) |
| `app/ui` | `DiagnosticsViewModel` | сохранение журнала в файл (только имя файла) |

Адрес сервера, UUID и ключи профиля не пишутся вовсе; всё, что пишется, ещё раз проходит `LogRedactor`. События
подписок содержат счётчики и заранее заданные сообщения, поэтому URL и тексты сетевых исключений не пишутся. Таймеры (журнал раз в
секунду, тема) ничего не пишут. Буфер очищается при старте sing-box, поэтому «Подключено» пишется после запуска ядра.

## Обработка исключений

`Platform/GlobalExceptionHandler` подключается к `Application.DispatcherUnhandledException`,
`AppDomain.CurrentDomain.UnhandledException` и `TaskScheduler.UnobservedTaskException`:

- ошибка UI-потока — запись в журнал (Error, с маскированием) и сообщение пользователю, приложение работает дальше;
  ошибка, случившаяся пока сообщение открыто, только записывается;
- `OutOfMemoryException`, `AccessViolationException`, `SEHException`, `InvalidProgramException` и завершающее процесс
  исключение `AppDomain` — фатальные: запись (Fatal) и одна попытка остановить VPN (`IConnectionController.StopAsync`
  через пул, не дольше 5 с), чтобы восстановить системный прокси. Не успел — прокси восстановит
  `RecoverStaleRuntimeState` при следующем старте, sing-box завершит Job Object;
- незамеченная ошибка задачи — запись и `SetObserved`.

`AsyncRelayCommand.Execute` — `async void` поверх `ExecuteAsync`: исключение уходит в SynchronizationContext
диспетчера и попадает в обработчик. Задачи без ожидания с UI-потока запускаются через `task.Forget()` с тем же
эффектом (вместо `_ = task`, где ошибка терялась). Исключения из меню трея (WinForms) перехватывает `TrayIcon` и
передаёт в тот же обработчик.

## Пути и внешние зависимости во время работы

| Что | Где |
| --- | --- |
| Данные пользователя | `%LOCALAPPDATA%\NothingVpn.Tray\` (имя историческое, менять нельзя без миграции) |
| Установка | `%ProgramFiles%\NothingVpn\` (per-machine, шаг 7б; до 0.6.8 — `%LOCALAPPDATA%\Programs\NothingVpn\`, удаляется при установке) |
| Служба | `NothingVpn` (LocalSystem, автозапуск), канал `\\.\pipe\NothingVpn.Service` |
| Данные службы | `%ProgramData%\NothingVpn\` (`configs\`, `rulesets\`), ACL SYSTEM и администраторов |
| `sing-box.exe`, `wintun.dll` | служба — только каталог своего exe; ядро в процессе (`NOTHINGVPN_ENGINE=inprocess`) — рядом с exe, в `bin\`, до 5 родительских каталогов и в каталоге установки; предпочитается каталог, где есть `wintun.dll` |
| Кэш установщика | `%TEMP%\NothingVpn\` |
| Автозапуск | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\NothingVpn` пользователя, запустившего установщик (задача установщика; пишет `--migrate-user-install` от его имени) |

Подробно о файлах данных — [STORAGE.md](STORAGE.md).

## Доменные исключения

Раздел `ExceptionsSettingsViewModel` держит черновик доменов; `SettingsViewModel.Save` передаёт его
в `ConnectionSettingsDraft`, а контроллер сохраняет через общий `ISettingsService.UpdateState`.
`DomainExceptionPolicy` проверяет имена, IDN, уникальность и ограничение числа записей;
`AppStateNormalizer` приводит имена к нижнему регистру и ASCII/Punycode.
`EngineRequestMapper` копирует включённые записи в типизированный запрос; служба повторяет проверку.
Генератор формирует direct-правила и split DNS. Новое подключение применяет сохранённые изменения.


### VLESS XHTTP URI: Encryption и ECH (16.11.2026)

Xray 26.10.31 получает `settings.encryption` без изменения регистра ключей и
`tlsSettings.echConfigList` из статического Base64-параметра `ech`, только если список содержит
конфигурацию `0xfe0d` с непустым `public_name`. Такой профиль выбирает Xray. Список без `public_name`
Xray 26.10.31 отвергает (`contains no valid configs`) и рвёт все соединения, включая DNS через локальный
SOCKS: он остаётся в `extraQuery`, но в конфиг не пишется и движок из‑за него не меняется.
Принудительный sing-box для рабочего ECH отклоняется. Служба повторно проверяет параметры Domain-политикой.
Контракт службы v5 добавляет типизированные `profile.encryption` (по умолчанию `none`) и
`profile.echConfigList`: старый интерфейс/служба отклоняются проверкой версии во избежание
молчаливой потери защиты. Требуется совместное обновление приложения и службы.
На диске используются существующие `encryption` и `extraQuery.ech`; схема хранения прежняя.
Id прежних ссылок с `encryption=none` сохранены; для ранее неподдерживаемого Encryption
к Id добавлен материал encryption перед хешированием. UUID и ключи в журнал не выводятся.
`extra.mode` переносится в типизированный режим XHTTP; `x_padding_bytes` — в `xPaddingBytes`.
Противоречащие значения в query и extra отклоняются. Неизвестные extra по-прежнему отклоняются.


## Кандидат Rust и Slint

Ветка `codex/nothing-desktop` использует [отображаемое имя Connecting Bridge](adr/0004-nothing-brand.md). В [клиенте](../experiments/rust-ui/src/) `library.rs` управляет сессией библиотеки, `library/catalog.rs` формирует представления профилей и подписок, `library/jobs.rs` выполняет операции хранения и синхронизации, `library/preview.rs` изолирует демонстрационные данные и smoke-сценарии. В `desktop.rs` проверка WinINET для активной прокси-сессии предшествует подавлению повторных статусов. Очередь для графика в `telemetry.rs` содержит только последний снимок, а построение модели зависит от видимости главной страницы. См. [BRIDGE-UI.md](BRIDGE-UI.md).
