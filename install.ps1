[CmdletBinding()]
param(
    [string]$Repo = $(if (-not [string]::IsNullOrEmpty($env:RISSO_REPO)) { $env:RISSO_REPO } elseif (-not [string]::IsNullOrEmpty($env:ORCA_REPO)) { $env:ORCA_REPO } else { "echoVic/risso" }),
    [string]$Version = $(if (-not [string]::IsNullOrEmpty($env:RISSO_VERSION)) { $env:RISSO_VERSION } elseif (-not [string]::IsNullOrEmpty($env:ORCA_VERSION)) { $env:ORCA_VERSION } else { "latest" }),
    [string]$InstallDir = $env:INSTALL_DIR,
    [int]$WaitForPid = 0,
    [switch]$SetupSandbox,
    [switch]$RepairSandbox,
    [switch]$RemoveSandbox,
    # The Windows updater passes this switch. The installer never prompts.
    [switch]$NonInteractive
)

$ErrorActionPreference = "Stop"

function Get-OrcaVersion([string]$Executable) {
    & {
        # Windows PowerShell 5.1 converts redirected native stderr to errors.
        $ErrorActionPreference = 'Continue'
        $PSNativeCommandUseErrorActionPreference = $false
        $null | & $Executable --version 2>$null
    } | Select-Object -First 1
}

function Get-OrcaTarget {
    $architecture = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
    switch ($architecture) {
        "x64" { return "x86_64-pc-windows-msvc" }
        "arm64" { return "aarch64-pc-windows-msvc" }
        default { throw "Unsupported Windows architecture: $architecture" }
    }
}

function Get-ReleasePath([string]$RequestedVersion) {
    if ($RequestedVersion -eq "latest") {
        return "latest/download"
    }
    if ($RequestedVersion.StartsWith("v")) {
        return "download/$RequestedVersion"
    }
    return "download/v$RequestedVersion"
}

function Resolve-RissoHome([string]$AccountHome) {
    function Get-HomeDirectoryTarget([string]$Path, [int]$Links = 0) {
        if ($Links -ge 40) { return $null }
        $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
        if ($null -eq $item -or -not $item.PSIsContainer) { return $null }
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            # Windows PowerShell 5.1 exposes the junction or symlink as Target.
            $target = @($item.Target)[0]
            if ([string]::IsNullOrEmpty($target)) { return $null }
            if ($target.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase)) {
                $target = '\\' + $target.Substring(8)
            } elseif ($target.StartsWith('\\?\', [StringComparison]::OrdinalIgnoreCase) -or
                $target.StartsWith('\\.\', [StringComparison]::OrdinalIgnoreCase)) {
                $target = $target.Substring(4)
            }
            if (-not [IO.Path]::IsPathRooted($target)) {
                $target = Join-Path $item.Parent.FullName $target
            }
            return Get-HomeDirectoryTarget ([IO.Path]::GetFullPath($target)) ($Links + 1)
        }
        if ($null -eq $item.Parent) { return $item.FullName }
        $parent = Get-HomeDirectoryTarget $item.Parent.FullName $Links
        if ($null -eq $parent) { return $null }
        return Join-Path $parent $item.Name
    }

    $override = if ($null -ne $env:RISSO_HOME) { $env:RISSO_HOME } else { $env:ORCA_HOME }
    if (-not [string]::IsNullOrWhiteSpace($override)) { return $override }
    $rissoHome = Join-Path $AccountHome ".risso"
    if ((Test-Path -LiteralPath $rissoHome -PathType Container) -and (
        (Test-Path -LiteralPath (Join-Path $rissoHome ".risso-home") -PathType Leaf) -or
        (Test-Path -LiteralPath (Join-Path $rissoHome "migrated-from-orca.json") -PathType Leaf)
    )) { return $rissoHome }
    $legacyHome = Join-Path $AccountHome ".orca"
    $legacyTarget = Get-HomeDirectoryTarget $legacyHome
    if ($null -ne $legacyTarget -and -not [string]::Equals(
        $legacyTarget,
        (Get-HomeDirectoryTarget $rissoHome),
        [StringComparison]::OrdinalIgnoreCase
    )) {
        return $legacyHome
    }
    return $rissoHome
}

