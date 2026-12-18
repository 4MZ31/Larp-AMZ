# Starts the game with the program in this folder, in its window, and waits for it to end. Started by
# series-x.cmd (the game sees an Xbox Series X) and series-s.cmd (which passes -SeriesS); both hand on
# -Intro, which keeps the game's intro video.
#
# The game's folder is read from game-dir.txt (configure.cmd writes it), the frame-rate cap and the
# stream budget and startup display from options.ini, both in the package's folder, at each launch.
# The shader cache, the
# game's saves and settings, and the log stay there too: cache\, data\, logs\play.log (written anew at
# each launch). Detailed GPU timings use logs\gpu-timings.log.
param([switch]$Intro, [switch]$SeriesS, [switch]$Dred, [switch]$NoMipPrecreate,
      [switch]$Benchmark, [switch]$Check)
$ErrorActionPreference = 'Stop'
$bin = $PSScriptRoot
$here = Split-Path -Parent $bin

$gameFile = Join-Path $here 'game-dir.txt'
if (-not (Test-Path -LiteralPath $gameFile)) { throw 'no game-dir.txt: run configure.cmd first' }
$gameDir = (Get-Content -LiteralPath $gameFile -TotalCount 1).Trim()
$title = Join-Path $gameDir 'game_scarlett_master.exe'
if (-not (Test-Path -LiteralPath $title)) { throw "no game at ${title}: run configure.cmd again" }

# options.ini: `key = value` lines, `;` starts a comment. A key left out keeps the value below.
$ini = Join-Path $here 'options.ini'
$opt = @{ frame_rate = '60'; stream_budget = 'default'; fsr_fg_version = 'default'; display_monitor = 'default' }
if (Test-Path -LiteralPath $ini) {
    foreach ($line in Get-Content -LiteralPath $ini) {
        $t = ($line -replace '[;#].*$', '').Trim()
        if (-not $t) { continue }
        $k, $v = $t -split '=', 2 | ForEach-Object { $_.Trim().ToLowerInvariant() }
        if ($null -eq $v -or -not $opt.ContainsKey($k)) { throw "${ini}: not an option: $line" }
        $opt[$k] = $v
    }
}
if ($opt['frame_rate'] -notin '30', '40', '60') {
    throw "${ini}: frame_rate is 30, 40 or 60, not $($opt['frame_rate'])"
}
if ($opt['stream_budget'] -notmatch '^(default|[1-9][0-9]{0,6})$') {
    throw "${ini}: stream_budget is default or a number of MB (as 2000), not $($opt['stream_budget'])"
}
if ($opt['fsr_fg_version'] -notmatch '^(default|[0-9]+(\.[0-9]+){0,2})$') {
    throw "${ini}: fsr_fg_version is default or a version (as 3.1), not $($opt['fsr_fg_version'])"
}

[uint32]$displayMonitor = 0
if ($opt['display_monitor'] -ne 'default' -and
    (-not [uint32]::TryParse($opt['display_monitor'], [ref]$displayMonitor) -or $displayMonitor -eq 0)) {
    Write-Warning 'display_monitor in options.ini must be default or a positive display number. Using default placement.'
    $opt['display_monitor'] = 'default'
}

