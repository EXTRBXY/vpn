# Тестирование

Остановка ядра: `SupervisedProcessTests` проверяет сохранение отслеживаемого процесса при отказе остановки,
повторную попытку и отсутствие ложного события внезапного выхода при обычной остановке. Тестовые дочерние
процессы используют только loopback. `SingBoxVpnEngineTests` проверяет отказ остановки sing-box/Xray, сохранение
профиля и повторное отключение; `VpnConnectionServiceTests` — сохранение runtime-флагов прокси при отказе службы.
Эти тесты не воспроизводят реальные ошибки TUN/WFP и не доказывают восстановление сети после сбоя Windows.

## Состав

Rust проверяется [отдельно](../experiments/rust-ui/README.md). `halt_stops_proxy_session_and_restores_wininet` проверяет аварийную остановку сессии прокси и возврат WinINET без настоящего падения процесса. Общий набор
`Golden/service-status-v5.json` используется в `ServiceProtocolTests` и `nothing-vpn-protocol`.
Тест обработки запроса в Rust работает с потоком в памяти, а проверка отказа до записи —
с отдельным тестовым каналом в Windows. Они не требуют установки службы.

Межъязыковые тесты запускаются из корня репозитория при наличии Rust и .NET 10.

```powershell
dotnet test tests/NothingVpn.Application.Tests -c Release -p:RustStorageInterop=true --filter "FullyQualifiedName~RustStorage_Exchanges"
dotnet test tests/NothingVpn.Application.Tests -c Release -p:RustWindowInterop=true --filter "FullyQualifiedName~RustWindow_"
dotnet test tests/NothingVpn.Application.Tests -c Release -p:RustServiceInterop=true --filter "FullyQualifiedName~RustService_"
```

Тест хранилища создаёт образцы всех полей в `%TEMP%\NothingVpn.Tests\<guid>\NothingVpn.Tray` штатными портами .NET.
Cargo запускает пример `interop` под тем же пользователем. Rust проверяет шесть StableId и полный
цикл формирования и разбора ссылок, меняет имена профиля и подписки и настройку. Затем .NET
расшифровывает файлы и резервные копии и повторно читает через порты. Тот же тест передаёт
семь кадров подключения Rust в `ServiceFrameCodec.ReadAsync`, сравнивает каждый запрос с
`EngineRequestMapper.CreateRequest`, включая байты включённых правил, и проверяет кадр отключения.

В [обратном направлении](../experiments/rust-service/ServiceInteropTests.cs) .NET формирует кадры
через `EngineRequestMapper` и `ServiceFrameCodec`. Пример `service_interop` принимает их через stdin,
передаёт в `serve_one` и возвращает ответы через stdout. Проверяются три режима с XHTTP, IDN,
байты правила, отключение и отказ при неверном UUID. Состояние возвращает тестовый обработчик.
Ни канал установленной службы, ни движки не используются.

[Тесты команд](../experiments/rust-service/src/command_tests.rs) проверяют обе версии в запросе,
поля профиля, выбор движка, домены, TUN, DNS, правила, границы 8/16/24 МиБ и ошибки без секретов.
Время Tokio в тесте зависшего чтения тела и записи ответа продвигается виртуально.

[Тесты генератора Rust](../experiments/rust-service/src/config/tests.rs) сравнивают всю матрицу из 28
golden-файлов .NET, проверяют SRS на известных компилированных образцах, имена rule-set и порядок
правил, внешний SOCKS и XHTTP/XMUX. Отдельная консольная [межъязыковая проверка](../experiments/rust-service/config-interop/Program.cs)
не требует WPF и запускается на Windows или Linux:

```sh
cargo test --manifest-path experiments/Cargo.toml --release --locked -p nothing-vpn-service -p nothing-vpn-domain -p nothing-vpn-protocol
dotnet run --project experiments/rust-service/config-interop/ConfigInterop.csproj -c Release
```

Она подключает исходные генераторы и политики .NET, сравнивает каждый JSON с результатом
`config_interop` на 168 синтетических сценариях, включая все режимы, detour/strict, SRS, исключения,
REALITY, WS, gRPC, XHTTP, XMUX и ECH/Encryption. На Linux стек Windows задаётся явно. Golden-файлы
сохраняют проверку стека по умолчанию для Windows. Файлы создаются только во временном каталоге теста.
Эти проверки не запускают движки и не являются приёмкой сетевого поведения.

