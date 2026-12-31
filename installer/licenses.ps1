# Writes the licenses of the Rust crates that farpane.exe links, for the
# installer. `build.ps1` runs it for each build.
#
# It fails if a crate's license is not on the list below, or if it has none.
# A crate that the maintainer has looked at can be accepted by name and version in
# `licenses-accepted.txt`, which says why.
param(
    [string]$Output,
    # What the program is built for. The crates differ with it.
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$AcceptedFile = "$PSScriptRoot\licenses-accepted.txt"
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true

# Licenses that let the program be sold and kept closed, with their notices.
# Weak copyleft such as MPL-2.0 is not here, and needs the maintainer's decision.
$permissive = @(
    "0BSD", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "CC0-1.0",
    "ISC", "MIT", "MIT-0", "Unicode-3.0", "Unlicense", "Zlib"
)
$exceptions = @("LLVM-exception")

# Tells whether a license expression, as cargo writes it, is allowed. `OR` needs
# one side allowed, `AND` both, `WITH` an allowed exception. An empty or unknown
# expression is not allowed.
function Test-LicenseExpression([string]$expression) {
    $text = $expression -replace "/", " OR "
    $script:tokens = @([regex]::Matches($text, "\(|\)|[^\s()]+") | ForEach-Object Value)
    $script:at = 0
    $script:malformed = $false
    if ($script:tokens.Count -eq 0) { return $false }
    $allowed = Read-LicenseOr
    if ($script:malformed -or $script:at -ne $script:tokens.Count) { return $false }
    $allowed
}

function Read-LicenseOr {
    $result = Read-LicenseAnd
    while ($script:at -lt $script:tokens.Count -and $script:tokens[$script:at] -eq "OR") {
        $script:at++
        $right = Read-LicenseAnd
        $result = $result -or $right
    }
    $result
}

function Read-LicenseAnd {
    $result = Read-LicenseAtom
    while ($script:at -lt $script:tokens.Count -and $script:tokens[$script:at] -eq "AND") {
        $script:at++
        $right = Read-LicenseAtom
        $result = $result -and $right
    }
    $result
}

function Read-LicenseAtom {
    if ($script:at -ge $script:tokens.Count) { $script:malformed = $true; return $false }
    $token = $script:tokens[$script:at]
    $script:at++
    if ($token -eq "(") {
        $inner = Read-LicenseOr
        if ($script:at -ge $script:tokens.Count -or $script:tokens[$script:at] -ne ")") {
            $script:malformed = $true
            return $false
        }
        $script:at++
        return $inner
    }
    if ($token -in "OR", "AND", "WITH", ")") { $script:malformed = $true; return $false }
    $id = $token
    if ($script:at -lt $script:tokens.Count -and $script:tokens[$script:at] -eq "WITH") {
        $script:at++
        if ($script:at -ge $script:tokens.Count) { $script:malformed = $true; return $false }
        $exception = $script:tokens[$script:at]
        $script:at++
        return ($id -in $permissive) -and ($exception -in $exceptions)
    }
    $id -in $permissive
}

# The files in a crate's folder that hold its license, as cargo ships them.
function Get-LicenseFiles($package) {
    $folder = Split-Path $package.manifest_path -Parent
    $found = @(Get-ChildItem -LiteralPath $folder -File |
        Where-Object { $_.Name -match "^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)" } |
        Sort-Object Name)
    $found
}

# Only what is linked into the program counts. What a proc macro needs runs while
# building and stays out of it.
function Get-LinkedPackages {
    $tree = cargo tree -p farpane -e normal,no-proc-macro --target $Target --prefix none --locked
    $wanted = $tree | ForEach-Object {
        if ($_ -match "^(\S+) v(\S+)") { "$($matches[1]) $($matches[2])" }
    } | Sort-Object -Unique
    $meta = cargo metadata --format-version 1 --locked | ConvertFrom-Json
    $members = @($meta.workspace_members)
    $meta.packages | Where-Object {
        $wanted -contains "$($_.name) $($_.version)" -and
        $_.id -notin $members -and
        # Proc macros run while building and are not linked.
        @($_.targets | Where-Object { $_.kind -ne "proc-macro" }).Count -gt 0
    } | Sort-Object name, version
}

function Get-TextHash([string]$text) {
    [BitConverter]::ToString([Security.Cryptography.SHA256]::HashData(
        [Text.Encoding]::UTF8.GetBytes($text))).Replace("-", "")
}

# The folders with license texts that were looked at, each with its files. Every file
# must be as it was then: one that is changed, missing or new fails the build.
function Get-ReviewedTexts([string]$root) {
    $reviewed = @{}
    foreach ($line in [IO.File]::ReadAllLines("$root/SHA256SUMS")) {
        $sum, $file = $line -split "  ", 2
        $reviewed[$file] = $sum
    }
    $wrong = @()
    $there = @(Get-ChildItem -LiteralPath $root -Directory | Get-ChildItem -File -Recurse | ForEach-Object {
        [IO.Path]::GetRelativePath($root, $_.FullName).Replace("\", "/")
    })
    foreach ($file in $there) {
        # Git can give the lines another end.
        $sum = Get-TextHash ([IO.File]::ReadAllText("$root/$file").Replace("`r`n", "`n"))
        if ($sum -ne $reviewed[$file]) { $wrong += "$file is not the one that was looked at" }
    }
    $wrong += @($reviewed.Keys | Where-Object { $_ -notin $there } | ForEach-Object { "$_ is missing" })
    if ($wrong) { throw "Look at these license texts, then correct SHA256SUMS:`r`n  " + ($wrong -join "`r`n  ") }
    $there | Group-Object { $_.Split("/")[0] } -AsHashTable -AsString
}

# Only when run as a script, so that the checks above can be run on their own.
if ($MyInvocation.InvocationName -eq ".") { return }
if (!$Output) { throw "Give the file to write with -Output." }
$Output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)

$accepted = @()
if (Test-Path $AcceptedFile) {
    $accepted = @(Get-Content $AcceptedFile | ForEach-Object { $_ -replace "#.*", "" } |
        ForEach-Object { $_.Trim() } | Where-Object { $_ })
}

$packages = @(Push-Location $PSScriptRoot\..; try { Get-LinkedPackages } finally { Pop-Location })
if ($packages.Count -eq 0) { throw "cargo tree found no packages." }

$refused = @()
$missing = @()
$reviewed = Get-ReviewedTexts "$PSScriptRoot/license-texts"
$unsure = @()
$texts = [ordered]@{}
$sections = foreach ($package in $packages) {
    $name = "$($package.name) $($package.version)"
    $license = $package.license
    $allowed = $license -and (Test-LicenseExpression $license)
    if (!$allowed) {
        if ($accepted -contains $name) {
            $unsure += "$name ($license) is accepted in licenses-accepted.txt"
        } else {
            $refused += "$name : $(if ($license) { $license } else { 'no license given' })"
            continue
        }
    }
    $files = @(Get-LicenseFiles $package)
    $lines = @("== $name", "License: $license", "Source: $($package.repository ?? $package.homepage ?? 'unknown')")
    if ($files.Count -eq 0) {
        # Then a copy from the package's repository is given, which was looked at for
        # this version. A notice is never made up, so without one the build fails.
        $folder = "$PSScriptRoot/license-texts/$($package.name)-$($package.version)"
        if (!$reviewed["$($package.name)-$($package.version)"]) {
            $missing += "$name : $($package.repository)"
            continue
        }
        $lines += "The package has no license file. $([IO.File]::ReadAllText("$folder/SOURCE.txt").Trim())"
        $files = @(Get-ChildItem -LiteralPath $folder -File | Where-Object Name -ne "SOURCE.txt" | Sort-Object Name)
        if ($files.Count -eq 0) { throw "$folder has no license text." }
    }
    foreach ($file in $files) {
        $body = [IO.File]::ReadAllText($file.FullName).TrimEnd()
        $hash = Get-TextHash $body
        if (!$texts.Contains($hash)) { $texts[$hash] = $body }
        $lines += "File: $($file.Name), the text below as [$($hash.Substring(0, 12))]"
    }
    $lines -join "`r`n"
}

if ($refused) {
    throw "These crates are not under a permissive license. Accept one in licenses-accepted.txt only after reading it:`r`n  " + ($refused -join "`r`n  ")
}

if ($missing) {
    throw "These crates ship no license text. Put the files from the packaged revision of the repository, and a SOURCE.txt that says where they are from, into installer\license-texts\<name>-<version>, look at them, and add them to SHA256SUMS there:`r`n  " + ($missing -join "`r`n  ")
}

$program = if ($Target -match "windows") { "farpane.exe" } else { "farpane" }
$head = @(
    "Third-party Rust crates in $program, for $Target, as cargo metadata",
    "and cargo tree gave them when this was made. Each license text is written once, under",
    "its hash, and each crate names its texts.",
    ""
)
$body = @($sections | Where-Object { $_ })
$texts_out = $texts.GetEnumerator() | ForEach-Object {
    "[$($_.Key.Substring(0, 12))]`r`n$($_.Value)`r`n"
}
$text = ($head + $body + @("", "License texts", "") + $texts_out) -join "`r`n"
[IO.File]::WriteAllText($Output, $text + "`r`n", [Text.UTF8Encoding]::new($false))

foreach ($line in $unsure) { Write-Warning $line }
"$($packages.Count) crates, $($texts.Count) license texts, written to $Output"
