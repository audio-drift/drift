# Compares the memory and CPU of running Drifts: the Qt one and the Rust one
# are both drift.exe (a cargo build left as drift-slint.exe counts too), told
# apart by process id. Start them, put them in the same state (the same song
# playing, or all hidden in the tray), then run:
#
#   powershell -ExecutionPolicy Bypass -File measure.ps1 [-Seconds 30]
#
# Working set is what Task Manager's details tab shows as "Working set";
# private is memory only that process holds (commit). mpv is separate in all of them.
param([int]$Seconds = 30)

$names = 'drift', 'drift-slint', 'mpv'
$first = @{}
$stats = @{}
for ($i = 0; $i -le $Seconds; $i++) {
    foreach ($p in Get-Process -Name $names -ErrorAction SilentlyContinue) {
        $key = "$($p.ProcessName) ($($p.Id))"
        if (-not $stats.ContainsKey($key)) {
            $stats[$key] = [pscustomobject]@{ Process = $key; WS = @(); Private = @(); Threads = 0; Cpu = 0.0 }
            $first[$key] = $p.TotalProcessorTime.TotalSeconds
        }
        $s = $stats[$key]
        $s.WS += $p.WorkingSet64 / 1MB
        $s.Private += $p.PrivateMemorySize64 / 1MB
        $s.Threads = $p.Threads.Count
        $s.Cpu = ($p.TotalProcessorTime.TotalSeconds - $first[$key]) / [Math]::Max(1, $i) / [Environment]::ProcessorCount * 100
    }
    if ($i -lt $Seconds) { Start-Sleep -Seconds 1 }
}

$stats.Values | Sort-Object Process | ForEach-Object {
    [pscustomobject]@{
        Process = $_.Process
        'Working set, MB (avg)' = [Math]::Round(($_.WS | Measure-Object -Average).Average, 1)
        'Working set, MB (max)' = [Math]::Round(($_.WS | Measure-Object -Maximum).Maximum, 1)
        'Private, MB (avg)' = [Math]::Round(($_.Private | Measure-Object -Average).Average, 1)
        Threads = $_.Threads
        'CPU %' = [Math]::Round($_.Cpu, 2)
    }
} | Format-Table -AutoSize
