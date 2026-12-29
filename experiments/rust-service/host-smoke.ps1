$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:NOTHINGVPN_CI_HOSTED -ne 'github-hosted') {
    throw 'SCM smoke is only permitted on an isolated GitHub-hosted runner.'
}
$install = Join-Path $env:ProgramFiles 'NothingVpn'
$data = Join-Path $env:ProgramData 'NothingVpn'
$service = 'NothingVpn'
if ((Test-Path -LiteralPath $install) -or (Test-Path -LiteralPath $data) -or (Get-Service -Name $service -ErrorAction SilentlyContinue)) {
    throw 'Preexisting NothingVpn installation: refuse to modify it.'
}
$created = $false
$registered = $false
$started = $false
try {
    cargo build --manifest-path experiments/Cargo.toml --release --locked -p nothing-vpn-service --bin nothing-vpn-service
    if ($LASTEXITCODE -ne 0) { throw 'Service build failed' }
    New-Item -ItemType Directory -Path $install | Out-Null
    $created = $true
    $exe = Join-Path $install 'NothingVpn.Service.exe'
    Copy-Item -LiteralPath 'experiments/target/release/nothing-vpn-service.exe' -Destination $exe
    # Guard checks the expected assets; no connect request ever uses these inert files.
    foreach ($asset in @('sing-box.exe','xray.exe','wintun.dll')) {
        New-Item -ItemType File -Path (Join-Path $install $asset) | Out-Null
    }
    # Assign trusted owner to new test files without touching inherited Program Files permissions.
    & icacls.exe $install /setowner '*S-1-5-32-544' /T /C
    if ($LASTEXITCODE -ne 0) { throw 'Set trusted test owner failed' }
    New-Service -Name $service -BinaryPathName ('"' + $exe + '"') -StartupType Manual | Out-Null
    $registered = $true
    Start-Service -Name $service
    $started = $true
    (Get-Service -Name $service).WaitForStatus('Running', [TimeSpan]::FromSeconds(30))
    dotnet run --project experiments/rust-service/host-interop/HostInterop.csproj -c Release
    if ($LASTEXITCODE -ne 0) { throw 'WPF client verification failed' }
    cargo run --manifest-path experiments/Cargo.toml --release --locked -p nothing-vpn-service --example service_status
    if ($LASTEXITCODE -ne 0) { throw 'Rust client verification failed' }
    Stop-Service -Name $service
    (Get-Service -Name $service).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(60))
    $started = $false
    Start-Service -Name $service
    $started = $true
    (Get-Service -Name $service).WaitForStatus('Running', [TimeSpan]::FromSeconds(30))
    cargo run --manifest-path experiments/Cargo.toml --release --locked -p nothing-vpn-service --example service_status
    if ($LASTEXITCODE -ne 0) { throw 'Service restart verification failed' }
} catch {
    if ($registered) { & sc.exe query $service | Out-Host }
    throw
} finally {
    # Never remove a running service's files. The hosted VM is discarded if stop fails.
    if ($registered) {
        $current = Get-Service -Name $service -ErrorAction SilentlyContinue
        if ($current -and $current.Status -ne 'Stopped') {
            Stop-Service -Name $service -ErrorAction SilentlyContinue
            $current.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(60))
        }
        & sc.exe delete $service | Out-Host
        if ($LASTEXITCODE -ne 0) { throw 'Could not remove temporary SCM service' }
    }
    if ($created -and (Test-Path -LiteralPath $install)) { Remove-Item -LiteralPath $install -Recurse -Force }
    if ($registered -and (Test-Path -LiteralPath $data)) { Remove-Item -LiteralPath $data -Recurse -Force }
}
