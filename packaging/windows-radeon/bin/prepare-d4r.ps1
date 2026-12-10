# Windows PowerShell 5.1. Install the pinned upstream d4r runtime beside larp.exe.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$runtime = Join-Path $PSScriptRoot 'd4r-native'
$installer = Join-Path $runtime 'install.ps1'
if (-not (Test-Path -LiteralPath $runtime)) {
    $work = Join-Path $PSScriptRoot '.d4r-windows.11.30'
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    $archive = Join-Path $work 'd4r.zip'
    $expected = 'b2b105a1a99742e77c2f3a0a44bbf0c140713be98fa6e48e9a918e63b4dea299'
    if (-not (Test-Path -LiteralPath $archive) -or (Get-FileHash -LiteralPath $archive).Hash -ne $expected) {
        Write-Host 'Downloading d4r for Windows (273 MiB)...'
        Invoke-WebRequest -UseBasicParsing -Uri 'https://github.com/countervolts/d4r-nightly/releases/download/windows.11.30/d4r-nightly-20261130-windows.zip' -OutFile $archive
    }
    if ((Get-FileHash -LiteralPath $archive).Hash -ne $expected) { throw 'Invalid d4r download (SHA-256). Run setup again.' }
    & tar.exe -xf $archive -C $work d4r install.ps1
    if ($LASTEXITCODE -ne 0) { throw 'Failed to extract d4r.' }
    $staged = Join-Path $work 'd4r'
    Copy-Item -LiteralPath (Join-Path $work 'install.ps1') -Destination $staged -Force
    $ini = Join-Path $staged 'd4r.ini'
    $config = [IO.File]::ReadAllText($ini)
    $config = $config.Replace('Model = K', 'Model = M').Replace('[Env]', "[Env]`r`nD4R_DX_NET = dxil")
    [IO.File]::WriteAllText($ini, $config, (New-Object Text.UTF8Encoding($false)))
    [IO.Directory]::Move($staged, $runtime)
    Remove-Item -LiteralPath $archive
}
if (-not (Test-Path -LiteralPath $installer)) { throw 'Incomplete d4r installation. Extract the LARP ZIP into a new folder and run setup again.' }
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $installer -Folder $runtime -NoFrameGeneration
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
foreach ($variant in 'm', 'm-ldr') {
    $metadata = Join-Path $runtime "engine\$variant\model.json"
    if (-not (Test-Path -LiteralPath $metadata) -or (Get-Content -Raw -LiteralPath $metadata | ConvertFrom-Json).preset -ne 'M') {
        throw "The upstream installer did not prepare preset M ($variant) for this GPU."
    }
}
Write-Host 'Preset M is ready. Run configure.cmd, then series-s.cmd or series-x.cmd.'
