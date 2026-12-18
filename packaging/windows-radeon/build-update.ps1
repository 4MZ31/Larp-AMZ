# Create an overlay, or a full ZIP using only the verified public runtime.
param([Parameter(Mandatory = $true)][string]$PackageDir, [string]$RuntimeZip)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).ProviderPath
$out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PackageDir).TrimEnd('\', '/')
if (Test-Path -LiteralPath $out) { throw 'Choose a new directory for the update.' }
if ($RuntimeZip) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $runtime = (Resolve-Path -LiteralPath $RuntimeZip).ProviderPath
    $expected = '07da5b6dd9ffbbccaa63858c0e303eed1061a2e3be79b0b994bb025a75b06c50'
    if ((Get-FileHash -LiteralPath $runtime).Hash -ne $expected) {
        throw 'Expected the original Larp-AMZ-v0.0.8-Windows-x64.zip (SHA-256 mismatch).'
    }
    if ((Test-Path -LiteralPath "$out.zip") -or (Test-Path -LiteralPath "$out.zip.sha256")) {
        throw 'Choose a new archive name.'
    }
}
Push-Location -LiteralPath $repo
try {
    $revision = git rev-parse --verify HEAD
    if ($LASTEXITCODE -ne 0) { throw 'Cannot identify source commit.' }
    if (git status --porcelain) { $revision += ' (local changes)' }
    # Separate invocations keep the engine's dependency features identical
    # to the standalone game build, without the launcher's UI dependencies.
    $built = @(foreach ($package in 'larp','larp-launcher') {
        & cargo build --release --locked -p $package --target-dir (Join-Path $repo 'target') -j 2 --message-format=json-render-diagnostics |
            ForEach-Object {
                $item = ConvertFrom-Json -InputObject $_
                if ($item.reason -eq 'compiler-artifact' -and $item.target.name -in 'larp','LARP-AMZ' -and
                    $item.target.kind -contains 'bin' -and $item.executable) { $item.executable }
            }
        if ($LASTEXITCODE -ne 0) { throw "Cargo build failed for $package." }
    })
    $engine = $built | Where-Object { (Split-Path -Leaf $_) -eq 'larp.exe' }
    $launcher = $built | Where-Object { (Split-Path -Leaf $_) -eq 'LARP-AMZ.exe' }
    if ($built.Count -ne 2 -or !$engine -or !$launcher) {
        throw 'Expected Windows larp.exe and LARP-AMZ.exe from Cargo.'
    }
} finally {
    Pop-Location
}
$release = Split-Path -Parent $engine
$assets = Join-Path $release 'windows-radeon'
$files = @('benchmark.cmd', 'benchmark.md', 'bin\launch.ps1', 'bin\benchmark.py',
           'bin\bench_session.py', 'bin\bench_report.py', 'bin\prologue.csv',
           'bin\prologue-us.csv', 'bin\benchmark.ini')
foreach ($file in $files) {
    if ((Get-FileHash -LiteralPath (Join-Path $assets $file)).Hash -ne
        (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot $file)).Hash) {
        throw "Stale benchmark asset: $file"
    }
}
New-Item -ItemType Directory -Path $out | Out-Null
if ($RuntimeZip) {
    # Strip the release folder. Never package an installed runtime, saves or caches.
    # Verify the same file that supplies runtime DLLs, even if replaced during Cargo.
    $stream = [IO.File]::OpenRead($runtime)
    try {
        if ((Get-FileHash -InputStream $stream).Hash -ne $expected) { throw 'Runtime archive changed.' }
        $stream.Position = 0
        $archive = [IO.Compression.ZipArchive]::new($stream)
        $prefix = 'Larp-AMZ v0.0.8/'
        foreach ($entry in $archive.Entries) {
            if (!$entry.FullName.StartsWith($prefix)) { throw 'Unexpected runtime layout.' }
            $relative = $entry.FullName.Substring($prefix.Length)
            if ($relative -in 'BUILD.txt','README.txt','bin/larp.exe','bin/launch.ps1') { continue }
            $target = [IO.Path]::GetFullPath((Join-Path $out $relative))
            if (!$target.StartsWith($out + '\', [StringComparison]::OrdinalIgnoreCase)) {
                throw 'Invalid ZIP path.'
            }
            [IO.Directory]::CreateDirectory((Split-Path -Parent $target)) | Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $target)
        }
    } finally {
        if ($archive) { $archive.Dispose() }
        $stream.Dispose()
    }
}
[IO.Directory]::CreateDirectory((Join-Path $out 'bin')) | Out-Null
foreach ($file in $files) {
    [IO.File]::Copy((Join-Path $assets $file), (Join-Path $out $file), $false)
}
[IO.File]::Copy($engine, (Join-Path $out 'bin\larp.exe'))
[IO.File]::Copy($launcher, (Join-Path $out 'LARP-AMZ.exe'))
[IO.Directory]::CreateDirectory((Join-Path $out 'docs')) | Out-Null
foreach ($doc in 'launcher.md','launcher-settings.md','precompile.md','environment-variables.md','setup-and-quickstart.md','troubleshooting-and-crashes.md') {
    [IO.File]::Copy((Join-Path $repo "docs\$doc"), (Join-Path $out "docs\$doc"))
}
@(
    "LARP AMZ | Windows x64 | $($revision.Substring(0, 8))"
    "Source commit $revision"
    'Open LARP-AMZ.exe. See docs/launcher.md for setup and benchmark.md for testing.'
    foreach ($file in 'LARP-AMZ.exe','bin/larp.exe') {
        "SHA-256 $file $((Get-FileHash -LiteralPath (Join-Path $out $file)).Hash.ToLowerInvariant())"
    }
) | Set-Content -LiteralPath (Join-Path $out 'BUILD.txt') -Encoding ascii
if ($RuntimeZip) {
    [IO.Compression.ZipFile]::CreateFromDirectory($out, "$out.zip", [IO.Compression.CompressionLevel]::Optimal, $true)
    $hash = (Get-FileHash -LiteralPath "$out.zip").Hash.ToLowerInvariant()
    "$hash  $(Split-Path -Leaf $out).zip" | Set-Content -LiteralPath "$out.zip.sha256" -Encoding ascii
}
Write-Host "LARP AMZ Windows x64 - $out"
