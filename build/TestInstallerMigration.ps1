[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:NOTHINGVPN_CI_HOSTED -ne 'github-hosted') {
    throw 'Installer smoke is only permitted on an isolated GitHub-hosted runner.'
}
$root = Split-Path -Parent $PSScriptRoot
$installed = Join-Path $env:ProgramFiles 'NothingVpn'
$serviceData = Join-Path $env:ProgramData 'NothingVpn'
$userData = Join-Path $env:LOCALAPPDATA 'NothingVpn.Tray'
$legacy = Join-Path $env:LOCALAPPDATA 'Programs\NothingVpn'
$uninstallKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{A2D610D2-2A69-4D7A-9B06-6C0B4E5F5C87}_is1'
foreach ($path in @($installed, $serviceData, $userData, $legacy, $uninstallKey)) {
    if (Test-Path -LiteralPath $path) { throw "Preexisting NothingVpn path: $path" }
}
if (Get-Service -Name NothingVpn -ErrorAction SilentlyContinue) { throw 'Preexisting NothingVpn service' }

$fixedVersion = ([xml](Get-Content -LiteralPath (Join-Path $root 'Directory.Build.props') -Raw)).Project.PropertyGroup.Version.Trim()
$dotnet = Join-Path $root 'artifacts'
$rust = Join-Path $dotnet 'rust-preview'
$marker = Join-Path $userData 'migration-smoke-marker.txt'
$expectedMarker = [Guid]::NewGuid().ToString()
$logs = Join-Path $dotnet 'installer-smoke-logs'
New-Item -ItemType Directory -Path $logs, $userData | Out-Null
Set-Content -LiteralPath $marker -Value $expectedMarker -NoNewline
$proxy = Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
$proxyKeys = @('ProxyEnable', 'ProxyServer', 'ProxyOverride', 'AutoConfigURL')

function Assert-UserState {
    if ((Get-Content -LiteralPath $marker -Raw) -cne $expectedMarker) { throw 'User data changed' }
    $now = Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
    foreach ($key in $proxyKeys) {
        if ($now.$key -cne $proxy.$key) { throw "Proxy changed: $key" }
    }
}

function Assert-DesktopIdentity {
    param([bool]$IsRust, [string]$PreservedLink = '')
    $brand = if ($IsRust) { 'Connecting Bridge' } else { 'Nothing VPN' }
    $programs = [Environment]::GetFolderPath('CommonPrograms')
    $desktop = [Environment]::GetFolderPath('CommonDesktopDirectory')
    $client = Join-Path $installed 'NothingVpn.Desktop.Wpf.exe'
    $installedGroup = Get-ItemPropertyValue -LiteralPath $uninstallKey -Name 'Inno Setup: Icon Group'
    if ($installedGroup -cne $brand) { throw "Unexpected Inno shortcut group: $installedGroup" }
    $shell = New-Object -ComObject WScript.Shell
    foreach ($link in @((Join-Path $programs "$brand\$brand.lnk"), (Join-Path $desktop "$brand.lnk"))) {
        if (-not (Test-Path -LiteralPath $link) -or $shell.CreateShortcut($link).TargetPath -ne $client) {
            throw "Wrong shortcut or target: $link"
        }
    }
    $uninstallLink = Join-Path $programs "$brand\Uninstall $brand.lnk"
    if (-not (Test-Path -LiteralPath $uninstallLink) -or $shell.CreateShortcut($uninstallLink).TargetPath -ne (Join-Path $installed 'unins000.exe')) {
        throw "Wrong uninstall shortcut or target: $uninstallLink"
    }
    foreach ($old in @('Nothing VPN', 'nothing', 'Connecting Bridge')) {
        if ($old -eq $brand) { continue }
        foreach ($link in @((Join-Path $programs "$old\$old.lnk"), (Join-Path $desktop "$old.lnk"), (Join-Path $programs "$old\Uninstall $old.lnk"))) {
            if ($link -ne $PreservedLink -and (Test-Path -LiteralPath $link)) { throw "Duplicate shortcut: $link" }
        }
    }
    if ((Get-Service -Name NothingVpn).DisplayName -cne $brand) { throw 'Incorrect service display name' }
    $command = Get-ItemPropertyValue -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name NothingVpn
    if ($command -ne ('"' + $client + '"')) { throw 'Incorrect autorun command' }
    if ($IsRust) {
        $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($client)
        if ($info.FileDescription -cne $brand -or $info.ProductName -cne $brand) { throw 'Incorrect Rust desktop name' }
        $serviceInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $installed 'NothingVpn.Service.exe'))
        if ($serviceInfo.FileDescription -cne "$brand Service" -or $serviceInfo.ProductName -cne $brand) { throw 'Incorrect Rust service name' }
        $notices = @{
            'Lucide-LICENSE.txt' = 'experiments/rust-ui/assets/icons/LICENSE'
            'IBM-Plex-Sans-OFL.txt' = 'experiments/rust-ui/src/fonts/IBM-Plex-Sans-OFL.txt'
            'DM-Mono-OFL.txt' = 'experiments/rust-ui/src/fonts/DM-Mono-OFL.txt'
        }
        foreach ($name in $notices.Keys) {
            $actual = Join-Path $installed $name
            $expected = Join-Path $root $notices[$name]
            if (-not (Test-Path -LiteralPath $actual) -or (Get-FileHash -LiteralPath $actual).Hash -cne (Get-FileHash -LiteralPath $expected).Hash) {
                throw "Missing or incorrect UI license: $name"
            }
        }
    }
}

