param([switch]$Release)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$previousPath = $env:PATH
$previousProtoc = $env:PROTOC
Push-Location -LiteralPath $root
try {
    $tools = Join-Path $root 'target\tools'
    $protoc = Join-Path $tools 'bin\protoc.exe'
    $perlBin = Join-Path $tools 'perl\bin'
    if (-not $env:PROTOC -and (Test-Path -LiteralPath $protoc)) {
        $env:PROTOC = $protoc
    }
    if (Test-Path -LiteralPath (Join-Path $perlBin 'perl.exe')) {
        $env:PATH = $perlBin + [IO.Path]::PathSeparator + $env:PATH
    }
    $buildArgs = @('build', '--locked', '-p', 'weclipsync')
    if ($Release) {
        $buildArgs += '--release'
    }
    cargo @buildArgs
    if ($LASTEXITCODE) {
        throw "Cargo exited with code $LASTEXITCODE"
    }
} finally {
    Pop-Location
    $env:PATH = $previousPath
    $env:PROTOC = $previousProtoc
}