[Runtime](../experiments/rust-service/src/runtime/tests.rs) проверяется с поддельными процессами,
управляемым временем и временными каталогами. Проверяются команды v5, три режима, порядок check/run,
смерть любого движка, тайм-аут, занятый чужим процессом порт, откат, неуспешная остановка с повтором,
ошибка очистки и отказ от symlink. [Вывод процесса](../experiments/rust-service/src/runtime/output.rs)
проверяет маскирование секретов, уровни, обрезку длинных строк и предел очереди.
Отдельный workflow [Rust migration (Windows)](../.github/workflows/rust-migration.yml) запускается
при изменениях в ветке `codex/rust-migration`, проверяет форматирование, Clippy, указанные Rust-тесты
и ConfigInterop на Windows. У него нет прав на запись, сборку установщика или публикацию релиза.

На Windows дополнительно [нативные тесты](../experiments/rust-service/src/runtime/windows.rs)
проверяют Job Object с потомком, вывод и PID listener; тест открытого конфига проверяет отказ очистки
до закрытия handle и повтор. Никаких изменений WinINET, TUN, регистрации SCM или установки.

[Тесты хоста](../experiments/rust-service/src/host/tests.rs) проверяют переподключение и статус, историю
журнала, bounded queue, асинхронный ответ без блокирования чтения, отказ несовместимой версии,
сообщение об аварии и остановку worker. Нативные тесты проверяют ACL, первый экземпляр канала,
повторное использование pipe и миграцию на временном каталоге с поддельным реестром.
В GitHub-hosted Windows CI отдельный smoke [host-smoke.ps1](../experiments/rust-service/host-smoke.ps1)
создаёт временную службу только если установки не существует, запускает настоящий WPF-клиент
[HostInterop](../experiments/rust-service/host-interop/Program.cs), затем клиент общего Rust протокола.
Исполняемые файлы движков — инертные пустые заглушки; команды `connect` не посылаются.
Служба останавливается и запускается заново, затем удаляется. Публичный workflow не трогает ПК
владельца или рабочую установку. Сборка Slint дополнительно проверяется через cargo check.

Два [теста канала окна](../experiments/rust-ui/WindowInteropTests.cs) соединяют WPF `SingleInstance`
с Rust-модулем `instance.rs` в отдельном процессе. В обоих направлениях проверяются выбор основного
экземпляра и передача UTF-8, включая пустой аргумент. У каждого теста свой мьютекс и канал с GUID.
При обычной сборке эти проверки отключены, поэтому сборка WPF не требует Cargo.

`experiments/rust-storage/tests/library.rs` проверяет повреждённые ссылки, импорт пачкой, выбор
движка, сокращение подписки, замену запросов, отмену и откат при сбое третьего файла.
Smoke-тест Slint исполняет команды редактора на отдельном каталоге с тестовым мьютексом.
Затем он проверяет подключение через `--start`, защиту от повторного нажатия, скрытие и возврат окна
по пустому запросу второго экземпляра, команды трея и сохранение режима.
Флаг `--smoke-test --test-tray` дополнительно создаёт временный значок Windows.
Служба и WinINET подменены в обоих вариантах. [Тесты сессии](../experiments/rust-ui/src/session_tests.rs)
проверяют подхват подключения, частичную запись прокси, повтор восстановления, потерю канала и остановку.

Тесты архива проверяют маркер WPF, повторное открытие, время UTC, ротацию по числу байтов,
завершение записи очереди и отказ файловой системы. Тесты поиска используют временные файлы
и созданный через COM ярлык. Smoke-тест Slint проверяет включение архива, маскирование,
очистку и отключение записи в отдельном каталоге. В настройках он отменяет и повторяет
поиск на синтетических данных, фильтрует результат по названию и пути, добавляет программу
в черновик и проверяет, что на диске она появляется только после общего сохранения.

В тестах Rust проверяются совместное сохранение настроек и фоновых полей, отклонение неверных
черновиков, удаление копии .srs после успешной записи и расписание обновлений. Проверка журнала
использует поток в памяти с событием до ответа на подписку. Проверки установщика используют
синтетический JSON и временный файл. Они проверяют запрет перезаписи подготовленного файла
и очистку при отказе выхода, не запускают процессы установки. В smoke-тесте Slint
отрисовываются все разделы, выполняются сохранение, отмена и попытка записать неверный MTU.