# Only these switches: none taken over from the shell this is started in.
Get-ChildItem env:LARP_* | ForEach-Object { Remove-Item "env:$($_.Name)" }
$env:LARP_CACHE_DIR = Join-Path $here 'cache'
$env:LARP_DATA_DIR = Join-Path $here 'data'
$env:LARP_GPU_STAGE_TIMES = '1'
$env:LARP_GPU_PASS_TIMES = '1'
$env:LARP_GPU_LIGHTING_TIMES = '1'
# Track the mesh pipeline that blocked a draw for 563 ms during the v18 route.
$env:LARP_LOG_PSO = 'c49c97fcdd54a61a7f328acb102506fe'
if ($NoMipPrecreate) { $env:LARP_MIPS_PRECREATE = '0' }
$env:LARP_FRAME_RATE = $opt['frame_rate']
if ($opt['display_monitor'] -ne 'default') { $env:LARP_DISPLAY_MONITOR = [string]$displayMonitor }
$env:LARP_DLSS_PATH = Join-Path $bin 'dlss'
$env:LARP_FSR_PATH = Join-Path $bin 'fsr'
$env:LARP_DS_TRIGGERS = '1'
$env:LARP_PROMPTS = 'auto'
$env:LARP_TRAINER = '1'
if ($opt['fsr_fg_version'] -ne 'default') { $env:LARP_FSR_FG_VERSION = $opt['fsr_fg_version'] }
if ($Benchmark -or $Check) {
    if (-not $Benchmark -or $Intro -or $Dred) { throw 'Use benchmark.cmd without -Intro or -Dred.' }
    $bench = @('--stream-budget', $opt['stream_budget'])
    if ($SeriesS) { $bench += '--series-s' }
    if ($Check) { $bench += '--check' }
    & python -E -s -B -u (Join-Path $bin 'benchmark.py') @bench
    exit $LASTEXITCODE
}
# Optional: uncomment to enable MFGUnlocker (DLSS FG on RTX 30-series) or HDR10 output:
# $env:LARP_MFG_UNLOCKER = '1'
# $env:LARP_HDR = '1'

$logs = Join-Path $here 'logs'
if ($NoMipPrecreate) { $logs = Join-Path $here 'logs-no-precreate' }
if ($Dred) {
    $env:LARP_D3D12_DRED = '1'
    $env:LARP_LOG = 'info'
    $logs = Join-Path $here ('diagnostics\manual-' + (Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
}
New-Item -ItemType Directory -Force $env:LARP_CACHE_DIR, $env:LARP_DATA_DIR, $logs | Out-Null
$log = Join-Path $logs 'play.log'
$env:LARP_GPU_REPORT_PATH = Join-Path $logs 'gpu-timings.log'
Set-Location -LiteralPath $here
$args_ = @('run', "`"$title`"", '--execute')
if ($SeriesS) { $args_ += @('--console', 'series-s') } else { $args_ += @('--console', 'series-x') }
if ($opt['stream_budget'] -ne 'default') { $args_ += @('--stream-budget', $opt['stream_budget']) }
$args_ += '--'
if (-not $Intro) { $args_ += '-skipToIIS' }
# LarpCity build line
$buildFile = Join-Path $here 'BUILD.txt'
if (Test-Path -LiteralPath $buildFile) { Write-Host ((Get-Content -LiteralPath $buildFile -TotalCount 1) + ' - official builds: github.com/larpcity/larp/releases') }
Write-Host "game: $title, as an Xbox Series $(if ($SeriesS) { 'S' } else { 'X' })"
Write-Host "options.ini: $($opt['frame_rate']) frames a second, stream budget $($opt['stream_budget']), FSR frame generation version $($opt['fsr_fg_version']), startup display $($opt['display_monitor'])"
Write-Host "log:  $log"
$p = Start-Process -FilePath (Join-Path $bin 'larp.exe') -ArgumentList $args_ -NoNewWindow -PassThru `
    -RedirectStandardOutput $log -RedirectStandardError "$log.err"
$null = $p.Handle
$p.WaitForExit()
# Preserve raw UTF-8 bytes even on Windows PowerShell. Keep stderr if copying fails.
try {
    $stderrFile = [IO.File]::OpenRead("$log.err")
    try {
        $combined = [IO.File]::Open($log, [IO.FileMode]::Append, [IO.FileAccess]::Write, [IO.FileShare]::Read)
        try {
            if ($combined.Length -and $stderrFile.Length) { $combined.WriteByte(10) }
            $stderrFile.CopyTo($combined)
        } finally { $combined.Dispose() }
    } finally { $stderrFile.Dispose() }
    Remove-Item -LiteralPath "$log.err" -ErrorAction Stop
} catch {
    Write-Warning "Log merge incomplete. Keep both play.log and play.log.err if present. $_"
}
Write-Host "exit $($p.ExitCode)"
exit $p.ExitCode
