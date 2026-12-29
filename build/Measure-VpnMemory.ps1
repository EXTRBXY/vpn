# Снимок группы службы и интерфейса без обращения к профилям и конфигам.
[CmdletBinding()]
param(
    [ValidateRange(1, 3600)][int]$Samples = 30,
    [ValidateRange(1, 60)][int]$IntervalSeconds = 2
)

$ErrorActionPreference = 'Stop'
$rows = for ($sample = 0; $sample -lt $Samples; $sample++) {
    if ($sample) { Start-Sleep -Seconds $IntervalSeconds }
    $service = Get-CimInstance Win32_Service -Filter "Name='NothingVpn'" -Property ProcessId, State
    if ($service.State -ne 'Running' -or -not $service.ProcessId) { throw 'Служба NothingVpn не запущена.' }
    $serviceId = $service.ProcessId
    $filter = "IDProcess=$serviceId OR CreatingProcessID=$serviceId OR Name LIKE 'NothingVpn.Desktop.Wpf%'"
    $processes = Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter $filter
    $total = 0L
    $commit = 0L
    $found = $false
    foreach ($process in $processes) {
        $name = $process.Name -replace '#\d+$', ''
        if ($process.IDProcess -eq $serviceId) {
            $found = $true
        } elseif ($name -eq 'NothingVpn.Desktop.Wpf') {
            # Интерфейс не является дочерним процессом службы.
        } elseif ($process.CreatingProcessID -ne $serviceId -or $name -notin 'sing-box','xray') {
            continue
        }
        if ($name -ne 'NothingVpn.Desktop.Wpf') {
            $total += $process.WorkingSetPrivate
            $commit += $process.PrivateBytes
        }
        [pscustomobject]@{ Process=$name; Id=$process.IDProcess; Ram=$process.WorkingSetPrivate; Private=$process.PrivateBytes }
    }
    if (-not $found) { throw 'Счётчик службы недоступен. Повторите замер после запуска.' }
    [pscustomobject]@{ Process='Служба с движками'; Id=$serviceId; Ram=$total; Private=$commit }
}
$rows | Group-Object Process,Id | ForEach-Object {
    $ram = $_.Group | Measure-Object Ram -Minimum -Maximum -Average
    $private = $_.Group | Measure-Object Private -Average
    [pscustomobject]@{
        Process = $_.Group[0].Process
        Id = $_.Group[0].Id
        Samples = $ram.Count
        MinMiB = [math]::Round($ram.Minimum / 1MB, 2)
        AverageMiB = [math]::Round($ram.Average / 1MB, 2)
        MaxMiB = [math]::Round($ram.Maximum / 1MB, 2)
        PrivateBytesMiB = [math]::Round($private.Average / 1MB, 2)
    }
}