function Install-And-Check {
    param([string]$Artifacts, [string]$Label, [string]$PreservedLink = '')
    $setup = Join-Path $Artifacts 'installer\NothingVpnSetup.exe'
    $expectedHash = ((Get-Content -LiteralPath ($setup + '.sha256') -Raw) -split '\s+')[0]
    if ((Get-FileHash -LiteralPath $setup).Hash.ToLowerInvariant() -cne $expectedHash) { throw "Bad installer checksum for $Label" }
    $log = Join-Path $logs "$Label.log"
    $tasks = if ($Label -eq 'dotnet-baseline') { '/TASKS="desktopicon,autorun"' } else { '/TASKS="desktopicon"' }
    $process = Start-Process -FilePath $setup -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/SP-', '/NORESTART', '/NORUNCLIENT', $tasks, "/LOG=`"$log`"") -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "Installer $Label failed: $($process.ExitCode)" }
    $svc = Get-Service -Name NothingVpn
    $svc.WaitForStatus('Running', [TimeSpan]::FromSeconds(60))
    $cim = Get-CimInstance Win32_Service -Filter "Name='NothingVpn'"
    if ($cim.StartName -ne 'LocalSystem' -or $cim.PathName -ne ('"' + (Join-Path $installed 'NothingVpn.Service.exe') + '"') -or $cim.StartMode -ne 'Auto') {
        throw 'SCM identity or path changed'
    }
    $uninstall = Get-ItemProperty -LiteralPath $uninstallKey
    if ($uninstall.DisplayVersion -ne $fixedVersion) { throw "Inno product version changed: $($uninstall.DisplayVersion)" }
    foreach ($name in @('NothingVpn.Desktop.Wpf.exe', 'NothingVpn.Service.exe', 'sing-box.exe', 'xray.exe', 'xray-LICENSE.txt', 'wintun.dll')) {
        $from = Join-Path $Artifacts "publish\win-x64\$name"
        $to = Join-Path $installed $name
        if ((Get-FileHash -LiteralPath $from).Hash -cne (Get-FileHash -LiteralPath $to).Hash) {
            throw "Wrong installed contents: $name ($Label)"
        }
    }
    # Both clients authenticate the installed SCM pipe. No real VPN or internet route changes.
    dotnet run --project (Join-Path $root 'experiments/rust-service/host-interop/HostInterop.csproj') -c Release
    if ($LASTEXITCODE -ne 0) { throw "WPF IPC failure ($Label)" }
    cargo run --manifest-path (Join-Path $root 'experiments/Cargo.toml') --release --locked --target x86_64-pc-windows-msvc -p nothing-vpn-service --example service_status
    if ($LASTEXITCODE -ne 0) { throw "Rust IPC failure ($Label)" }
    Assert-DesktopIdentity -IsRust ($Artifacts -eq $rust) -PreservedLink $PreservedLink
    Assert-UserState
    Write-Host "$Label installed: stable SCM identity, expected binaries, IPC, user marker and WinINET verified."
}

