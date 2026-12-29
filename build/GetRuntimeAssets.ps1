[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$Destination)

$ErrorActionPreference = 'Stop'
# One set of pinned runtime archives for .NET release and Rust candidate.
$archives = @(
    @{ Name = 'sing-box'; Url = 'https://github.com/SagerNet/sing-box/releases/download/v1.13.21/sing-box-1.13.21-windows-amd64.zip'; Sha256 = 'a03291793d3a3c6e266447a58140657ac099ff278abf3b8ff678932356a62ced'; Files = @{ 'sing-box-1.13.21-windows-amd64/sing-box.exe' = 'sing-box.exe' } },
    @{ Name = 'xray'; Url = 'https://github.com/XTLS/Xray-core/releases/download/v26.10.31/Xray-windows-64.zip'; Sha256 = '2e04a9995a6f2ad1b28c0bb25c708ecb2695e43a1c9c7889c4b6ac2b48cf7a6a'; Files = @{ 'xray.exe' = 'xray.exe'; 'LICENSE' = 'xray-LICENSE.txt' } },
    @{ Name = 'wintun'; Url = 'https://www.wintun.net/builds/wintun-0.14.1.zip'; Sha256 = '07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51'; Files = @{ 'wintun/bin/amd64/wintun.dll' = 'wintun.dll' } }
)
$stage = Join-Path ([System.IO.Path]::GetTempPath()) ('NothingVpn-assets-' + [Guid]::NewGuid().ToString('N'))
$Destination = [System.IO.Path]::GetFullPath($Destination)
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $ready = Join-Path $stage 'ready'
    New-Item -ItemType Directory -Path $ready | Out-Null
    foreach ($asset in $archives) {
        $zip = Join-Path $stage ($asset.Name + '.zip')
        Invoke-WebRequest -Uri $asset.Url -OutFile $zip -UseBasicParsing
        $actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -cne $asset.Sha256) { throw "$($asset.Name) SHA-256 mismatch: $actual" }
        $dir = Join-Path $stage $asset.Name
        Expand-Archive -LiteralPath $zip -DestinationPath $dir
        foreach ($file in $asset.Files.Keys) {
            $source = Join-Path $dir $file
            if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "$file not found in verified $($asset.Name) archive" }
            Copy-Item -LiteralPath $source -Destination (Join-Path $ready $asset.Files[$file])
        }
    }
    New-Item -ItemType Directory -Path $Destination -Force | Out-Null
    Get-ChildItem -LiteralPath $ready -File | Copy-Item -Destination $Destination -Force
    Write-Host "Verified runtime assets: $Destination"
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