Один проект `tests/NothingVpn.Application.Tests` (xUnit 2.5, `net10.0-windows`, `UseWPF` + `UseWindowsForms`).
Несмотря на имя, он покрывает все слои и ссылается на все проекты, включая `NothingVpn.Desktop.Wpf`.
`InternalsVisibleTo` открывает тестам internal-типы Infrastructure (`SingBoxConfigGenerator`, `VlessLinkParser`,
`DpapiJsonFile`, `AppPaths`, …).

Состояние на 02.11.2026 (движок Xray, ADR-0002): 534 теста, все проходят, пропущенных нет. Для Xray добавлены
`XrayEnginePolicyTests`, `XhttpLinkParserTests`, `XrayConfigGeneratorTests`, `ProfileEngineSelectionTests` и
сценарии внешнего движка в `SingBoxVpnEngineTests`. На шаге 9 добавлены тесты событий
журнала и маскирования (`VpnConnectionServiceTests`, `SubscriptionServiceSyncTests`, `UpdateViewModelTests`,
`StorageHealthServiceTests`) и фильтра уровня в «Диагностике» (`WpfSettingsBindingTests`); удалены тесты методов,
которые вызывал только WinForms-клиент (`ConnectionScreenController.Save`, `MarkDownloaded`,
`MarkBuiltinFilesRemoved`, `AddAndSave`/`RemoveAndSave`). Сборка Release — без предупреждений.

| Область | Файлы |
| --- | --- |
| Domain-политики | `DomainPoliciesTests`, `XrayEnginePolicyTests` (выбор движка, XHTTP, XMUX), `SemanticVersionPolicyTests`, `InstallerFilePolicyTests`, `SubscriptionBodyDecoderTests`, `SubscriptionUserinfoParserTests`, `AppCloseBehaviorTests` |
| Генерация sing-box и Xray | `SingBoxConfigGeneratorTests`, `SecurityRegressionTests`, `XrayConfigGeneratorTests` (конфиг Xray; socks-выход sing-box и исключения Xray из TUN) |
| Use-case сервисы | `VpnConnectionServiceTests` (оркестрация вместе с настоящим `SingBoxVpnEngine` поверх поддельного sing-box; TUN без прав с ядром в процессе — ошибка без запуска; с поддельным ядром службы — TUN без UAC, перезапуск интерфейса при работающей в службе сессии, остановка службы), `SubscriptionServiceSyncTests`, `StorageHealthServiceTests` (события журнала клиента: подключение, подписки, хранилище — без адреса сервера, UUID, ключей и адреса подписки) |
| Ядро и его контракт | `SingBoxVpnEngineTests` (версия контракта, валидация и нормализация запроса, откат при сбое запуска и порта, выход процесса; внешний движок: порядок запуска, отсутствие движка, выход любого процесса останавливает оба), `EngineContractTests` (JSON-roundtrip запроса и статуса, контракт v4 — rule-set содержимым в base64, поля XHTTP и доменные исключения, конфиг из запроса = конфиг из состояния на матрице эталонов) |
| Служба и канал | `ServiceProtocolTests` (кадр с длиной и JSON, версия, пределы кадра и rule-set, обрезанные и некорректные кадры, тайм-аут тела), `ServiceChannelTests` (сервер и клиент канала в одном процессе с поддельным sing-box: connect/disconnect/статус/журнал, ошибки ядра, старая версия клиента, обрыв и переподключение, rule-set содержимым в каталог службы, конфиг службы ≠ in-process только путями rule-set, отказ проверки сервера без отправки данных, ACL канала и каталога данных, `FILE_FLAG_FIRST_PIPE_INSTANCE`, поиск sing-box службой, выбор реализации ядра) |
| Установка | `LegacyUserInstallMigrationTests` (удаление старой per-user копии без каталога данных и посторонних файлов, перенос автозапуска; каталог данных службы, созданный заранее пользователем, заменяется) — реестр подменён, файлы во временном каталоге |
| Presentation-контроллеры | `Connection*ControllerTests`, `ConnectionViewStateFactoryTests`, `ProfileManagementControllerTests`, `SubscriptionManagementControllerTests`, `RuleSetManagementControllerTests`, `TunAppsControllerTests`, `AppUpdateControllerTests` |
| Infrastructure | `DpapiJsonFileTests`, `ProfileParserPortTests`, `RuleSetFileServiceTests`, `SubscriptionHttpFetcherTests`, `XhttpLinkParserTests`, `ProfileEngineSelectionTests`, `ChildProcessTests`, `ProcessJobScopeTests`, `InstallerUpdateServiceTests`, `InstallerLaunchServiceTests` (отказ в повышенном процессе без запуска, прямой запуск без ShellExecute с тихими аргументами, имя файла установщика, пути с метасимволами — данные, без переменных `NOTHINGVPN_*`) |
| WPF | `SettingsViewModelTests` (реальные контроллеры, изолированное хранилище; разделы настроек и одно сохранение), `UpdateViewModelTests` (в том числе порядок обновления: проверки до выхода, запуск установщика — только после выхода), `WpfSettingsBindingTests` (настоящие контролы на STA-потоке, в том числе фильтр уровня журнала в «Диагностике»), `AsyncRelayCommandTests`, `GlobalExceptionHandlerTests` (журнал с маскированием, сообщение, аварийная остановка VPN — без настоящего падения процесса) |
| Архитектура | `WpfLayerBoundaryTests` — сборка WPF не ссылается на Infrastructure вне `Composition/` (сигнатуры, IL методов, XAML) |
| Характеризационные | `SingBoxConfigGoldenTests` (эталоны в `Golden/SingBox`), `StorageRoundtripTests`, `StorageFormatCompatibilityTests`, `VlessStableIdTests` |
| Согласованность подписок | `SubscriptionStorageTransactionTests` проверяет обновление и удаление при блокировке файлов Windows, повторное открытие, откат скрытых версий, выбора и метаданных, успешную повторную попытку. `ProfileEngineSelectionTests` проверяет совпадения ручного и подписных источников. |