function Resolve-InstallDir([string]$LocalAppData) {
    $legacyDir = Join-Path $LocalAppData "Programs/Orca/bin"
    if (Test-Path -LiteralPath (Join-Path $legacyDir "orca.exe") -PathType Leaf) { return $legacyDir }
    return Join-Path $LocalAppData "Programs/Risso/bin"
}

function Install-OrcaBinary([string]$Source, [string]$Destination, [switch]$Alias) {
    $backup = "$Destination.previous"
    Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $Destination) {
        Move-Item -LiteralPath $Destination -Destination $backup -Force
    }
    try {
        if ($Alias) {
            try {
                New-Item -ItemType HardLink -Path $Destination -Target $Source -ErrorAction Stop | Out-Null
            }
            catch {
                Copy-Item -LiteralPath $Source -Destination $Destination
            }
        } else {
            Move-Item -LiteralPath $Source -Destination $Destination -Force
        }
        Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
    }
    catch {
        if ((Test-Path -LiteralPath $backup) -and -not (Test-Path -LiteralPath $Destination)) {
            Move-Item -LiteralPath $backup -Destination $Destination -Force
        }
        throw
    }
}

function Install-OrcaAlias([string]$Source, [string]$AliasPath) {
    if ($env:RISSO_NO_ORCA_ALIAS -eq "1") { return }
    $entry = Get-Item -LiteralPath $AliasPath -Force -ErrorAction SilentlyContinue
    if ($null -ne $entry) {
        if ($entry.PSIsContainer -or (Get-OrcaVersion $entry.FullName) -cnotmatch '^(orca 0\.|risso )') {
            Write-Host "Left existing command at $AliasPath in place."
            return
        }
    } else {
        $oldOrca = Get-Command orca -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $oldOrca -or (Get-OrcaVersion $oldOrca.Source) -cnotmatch '^orca 0\.') { return }
    }

    Install-OrcaBinary $Source $AliasPath -Alias
    Write-Host "Installed Orca alias at $AliasPath. Set RISSO_NO_ORCA_ALIAS=1 to skip it."
}

if ($WaitForPid -gt 0) {
    Wait-Process -Id $WaitForPid -ErrorAction SilentlyContinue
}

if (($SetupSandbox -and $RepairSandbox) -or ($SetupSandbox -and $RemoveSandbox) -or ($RepairSandbox -and $RemoveSandbox)) {
    throw "SetupSandbox, RepairSandbox, and RemoveSandbox are mutually exclusive"
}

if (-not $InstallDir) { $InstallDir = Resolve-InstallDir $env:LOCALAPPDATA }
$stateDir = Join-Path (Resolve-RissoHome $env:USERPROFILE) "windows-capabilities"
$setupHelperPath = Join-Path $InstallDir "risso-windows-sandbox-setup.exe"
if (-not (Test-Path -LiteralPath $setupHelperPath -PathType Leaf)) {
    $setupHelperPath = Join-Path $InstallDir "orca-windows-sandbox-setup.exe"
}

if ($RemoveSandbox) {
    if (-not (Test-Path -LiteralPath $setupHelperPath -PathType Leaf)) {
        Write-Host "Windows sandbox setup helper is not installed; nothing to remove."
        return
    }
    if (-not (Test-Path -LiteralPath $stateDir -PathType Container)) {
        Write-Host "Windows sandbox state is absent; nothing to remove."
        return
    }
    $removeRequest = @{
        version = 1
        operation = "remove"
        state_dir = $stateDir
        workspace = (Get-Location).Path
    } | ConvertTo-Json -Compress
    $removeResponse = $removeRequest | & $setupHelperPath
    if ($LASTEXITCODE -ne 0) {
        throw "Windows sandbox removal failed: $removeResponse"
    }
    $parsedRemoveResponse = $removeResponse | ConvertFrom-Json
    if (-not $parsedRemoveResponse.ok) {
        throw "Windows sandbox removal failed: $($parsedRemoveResponse.error)"
    }
    if ($parsedRemoveResponse.removed) {
        Write-Host "Windows sandbox capability removed for $((Get-Location).Path)"
    } else {
        Write-Host "Windows sandbox capability was already absent for $((Get-Location).Path)"
    }
    return
}

$target = Get-OrcaTarget
$prefix = "risso"
$archiveName = "$prefix-$target.zip"
$releasePath = Get-ReleasePath $Version
$baseUrl = "https://github.com/$Repo/releases/$releasePath"
$tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("risso-install-" + [guid]::NewGuid().ToString("N"))
$archivePath = Join-Path $tempDir $archiveName
$extractDir = Join-Path $tempDir "extract"

