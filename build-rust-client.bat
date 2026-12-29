@echo off
setlocal EnableExtensions
cd /d "%~dp0"

echo Сборка Rust-клиента Connecting Bridge...
echo.

where cargo >nul 2>&1
if errorlevel 1 (
    echo Не найден cargo. Установите Rust и повторите сборку.
    goto error
)

where rustc >nul 2>&1
if errorlevel 1 (
    echo Не найден rustc. Установите Rust и повторите сборку.
    goto error
)

set "HOST="
for /f "tokens=2 delims=:" %%A in ('rustc -vV ^| findstr /b /c:"host:"') do set "HOST=%%A"
set "HOST=%HOST: =%"

set "MANIFEST=%~dp0experiments\Cargo.toml"
set "TARGET_DIR=%~dp0experiments\target"
set "EXE="

if /i "%HOST%"=="x86_64-pc-windows-gnu" (
    where gcc >nul 2>&1
    if errorlevel 1 (
        echo Для GNU Rust нужен MinGW: в PATH должны быть gcc, dlltool и as.
        goto error
    )
    echo Toolchain: GNU
    cargo build --manifest-path "%MANIFEST%" --release --locked --target-dir "%TARGET_DIR%" -p nothing-vpn-preview
    if errorlevel 1 goto error
    set "EXE=%TARGET_DIR%\release\nothing-vpn-preview.exe"
) else if /i "%HOST%"=="x86_64-pc-windows-msvc" (
    echo Toolchain: MSVC
    cargo build --manifest-path "%MANIFEST%" --release --locked --target-dir "%TARGET_DIR%" --target x86_64-pc-windows-msvc -p nothing-vpn-preview
    if errorlevel 1 goto error
    set "EXE=%TARGET_DIR%\x86_64-pc-windows-msvc\release\nothing-vpn-preview.exe"
) else (
    echo Неподдерживаемый Rust host: %HOST%
    echo Нужен x86_64-pc-windows-gnu или x86_64-pc-windows-msvc.
    goto error
)

if not exist "%EXE%" (
    echo Сборка завершилась, но файл клиента не найден:
    echo %EXE%
    goto error
)

echo.
echo Клиент готов:
echo %EXE%
echo.
echo Перед запуском завершите WPF через «Выход» в трее.
echo Обычный запуск открывает реальные данные пользователя.
echo Для просмотра без VPN: "%EXE%" --demo
echo.
explorer /select,"%EXE%"
pause
exit /b 0

:error
echo.
echo Сборка Rust-клиента не удалась.
pause
exit /b 1
