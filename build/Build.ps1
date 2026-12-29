[CmdletBinding()]
param(
    [ValidateSet('Clean', 'Restore', 'Build', 'Test', 'Publish', 'Installer', 'All')]
    [string]$Target = 'Test',
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Release',
    [string]$Runtime = 'win-x64',
    [string]$Version,
    [string]$RepositoryUrl = 'https://github.com/',
    [string]$RuntimeAssetsDirectory,
    [string]$InnoCompilerPath,
    [ValidateSet('DotNet', 'Rust')]
    [string]$Implementation = 'DotNet',
    [ValidateSet('Msvc', 'NativeGnu')]
    [string]$RustToolchain = 'Msvc'
)

$ErrorActionPreference = 'Stop'
$script:RepoRoot = Split-Path -Parent $PSScriptRoot
$script:Solution = Join-Path $script:RepoRoot 'NothingVpn.sln'
$script:DesktopProject = Join-Path $script:RepoRoot 'src\NothingVpn.Desktop.Wpf\NothingVpn.Desktop.Wpf.csproj'
$script:ServiceProject = Join-Path $script:RepoRoot 'src\NothingVpn.Service\NothingVpn.Service.csproj'
$script:Artifacts = Join-Path $script:RepoRoot 'artifacts'
if ($Implementation -eq 'Rust') {
    if ($Runtime -ne 'win-x64' -or -not [Environment]::Is64BitOperatingSystem -or $env:OS -ne 'Windows_NT') {
        throw 'Rust candidate packaging requires Windows x64.'
    }
    # Keep the candidate separate from the existing .NET release path.
    $script:Artifacts = Join-Path $script:Artifacts 'rust-preview'
}
$script:RustManifest = Join-Path $script:RepoRoot 'experiments\Cargo.toml'
$script:RustTargetDirectory = Join-Path $script:RepoRoot 'experiments\target'
$script:RustTriple = 'x86_64-pc-windows-msvc'
$script:RustBinaryDirectory = Join-Path $script:RustTargetDirectory "$script:RustTriple\$($Configuration.ToLowerInvariant())"
if ($Implementation -eq 'Rust' -and $RustToolchain -eq 'NativeGnu') {
    if ((& rustc -vV) -notcontains 'host: x86_64-pc-windows-gnu') {
        throw 'Для NativeGnu нужен Rust x86_64-pc-windows-gnu.'
    }
    $script:RustBinaryDirectory = Join-Path $script:RustTargetDirectory $Configuration.ToLowerInvariant()
}
$script:PublishDirectory = Join-Path $script:Artifacts "publish\$Runtime"
$script:TestResultsDirectory = Join-Path $script:Artifacts 'test-results'
$script:InstallerOutputDirectory = Join-Path $script:Artifacts 'installer'
$script:InstallerScript = Join-Path $PSScriptRoot 'installer\NothingVpn.iss'

function Invoke-DotNet {
    param([Parameter(Mandatory = $true)][string[]]$Arguments)
    & dotnet @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "dotnet $($Arguments -join ' ') failed with exit code $LASTEXITCODE."
    }
}

function Invoke-Rust {
    param([Parameter(Mandatory = $true)][string[]]$Arguments)
    $previousVersion = [Environment]::GetEnvironmentVariable('NOTHINGVPN_BUILD_VERSION', 'Process')
    try {
        $env:NOTHINGVPN_BUILD_VERSION = Get-ProductVersion
        $common = @('--manifest-path', $script:RustManifest, '--locked')
        if ($RustToolchain -eq 'Msvc') { $common += @('--target', $script:RustTriple) }
        elseif ($Arguments[0] -eq 'fetch') { $common += @('--target', 'x86_64-pc-windows-gnu') }
        if ($Arguments[0] -ne 'fetch') {
            $common += @('--target-dir', $script:RustTargetDirectory)
            if ($Configuration -eq 'Release') { $common += '--release' }
        }
        $verb = $Arguments[0]
        $extra = @($Arguments | Select-Object -Skip 1)
        & cargo $verb @common @extra
        if ($LASTEXITCODE -ne 0) { throw "cargo $($Arguments -join ' ') failed with exit code $LASTEXITCODE." }
    } finally {
        [Environment]::SetEnvironmentVariable('NOTHINGVPN_BUILD_VERSION', $previousVersion, 'Process')
    }
}

