<#
Builds Nyx and its installer Nyx-Setup-{version}-x64.exe, and prints the installer's SHA-256.
Everything stays under the build folder; nothing is uploaded, tagged or published.

    powershell -ExecutionPolicy Bypass -File installer\build.ps1

Needs what Nyx itself is built with (Rust and GCC, x86_64-pc-windows-gnu) and Inno Setup 6.3 or
newer: winget install JRSoftware.InnoSetup. Close a Nyx that runs from target\release first.
ASCII only: Windows PowerShell reads a script without a mark as the old code page.
#>
[CmdletBinding()]
param(
    # ISCC.exe, when it is not where Inno Setup puts it.
    [string] $Iscc
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# The updater refuses anything larger: MAX_INSTALLER in crates/update/src/lib.rs.
$MaxInstaller = 512MB

$root = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $root 'Cargo.toml'

# What a program printed, or an error when it failed.
function Read-Output([string] $program, [string[]] $arguments) {
    $lines = & $program @arguments
    if ($LASTEXITCODE -ne 0) { throw "$program failed with exit code $LASTEXITCODE." }
    $lines
}

function Find-Iscc {
    if ($Iscc) {
        if (-not (Test-Path -LiteralPath $Iscc -PathType Leaf)) { throw "There is no $Iscc." }
        return $Iscc
    }
    $onPath = Get-Command ISCC.exe -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($onPath) { return $onPath.Source }
    $folders = @(${env:ProgramFiles(x86)}, $env:ProgramFiles)
    if ($env:LOCALAPPDATA) { $folders += Join-Path $env:LOCALAPPDATA 'Programs' }
    foreach ($folder in $folders | Where-Object { $_ }) {
        foreach ($name in 'Inno Setup 6', 'Inno Setup 7') {
            $file = Join-Path (Join-Path $folder $name) 'ISCC.exe'
            if (Test-Path -LiteralPath $file -PathType Leaf) { return $file }
        }
    }
    throw 'Inno Setup was not found. Install it with: winget install JRSoftware.InnoSetup'
}

# A DLL that Windows does not bring would be missing on a fresh machine. Vosk, sherpa-onnx, CUDA and
# the model servers are no part of this: Nyx downloads them itself, next to the models.
function Test-Imports([string] $file) {
    if (-not (Get-Command objdump -ErrorAction SilentlyContinue)) {
        throw 'objdump is not on PATH; it comes with the GNU toolchain, beside windres.'
    }
    $system = Join-Path $env:SystemRoot 'System32'
    $dlls = @(Read-Output 'objdump' @('-p', $file) |
        ForEach-Object { if ($_ -match 'DLL Name:\s*(\S+)') { $Matches[1] } })
    if ($dlls.Count -eq 0) { throw "The DLLs of $file could not be read." }
    $foreign = @($dlls | Where-Object {
            $_ -notmatch '^(api|ext)-ms-' -and
            -not (Test-Path -LiteralPath (Join-Path $system $_) -PathType Leaf)
        })
    if ($foreign.Count -gt 0) {
        throw "$file needs DLLs that are no part of Windows: $($foreign -join ', ')."
    }
}

# The licences of the crates inside the programs, each text once, below the crates it covers.
function Write-CrateLicences([string] $to) {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    $registries = @(Get-ChildItem -Directory (Join-Path $cargoHome 'registry/src'))
    $tree = Read-Output 'cargo' @('tree', '--manifest-path', $manifest, '--locked',
        '-p', 'nyx', '-p', 'nyxfall', '-e', 'normal', '--target', 'x86_64-pc-windows-gnu',
        '--prefix', 'none', '--format', '{p}|{l}')
    $summary = New-Object System.Collections.Generic.List[string]
    $texts = [ordered]@{}
    # Nyx's own crates name their folder and have no licence of their own.
    $crates = $tree | ForEach-Object { $_ -replace ' \(\*\)$' } |
        Where-Object { $_ -match '\|.' } | Sort-Object -Unique
    foreach ($crate in $crates) {
        if ($crate -notmatch '^(\S+) v(\S+?)(?: \(proc-macro\))?\|(.+)$') {
            throw "Not understood in cargo tree: $crate"
        }
        $name = "$($Matches[1]) $($Matches[2])"
        $summary.Add("$name ($($Matches[3]))")
        $folder = $registries |
            ForEach-Object { Join-Path $_.FullName ($name -replace ' ', '-') } |
            Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
        if (-not $folder) { throw "The source of $name is not in $cargoHome." }
        $files = Get-ChildItem -File -LiteralPath $folder |
            Where-Object { $_.Name -match '^(licen[cs]e|copying|copyright|notice|unlicense)' }
        foreach ($file in $files) {
            $text = [IO.File]::ReadAllText($file.FullName).Replace("`r`n", "`n").Trim()
            if (-not $texts.Contains($text)) {
                $texts[$text] = New-Object System.Collections.Generic.List[string]
            }
            $texts[$text].Add($name)
        }
    }
    if ($summary.Count -eq 0) { throw 'cargo tree named no crates.' }
    $out = New-Object System.Text.StringBuilder
    [void] $out.Append("The Rust crates inside nyx.exe and nyxfall.exe:`n`n")
    [void] $out.Append(($summary -join "`n"))
    foreach ($text in $texts.Keys) {
        $names = ($texts[$text] | Select-Object -Unique) -join ', '
        [void] $out.Append("`n`n$('=' * 80)`n$names`n$('=' * 80)`n`n$text")
    }
    [IO.File]::WriteAllText($to, $out.ToString().Replace("`n", "`r`n") + "`r`n")
}

# Rust and cargo write UTF-8, also in the paths of a user whose name has Turkish letters.
$encoding = [Console]::OutputEncoding
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
try {
    # Before the build, which takes minutes.
    $compiler = Find-Iscc

    $metadata = (Read-Output 'cargo' @('metadata', '--manifest-path', $manifest, '--no-deps',
            '--locked', '--format-version', '1')) -join '' | ConvertFrom-Json
    # The version of the workspace, which the programs show and the updater compares.
    $version = ($metadata.packages | Where-Object { $_.name -eq 'nyx' }).version
    if ($version -notmatch '^\d{1,9}\.\d{1,9}\.\d{1,9}$') {
        throw "The updater takes only three numbers as a version, not '$version'."
    }

    # Cargo names what it built: a target set in the environment or a config moves it, and an older
    # program in target\release must not go in instead.
    $built = @(Read-Output 'cargo' @('build', '--manifest-path', $manifest, '--release', '--locked',
            '-p', 'nyx', '-p', 'nyxfall', '--message-format', 'json-render-diagnostics') |
        ForEach-Object { ConvertFrom-Json $_ } |
        Where-Object { $_.reason -eq 'compiler-artifact' -and $_.executable } |
        ForEach-Object { $_.executable })

    $target = $metadata.target_directory
    $out = Join-Path $target 'installer'
    $files = Join-Path $out 'files'
    # Only what is listed here goes in, nothing an older run left.
    if (Test-Path -LiteralPath $files) { Remove-Item -LiteralPath $files -Recurse -Force }
    $licences = Join-Path $files 'licenses'
    [void] (New-Item -ItemType Directory -Force -Path $licences)

    foreach ($name in 'nyx.exe', 'nyxfall.exe') {
        $program = $built | Where-Object { (Split-Path -Leaf $_) -eq $name } | Select-Object -First 1
        if (-not $program) { throw "Cargo built no $name." }
        if (-not (Test-Path -LiteralPath $program -PathType Leaf)) { throw "There is no $program." }
        Test-Imports $program
        Copy-Item -LiteralPath $program -Destination $files
    }

    $sysroot = Read-Output 'rustc' @('--print', 'sysroot')
    $ours = [ordered]@{
        'LICENSE.txt'                 = 'LICENSE'
        'THIRD-PARTY-NOTICES.txt'     = 'THIRD-PARTY-NOTICES.md'
        'THIRD_PARTY_NOTICES-hub.txt' = 'THIRD_PARTY_NOTICES.md'
        'island-MIT.txt'              = 'LICENSES/island-MIT.txt'
        'chat-NOTICE.txt'             = 'crates/chat/NOTICE'
        'update-NOTICE.txt'           = 'crates/update/NOTICE'
        'font-Geist-OFL.txt'          = 'crates/light/ui/fonts/OFL.txt'
        'font-PressStart2P-OFL.txt'   = 'crates/mate/assets/fonts/OFL.txt'
    }
    foreach ($name in $ours.Keys) {
        Copy-Item -LiteralPath (Join-Path $root $ours[$name]) (Join-Path $licences $name)
    }
    # The standard library with the C runtime that is linked into both programs.
    Copy-Item -LiteralPath (Join-Path $sysroot 'share/doc/rust/COPYRIGHT-library.html') `
        (Join-Path $licences 'rust-standard-library.html')
    Write-CrateLicences (Join-Path $licences 'rust-crates.txt')

    & $compiler /Qp "/DAppVersion=$version" "/DFiles=$files" "/O$out" (Join-Path $PSScriptRoot 'nyx.iss')
    if ($LASTEXITCODE -ne 0) { throw 'Inno Setup failed.' }

    $setup = Join-Path $out "Nyx-Setup-$version-x64.exe"
    if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { throw "There is no $setup." }
    $size = (Get-Item -LiteralPath $setup).Length
    if ($size -gt $MaxInstaller) { throw "$setup is larger than the updater takes ($size bytes)." }
    $sum = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Output '' "Installer: $setup" "Size:      $size bytes" "SHA-256:   $sum" "Tag:       v$version"
} finally {
    [Console]::OutputEncoding = $encoding
}