try {
    Install-And-Check $dotnet 'dotnet-baseline'
    Install-And-Check $rust 'rust-upgrade'
    # Reproduce an earlier Rust upgrade that left the old shortcuts behind.
    $programs = [Environment]::GetFolderPath('CommonPrograms')
    $desktop = [Environment]::GetFolderPath('CommonDesktopDirectory')
    foreach ($old in @('Nothing VPN', 'nothing')) {
        $oldGroup = Join-Path $programs $old
        New-Item -ItemType Directory -Force -Path $oldGroup | Out-Null
        Copy-Item -LiteralPath (Join-Path $programs 'Connecting Bridge\Connecting Bridge.lnk') -Destination (Join-Path $oldGroup "$old.lnk")
        Copy-Item -LiteralPath (Join-Path $programs 'Connecting Bridge\Uninstall Connecting Bridge.lnk') -Destination (Join-Path $oldGroup "Uninstall $old.lnk")
        Copy-Item -LiteralPath (Join-Path $desktop 'Connecting Bridge.lnk') -Destination (Join-Path $desktop "$old.lnk")
    }
    $customLink = Join-Path $programs 'Nothing VPN\Custom.lnk'
    Copy-Item -LiteralPath (Join-Path $desktop 'Connecting Bridge.lnk') -Destination $customLink
    # An old-looking shortcut with extra arguments belongs to the user, not the installer.
    $modifiedDesktop = Join-Path $desktop 'Nothing VPN.lnk'
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($modifiedDesktop)
    $shortcut.Arguments = '--start'
    $shortcut.Save()
    $originalHash = (Get-FileHash -LiteralPath $modifiedDesktop).Hash
    Install-And-Check $rust 'rust-repair' -PreservedLink $modifiedDesktop
    if (-not (Test-Path -LiteralPath $customLink)) { throw 'Removed a custom shortcut' }
    if (-not (Test-Path -LiteralPath $modifiedDesktop) -or
        (Get-FileHash -LiteralPath $modifiedDesktop).Hash -cne $originalHash) {
        throw 'Modified a user-owned shortcut'
    }
    # The fixture occupies the standard .NET shortcut location; remove it only on this disposable runner.
    Remove-Item -LiteralPath $modifiedDesktop
    Install-And-Check $dotnet 'dotnet-rollback'
    $uninstaller = Join-Path $installed 'unins000.exe'
    $uninstall = Start-Process -FilePath $uninstaller -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$(Join-Path $logs 'uninstall.log')`"") -PassThru -Wait
    if ($uninstall.ExitCode -ne 0) { throw "Uninstall failed: $($uninstall.ExitCode)" }
    if (Get-Service -Name NothingVpn -ErrorAction SilentlyContinue) { throw 'Service left after uninstall' }
    if (Test-Path -LiteralPath $uninstallKey) { throw 'Uninstall record left behind' }
    Write-Host 'Installer migration and rollback smoke passed.'
} catch {
    & sc.exe query NothingVpn | Out-Host
    throw
}
# On failure leave VM state/logs for CI; no manual deletion of running service files.