function Invoke-Clean {
    if (Test-Path -LiteralPath $script:Artifacts) {
        $resolvedArtifacts = (Resolve-Path -LiteralPath $script:Artifacts).Path
        $relative = if ($Implementation -eq 'Rust') { 'artifacts\rust-preview' } else { 'artifacts' }
        $expectedArtifacts = [System.IO.Path]::GetFullPath((Join-Path $script:RepoRoot $relative))
        if ($resolvedArtifacts -ne $expectedArtifacts) {
            throw "Refusing to clean unexpected path: $resolvedArtifacts"
        }
        Remove-Item -LiteralPath $resolvedArtifacts -Recurse -Force
    }
    New-Item -ItemType Directory -Path $script:Artifacts -Force | Out-Null
}

function Invoke-Restore {
    if ($Implementation -eq 'Rust') {
        Invoke-Rust -Arguments @('fetch')
        return
    }
    Invoke-DotNet -Arguments @('restore', $script:Solution)
}

function Invoke-Build {
    if ($Implementation -eq 'Rust') {
        Invoke-Rust -Arguments @('build', '--workspace')
        return
    }
    Invoke-DotNet -Arguments @('build', $script:Solution, '-c', $Configuration, '--no-restore')
}

function Invoke-Tests {
    if ($Implementation -eq 'Rust') {
        Invoke-Rust -Arguments @('test', '--workspace')
        return
    }
    New-Item -ItemType Directory -Path $script:TestResultsDirectory -Force | Out-Null
    Invoke-DotNet -Arguments @(
        'test', $script:Solution,
        '-c', $Configuration,
        '--no-build', '--no-restore',
        '--logger', 'trx;LogFileName=NothingVpn.Tests.trx',
        '--results-directory', $script:TestResultsDirectory)
}

function Invoke-ClientSmokeTest {
    if ($Implementation -eq 'Rust') {
        $application = Join-Path $script:RustBinaryDirectory 'nothing-vpn-preview.exe'
    } else {
        $application = Join-Path $script:RepoRoot "src\NothingVpn.Desktop.Wpf\bin\$Configuration\net10.0-windows\$Runtime\NothingVpn.Desktop.Wpf.exe"
    }
    if (-not (Test-Path -LiteralPath $application)) {
        throw "Client smoke-test executable not found: $application"
    }
    $process = Start-Process -FilePath $application -ArgumentList '--smoke-test' -Wait -PassThru -WindowStyle Hidden
    if ($process.ExitCode -ne 0) {
        throw "Client smoke test failed with exit code $($process.ExitCode)."
    }
    Write-Host "$Implementation client smoke test: passed"
}

function Get-ProductVersion {
    # The single source of the product version is Directory.Build.props; -Version overrides it for one build.
    if (-not [string]::IsNullOrWhiteSpace($Version)) { return $Version.Trim() }
    $props = Join-Path $script:RepoRoot 'Directory.Build.props'
    $value = ([xml](Get-Content -LiteralPath $props -Raw)).Project.PropertyGroup.Version |
        Where-Object { -not [string]::IsNullOrWhiteSpace($_) } |
        Select-Object -First 1
    if ([string]::IsNullOrWhiteSpace($value)) {
        throw "Version is not set in $props"
    }
    return $value.Trim()
}

function Get-VersionArguments {
    $productVersion = Get-ProductVersion
    return @("-p:Version=$productVersion", "-p:InformationalVersion=$productVersion")
}

