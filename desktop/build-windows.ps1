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
    if ($Release -and (Test-Path -LiteralPath '.git')) {
        $settings = git config --local --name-only --list
        if ($LASTEXITCODE) { throw 'Could not read local signing configuration' }
        if (-not ($settings -match '^weclipsync\.signing(Certificate|PasswordFile)$')) { return }
        $metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
        if ($LASTEXITCODE) { throw 'Could not locate Cargo build output' }
        & "$PSScriptRoot\sign-windows.ps1" -Path (Join-Path $metadata.target_directory 'release\weclipsync.exe')
    }
} finally {
    Pop-Location
    $env:PATH = $previousPath
    $env:PROTOC = $previousProtoc
}
