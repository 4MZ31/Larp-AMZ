# Build the v9 lighting geometry shader into an existing Radeon package.
param(
    [Parameter(Mandatory = $true)][string]$PackageDir,
    [string]$Dxc = "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.0.26100.0\x64\dxc.exe"
)
$ErrorActionPreference = 'Stop'
$bin = (Resolve-Path -LiteralPath (Join-Path $PackageDir 'bin')).ProviderPath
$source = Join-Path $PSScriptRoot 'lighting-unit-w.gs.hlsl'
$output = Join-Path $bin 'lighting-unit-w.gs.dxil'
$expected = 'D7268096EFEBCCD96529EE993EF5BCFD01FBE00D7E2C7164EF97B5BAEA0D56E5'
if (Test-Path -LiteralPath $output) {
    if ((Get-FileHash -LiteralPath $output -Algorithm SHA256).Hash -eq $expected) { return }
    throw "Existing shader differs from the v9 build: $output"
}
$candidate = Join-Path $bin ([IO.Path]::GetRandomFileName())
try {
    # HLSL 2018 keeps scalar boolean expressions eager in the corner tests.
    & $Dxc -T gs_6_0 -E main -Gis -O3 -HV 2018 -Fo $candidate $source
    if ($LASTEXITCODE -ne 0) { throw "DXC failed with exit code $LASTEXITCODE" }
    if ((Get-FileHash -LiteralPath $candidate -Algorithm SHA256).Hash -ne $expected) {
        throw 'Unexpected DXIL. Rebuild with the Windows SDK 10.0.26100.0 x64 compiler.'
    }
    [IO.File]::Move($candidate, $output)
} finally {
    if (Test-Path -LiteralPath $candidate) { Remove-Item -LiteralPath $candidate }
}