New-Item -ItemType Directory -Path $tempDir | Out-Null
try {
    Write-Host "Downloading Risso for $target"
    # Use child scopes so Invoke-Expression callers keep their progress preference.
    try {
        & {
            $ProgressPreference = "SilentlyContinue"
            Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$archiveName" -OutFile $archivePath
        }
    }
    catch {
        if ($_.Exception.Response.StatusCode -ne 404) { throw }
        $rissoArchiveName = $archiveName
        $prefix = "orca"
        $archiveName = "$prefix-$target.zip"
        $archivePath = Join-Path $tempDir $archiveName
        Write-Host "Downloading legacy archive $archiveName"
        try {
            & {
                $ProgressPreference = "SilentlyContinue"
                Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$archiveName" -OutFile $archivePath
            }
        }
        catch {
            if ($_.Exception.Response.StatusCode -eq 404) {
                throw "No release archives for version ${Version}: $rissoArchiveName and $archiveName returned HTTP 404."
            }
            throw
        }
    }
    $checksumName = "$archiveName.sha256"
    $checksumPath = Join-Path $tempDir $checksumName
    & {
        $ProgressPreference = "SilentlyContinue"
        Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$checksumName" -OutFile $checksumPath
    }

    $expected = ((Get-Content -LiteralPath $checksumPath -Raw).Trim() -split "\s+")[0].ToLowerInvariant()
    if ($expected -notmatch "^[0-9a-f]{64}$") {
        throw "Invalid checksum file for $archiveName"
    }
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $archivePath).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
        throw "Checksum mismatch for $archiveName (expected $expected, got $actual)"
    }

    Expand-Archive -LiteralPath $archivePath -DestinationPath $extractDir -Force
    $bundleMembers = @(
        "$prefix.exe",
        "$prefix-windows-runner.exe",
        "$prefix-windows-sandbox-setup.exe",
        "LICENSE"
    )
    foreach ($member in $bundleMembers) {
        $memberPath = Join-Path $extractDir $member
        if (-not (Test-Path -LiteralPath $memberPath -PathType Leaf)) {
            throw "$archiveName did not contain required bundle member $member"
        }
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    foreach ($member in $bundleMembers) {
        $sourcePath = Join-Path $extractDir $member
        $destinationPath = Join-Path $InstallDir $member
        Install-OrcaBinary $sourcePath $destinationPath
    }
    $installPath = Join-Path $InstallDir "$prefix.exe"
    if ($prefix -eq "risso") {
        $aliasPath = Join-Path $InstallDir "orca.exe"
        Install-OrcaAlias $installPath $aliasPath
        $oldOrca = Get-Command orca -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($oldOrca) {
            $oldVersion = Get-OrcaVersion $oldOrca.Source
            if ($oldVersion -cmatch '^orca 0\.') {
                Write-Host "$($oldOrca.Source) still runs older Orca ($oldVersion)."
            }
        }
    }
    Write-Host "Installed $installPath and native Windows helpers"

    if ($SetupSandbox -or $RepairSandbox) {
        $setupHelperPath = Join-Path $InstallDir "$prefix-windows-sandbox-setup.exe"
        New-Item -ItemType Directory -Force -Path $stateDir | Out-Null
        $setupRequest = @{
            version = 1
            operation = if ($RepairSandbox) { "repair" } else { "provision" }
            state_dir = $stateDir
            workspace = (Get-Location).Path
        } | ConvertTo-Json -Compress
        $setupResponse = $setupRequest | & $setupHelperPath
        if ($LASTEXITCODE -ne 0) {
            throw "Windows sandbox setup failed: $setupResponse"
        }
        $parsedSetupResponse = $setupResponse | ConvertFrom-Json
        if (-not $parsedSetupResponse.ok) {
            throw "Windows sandbox setup failed: $($parsedSetupResponse.error)"
        }
        Write-Host "Windows sandbox capability receipt ready in $stateDir"
    }

    $pathEntries = $env:PATH -split ";"
    if ($pathEntries -notcontains $InstallDir) {
        Write-Host "Add $InstallDir to PATH to run $prefix from any directory."
    }
    & $installPath --version
}
finally {
    Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue
}