Фейки объявлены внутри каждого тестового класса (`private sealed class Fake…`); общей библиотеки тестовых двойников
нет. Фейки `ISettingsService` обязаны реализовать `UpdateState` (default-реализации в интерфейсе нет). Тесты гонок
состояния — `VpnConnectionServiceTests` (сохранение настроек во время подключения, защита runtime-флагов, `GetStatus`
без чтения стора, откат при сбое sing-box и WinINET, восстановление прокси после выхода процесса) и
`SettingsServiceTests`.

## Запуск

```powershell
.\build\Build.ps1 -Target Test        # restore + build + тесты + WPF smoke-test
dotnet test NothingVpn.sln -c Release  # только тесты
dotnet test NothingVpn.sln -c Release --no-build --filter "FullyQualifiedName~SingBoxConfigGenerator"
```

TRX-результаты `Build.ps1` кладёт в `artifacts/test-results/`.

### WPF smoke-test

`Build.ps1 -Target Test` после тестов запускает `NothingVpn.Desktop.Wpf.exe --smoke-test`: приложение проходит
полный `OnStartup` (композиция, окно, трей) и выходит с кодом 0. Ошибка пишется в `wpf-smoke-error.txt` рядом с exe.

Smoke-test работает с **настоящим** каталогом данных `%LOCALAPPDATA%\NothingVpn.Tray` текущего пользователя и
вызывает `RecoverStaleRuntimeState` (может восстановить системный прокси). На машине разработчика это нормально,
но учитывайте при запуске на рабочем профиле. Клиент при старте до 3 с ищет службу; в CI её нет — это
предупреждение в журнале, а не ошибка smoke-test.

## Что не покрыто автоматически

- Реальный запуск sing-box и прохождение трафика (proxy, TUN, TUN по приложениям).
- Установщик (`NothingVpn.iss`: регистрация, остановка и удаление службы, миграция со старой установки,
  `runasoriginaluser`), запуск службы Windows, канал от настоящей службы LocalSystem (положительный путь проверки
  сервера подменяется в тестах; отказ для сервера от имени пользователя проверяется настоящей проверкой), реальная
  установка обновления и UAC установщика в тихом режиме. Ручная проверка —
  [SERVICE-INSTALL-CHECKLIST.md](SERVICE-INSTALL-CHECKLIST.md). CI компилирует установщик только в workflow Release.
- Запуск настоящего установщика обновления из интерфейса (выход, UAC, перезапуск интерфейса) — раздел 7 чек-листа.
- `WinInetProxyController` (пишет в реестр текущего пользователя).
- Провайдеры поиска установленных/запущенных приложений.
- Физический значок в трее, пересылка между двумя полноценными окнами на рабочем ПК, тема, таймеры подписок и обновлений.
- Подключение глобального обработчика исключений к настоящим событиям WPF/`AppDomain` (сам обработчик покрыт).