function Copy-RuntimeAssets {
    # Fallback for local builds: an installed client, per-machine (step 7b) or the legacy per-user copy.
    $installedDirectories = @()
    if ($env:ProgramFiles) { $installedDirectories += Join-Path $env:ProgramFiles 'NothingVpn' }
    if ($env:LOCALAPPDATA) { $installedDirectories += Join-Path $env:LOCALAPPDATA 'Programs\NothingVpn' }

    foreach ($name in @('sing-box.exe', 'wintun.dll', 'xray.exe', 'xray-LICENSE.txt')) {
        $destination = Join-Path $script:PublishDirectory $name
        $candidates = @()
        if (-not [string]::IsNullOrWhiteSpace($RuntimeAssetsDirectory)) {
            $candidates += Join-Path ([System.IO.Path]::GetFullPath($RuntimeAssetsDirectory)) $name
        }
        foreach ($directory in $installedDirectories) {
            $candidates += Join-Path $directory $name
        }

        $source = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
        if ($source) {
            Copy-Item -LiteralPath $source -Destination $destination -Force
            Write-Host "Runtime asset: $name"
        } elseif ($name -eq 'wintun.dll') {
            Write-Warning "wintun.dll was not found. TUN mode will be unavailable."
        } else {
            Write-Warning "$name was not found. Installer creation requires it."
        }
    }
}

function Invoke-Publish {
    if (Test-Path -LiteralPath $script:PublishDirectory) {
        $resolvedPublish = [System.IO.Path]::GetFullPath($script:PublishDirectory)
        $expectedPublishRoot = [System.IO.Path]::GetFullPath((Join-Path $script:Artifacts 'publish'))
        if (-not $resolvedPublish.StartsWith($expectedPublishRoot + [System.IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
            throw "Refusing to clean unexpected publish path: $resolvedPublish"
        }
        Remove-Item -LiteralPath $resolvedPublish -Recurse -Force
    }
    New-Item -ItemType Directory -Path $script:PublishDirectory -Force | Out-Null
    if ($Implementation -eq 'Rust') {
        Invoke-Rust -Arguments @('build', '-p', 'nothing-vpn-preview', '-p', 'nothing-vpn-service', '--bins')
        $binaries = @{
            'nothing-vpn-preview.exe' = 'NothingVpn.Desktop.Wpf.exe'
            'nothing-vpn-service.exe' = 'NothingVpn.Service.exe'
        }
        foreach ($name in $binaries.Keys) {
            Copy-Item -LiteralPath (Join-Path $script:RustBinaryDirectory $name) -Destination (Join-Path $script:PublishDirectory $binaries[$name])
        }
        $ui = Join-Path $script:RepoRoot 'experiments/rust-ui'
        Copy-Item -LiteralPath (Join-Path $ui 'assets/icons/LICENSE') -Destination (Join-Path $script:PublishDirectory 'Lucide-LICENSE.txt')
        Copy-Item -LiteralPath (Join-Path $ui 'src/fonts/IBM-Plex-Sans-OFL.txt') -Destination $script:PublishDirectory
        Copy-Item -LiteralPath (Join-Path $ui 'src/fonts/DM-Mono-OFL.txt') -Destination $script:PublishDirectory
    } else {
        $versionArguments = Get-VersionArguments
        # The client and the Windows service are published into one folder; the installer ships both (step 7b).
        foreach ($project in @($script:DesktopProject, $script:ServiceProject)) {
            $arguments = @(
                'publish', $project,
                '-c', $Configuration,
                '-r', $Runtime,
                '--no-restore',
                '--output', $script:PublishDirectory) + $versionArguments
            Invoke-DotNet -Arguments $arguments
        }
    }
    Copy-RuntimeAssets

    foreach ($name in @('NothingVpn.Desktop.Wpf.exe', 'NothingVpn.Service.exe')) {
        $output = Join-Path $script:PublishDirectory $name
        if (-not (Test-Path -LiteralPath $output)) {
            throw "Publish output not found: $output"
        }
    }
    if ($Implementation -eq 'Rust') { Assert-RustPublishMetadata }
    Write-Host "Publish output: $script:PublishDirectory (version $(Get-ProductVersion))"
}

function Assert-RustPublishMetadata {
    foreach ($name in @('NothingVpn.Desktop.Wpf.exe', 'NothingVpn.Service.exe')) {
        $info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $script:PublishDirectory $name))
        if ($info.ProductVersion -cne (Get-ProductVersion) -or $info.OriginalFilename -cne $name -or $info.ProductName -cne 'Connecting Bridge') {
            throw "Incorrect Rust PE metadata: $name, ProductVersion=$($info.ProductVersion), OriginalFilename=$($info.OriginalFilename), ProductName=$($info.ProductName)"
        }
    }
}

function Resolve-InnoCompiler {
    if (-not [string]::IsNullOrWhiteSpace($InnoCompilerPath)) {
        $candidate = [System.IO.Path]::GetFullPath($InnoCompilerPath)
        if (Test-Path -LiteralPath $candidate) { return $candidate }
        throw "Inno Setup compiler not found: $candidate"
    }

    $command = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }

    $programFilesX86 = [Environment]::GetFolderPath([Environment+SpecialFolder]::ProgramFilesX86)
    $defaultPath = Join-Path $programFilesX86 'Inno Setup 6\ISCC.exe'
    if (Test-Path -LiteralPath $defaultPath) { return $defaultPath }

    throw 'Inno Setup 6 compiler (ISCC.exe) was not found.'
}

function Invoke-Installer {
    foreach ($name in @('NothingVpn.Desktop.Wpf.exe', 'NothingVpn.Service.exe')) {
        $output = Join-Path $script:PublishDirectory $name
        if (-not (Test-Path -LiteralPath $output)) {
            throw "Publish the application before creating the installer: $output"
        }
    }
    $requiredAssets = @('sing-box.exe', 'xray.exe', 'xray-LICENSE.txt')
    if ($Implementation -eq 'Rust') {
        Assert-RustPublishMetadata
        $requiredAssets += @('wintun.dll', 'Lucide-LICENSE.txt', 'IBM-Plex-Sans-OFL.txt', 'DM-Mono-OFL.txt')
    }
    foreach ($name in $requiredAssets) {
        $asset = Join-Path $script:PublishDirectory $name
        if (-not (Test-Path -LiteralPath $asset)) {
            throw "Required runtime asset not found: $asset"
        }
    }

    New-Item -ItemType Directory -Path $script:InstallerOutputDirectory -Force | Out-Null
    $compiler = Resolve-InnoCompiler
    $effectiveVersion = Get-ProductVersion
    $defines = @()
    if ($Implementation -eq 'Rust') { $defines += '/DRustClient' }
    & $compiler @defines `
        "/DMyAppVersion=$effectiveVersion" `
        "/DMyAppURL=$RepositoryUrl" `
        "/DPublishDir=$script:PublishDirectory" `
        "/DInstallerOutputDir=$script:InstallerOutputDirectory" `
        $script:InstallerScript
    if ($LASTEXITCODE -ne 0) {
        throw "Inno Setup failed with exit code $LASTEXITCODE."
    }

    $installer = Join-Path $script:InstallerOutputDirectory 'NothingVpnSetup.exe'
    if (-not (Test-Path -LiteralPath $installer)) {
        throw "Installer output not found: $installer"
    }
    $checksumPath = $installer + '.sha256'
    $checksum = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText(
        $checksumPath,
        "$checksum *$(Split-Path -Leaf $installer)`n",
        [System.Text.UTF8Encoding]::new($false))
    Write-Host "Installer output: $installer (version $effectiveVersion)"
    Write-Host "Installer SHA-256: $checksum"
}

Set-Location $script:RepoRoot
switch ($Target) {
    'Clean' { Invoke-Clean }
    'Restore' { Invoke-Restore }
    'Build' { Invoke-Restore; Invoke-Build }
    'Test' { Invoke-Restore; Invoke-Build; Invoke-Tests; Invoke-ClientSmokeTest }
    'Publish' { Invoke-Restore; Invoke-Publish }
    'Installer' { Invoke-Installer }
    'All' { Invoke-Clean; Invoke-Restore; Invoke-Build; Invoke-Tests; Invoke-ClientSmokeTest; Invoke-Publish; Invoke-Installer }
}