Для этого есть ручной чек-лист: [UI-REGRESSION-CHECKLIST.md](UI-REGRESSION-CHECKLIST.md).

## Характеризационные тесты

Фиксируют текущее поведение перед рефакторингом. Если такой тест упал, изменилось поведение, видимое пользователю,
или формат данных на диске. Это либо ошибка, либо осознанное решение, которому нужна миграция.

- `SingBoxConfigGoldenTests` — итоговый JSON sing-box целиком: каждый режим × DoH/system × detour × с rule-set и
  без, плюс профили tls+ws и grpc без TLS. Состояние проходит `AppStateNormalizer`, как при подключении. Эталоны лежат в `Golden/SingBox/`. Чтобы осознанно их обновить,
  запустите тесты с `NOTHINGVPN_UPDATE_GOLDEN=1` и проверьте изменения в diff.
- `StorageRoundtripTests` — каждое поле `AppStateModel`/`VpnProfile`/`SubscriptionModel` проходит через порт и
  DPAPI-файл без потерь. Падает, если новое поле не заполнено в тесте, не сохраняется или (для подписок) не проброшено
  через `SubscriptionRecord`. Также требует `[JsonPropertyName]` на каждом свойстве моделей, которые сериализуются
  напрямую, и совпадения набора полей `SubscriptionModel` и `SubscriptionRecord`.
- `StorageFormatCompatibilityTests` — JSON текущей схемы (зашифрованный и legacy-открытый) читается с ожидаемыми
  значениями, значения по умолчанию для отсутствующих полей, имена полей в сохранённых файлах.
- `VlessStableIdTests` — Id профилей на эталонных ссылках.

Рядом с ними — `SettingValueSerializationTests`: enum-поля state.json пишутся прежними строками, а неизвестные, битые
или не-строковые значения читаются как значения по умолчанию, не ломая остальной файл.

Доменные исключения: `DomainExceptionTests` — нормализация и валидация, приоритет direct над `.srs`, QUIC/IPv6 и приложениями, split DNS во всех режимах, отключённые записи и атомарное сохранение; `WpfSettingsBindingTests` — ввод, флажки и удаление в представлении; `SingBoxVpnEngineTests` — повторная проверка службой. Хранение покрыто `StorageRoundtripTests` и `StorageFormatCompatibilityTests`.

Split DNS по содержимому `.srs`: `RuleSetDnsTests` использует маленькие списки, скомпилированные sing-box 1.13.21,
без зависимости тестового запуска от exe. Проверяются домены, IPv4/IPv6, смешанные и вложенные логические правила,
AdGuard, остальные поля SRS и повреждённые данные. Генерация через настоящий `SingBoxPort` проверяется для всех
трёх режимов с выходом sing-box/Xray, с обманчивыми именами (`geoip-*` для доменов и `geosite-*` для IP), а также
после переименования файлов хранилищем службы. IP-списки сохраняются в маршрутизации, доменный split DNS и ручные
исключения работают; отключённые/block-списки и системный DNS не запускают анализ для split DNS.

## VLESS Encryption и ECH

ECH без `public_name` не выбирает Xray и не попадает в `echConfigList` (`VlessSecurityPolicy.IsAcceptableEchConfigList`).

`AdvancedVlessLinkTests` проверяет импорт XHTTP, extra.mode, alias padding, конфликты,
сохранение регистра ключей, Id и экспорт, выбор движка, JSON-контракт и конфиг Xray.
`ServiceChannelTests.Connect_EncryptionAndEchReachXrayThroughServicePipe` проверяет передачу
параметров через настоящий канал до генератора Xray; `SingBoxVpnEngineTests` — повторную
валидацию параметров службой до записи конфига. Тестовые ключи синтетические.

## Передача доменных исключений службе

`ServiceChannelTests.Connect_HitmosException_ReachesServiceWithoutRuleSetFiles` воспроизводит путь
`PipeVpnEngine` → настоящий named pipe → `ServicePipeServer` → `SingBoxVpnEngine` без `.srs`.
Регрессия: при пересборке запроса в `WithRuleSetContent` терялось поле `DomainExceptions`, поэтому служба
получала пустой список несмотря на сохранённые настройки UI.
`Connect_DomainExceptionsProduceDirectRouteAndDnsAfterPipeTransfer` проверяет конфиг из принятого службой
состояния: три режима, оба режима DNS, точное имя/поддомены, с `.srs` и без него. Проверяются исключение
отключённых записей, приоритет direct над block-списком и split DNS для DoH.
