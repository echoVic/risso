param([switch]$TraceInstallerStartup)

$ErrorActionPreference = 'Stop'
$installer = Join-Path (Split-Path -Parent $PSScriptRoot) 'install.ps1'

if ($TraceInstallerStartup) {
    function Write-TracedInstaller([string]$Source, [string]$Destination) {
        $tokens = $null
        $errors = $null
        $ast = [System.Management.Automation.Language.Parser]::ParseInput($Source, [ref]$tokens, [ref]$errors)
        if ($errors.Count) { throw 'Cannot parse installer source' }

        $markers = @{}
        foreach ($block in $ast.FindAll({ param($node)
            $node -is [System.Management.Automation.Language.NamedBlockAst] -or
            $node -is [System.Management.Automation.Language.StatementBlockAst]
        }, $true)) {
            foreach ($statement in $block.Statements) {
                $extent = $statement.Extent
                $markers[$extent.StartOffset] = "[Console]::WriteLine('PS51 statement ms={0} line=$($extent.StartLineNumber) column=$($extent.StartColumnNumber)', `$traceClock.ElapsedMilliseconds); "
            }
        }
        # Insert from the end to preserve the offsets and line numbers of the original source.
        foreach ($offset in ($markers.Keys | Sort-Object -Descending)) {
            $Source = $Source.Insert($offset, $markers[$offset])
        }
        $null = [System.Management.Automation.Language.Parser]::ParseInput($Source, [ref]$tokens, [ref]$errors)
        if ($errors.Count) { throw 'Cannot parse installer with statement markers' }
        [IO.File]::WriteAllText($Destination, $Source)
    }

    function Invoke-StartupCase([string]$Name, [string]$Script, [string]$ProfilePath,
        [switch]$Reduced, [switch]$DefaultInstallDir, [switch]$Legacy) {
        $cwd = Join-Path $traceRoot $Name
        $bin = Join-Path $cwd 'bin'
        $earlier = Join-Path $cwd 'earlier'
        $null = [IO.Directory]::CreateDirectory($bin)
        $null = [IO.Directory]::CreateDirectory($earlier)

        $settings = [Diagnostics.ProcessStartInfo]::new()
        $settings.FileName = Join-Path $PSHOME 'powershell.exe'
        $settings.Arguments = '-NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + $wrapper + '"'
        $settings.WorkingDirectory = $cwd
        $settings.UseShellExecute = $false
        $settings.RedirectStandardOutput = $true
        $settings.RedirectStandardError = $true
        $environment = $settings.EnvironmentVariables
        if ($Reduced) {
            $environment.Clear()
            # Node's Windows launcher fills these in from the parent when present.
            foreach ($key in 'HOMEDRIVE', 'HOMEPATH', 'LOGONSERVER', 'SYSTEMDRIVE', 'USERDOMAIN', 'USERNAME', 'WINDIR') {
                $value = [Environment]::GetEnvironmentVariable($key)
                if ($null -ne $value) { $environment[$key] = $value }
            }
            $environment['SystemRoot'] = $env:SystemRoot
            $environment['PATH'] = "$earlier;$bin;$(Join-Path $env:SystemRoot 'System32')"
            $environment['PATHEXT'] = '.COM;.EXE;.BAT;.CMD'
        }
        # Keep installer inputs controlled even when retaining the rest of the runner environment.
        foreach ($key in 'RISSO_HOME', 'ORCA_HOME', 'RISSO_REPO', 'ORCA_REPO', 'ORCA_VERSION', 'INSTALL_DIR') {
            $environment.Remove($key)
        }
        $null = [IO.Directory]::CreateDirectory($ProfilePath)
        $localAppData = $ProfilePath
        $temp = $ProfilePath
        if ($DefaultInstallDir) {
            $localAppData = Join-Path $ProfilePath 'AppData\Local'
            $temp = Join-Path $localAppData 'Temp'
            $null = [IO.Directory]::CreateDirectory($temp)
        }
        $environment['USERPROFILE'] = $ProfilePath
        $environment['LOCALAPPDATA'] = $localAppData
        $environment['TEMP'] = $temp
        $environment['TMP'] = $temp
        if (-not $DefaultInstallDir) { $environment['INSTALL_DIR'] = $bin }
        if ($Legacy) {
            $environment['ORCA_VERSION'] = 'v0.5.34'
        } else {
            $environment['RISSO_VERSION'] = 'v0.6.0'
        }
        $environment['RISSO_TEST_INSTALLER'] = $Script
        $environment['RISSO_TEST_SERVER'] = 'http://127.0.0.1'

        Write-Output "PS51 case $Name"
        $names = $environment.Keys | Where-Object { $_ -cmatch '^[a-zA-Z_][a-zA-Z0-9_()]*$' } | Sort-Object
        Write-Output ('PS51 environment names: ' + ($names -join ' '))
        $process = [Diagnostics.Process]::new()
        $process.StartInfo = $settings
        $started = $false
        try {
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $started = $process.Start()
            $stdout = $process.StandardOutput.ReadToEndAsync()
            $null = $process.StandardError.ReadToEndAsync()
            $finished = $process.WaitForExit(45000)
            if (-not $finished) {
                $process.Kill()
                $null = $process.WaitForExit(3000)
            }
            $elapsed = $clock.ElapsedMilliseconds
            if ($stdout.Wait(3000)) {
                # Emit only probe records. Installer output and exception messages can contain paths.
                $stdout.Result -split '\r?\n' | Where-Object {
                    $_ -cmatch '^PS51 (wrapper|installer-start|statement|request-start|installer-error) ms=\d+( line=\d+ column=\d+)?( type=[a-zA-Z.]+)?$'
                }
            }
            if ($finished) {
                Write-Output "PS51 case $Name end ms=$elapsed exit=$($process.ExitCode)"
            } else {
                Write-Output "PS51 case $Name timed out"
            }
        } catch {
            Write-Output "PS51 case $Name process error type=$($_.Exception.GetType().Name)"
        } finally {
            if ($started -and -not $process.HasExited) { $process.Kill() }
            $process.Dispose()
        }
    }

    $traceRoot = Join-Path ([IO.Path]::GetTempPath()) ('risso-startup-probe-' + [guid]::NewGuid())
    try {
        $null = [IO.Directory]::CreateDirectory($traceRoot)
        $wrapper = Join-Path $traceRoot 'startup-wrapper.ps1'
        $wrapperSource = @'
$traceClock = [Diagnostics.Stopwatch]::StartNew()
[Console]::WriteLine('PS51 wrapper ms={0}', $traceClock.ElapsedMilliseconds)
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -ne 5 -or $PSVersionTable.PSVersion.Minor -ne 1) { exit 3 }
function Invoke-WebRequest {
    param([switch]$UseBasicParsing, [uri]$Uri, [string]$OutFile)
    if ($Uri.Scheme -ne 'https' -or $Uri.Host -ne 'github.com') { throw 'Unexpected download origin' }
    [Console]::WriteLine('PS51 request-start ms={0}', $traceClock.ElapsedMilliseconds)
    throw 'Startup probe reached the first request'
}
try {
    [Console]::WriteLine('PS51 installer-start ms={0}', $traceClock.ElapsedMilliseconds)
    & $env:RISSO_TEST_INSTALLER -NonInteractive
    exit 2
} catch {
    if ($_.Exception.Message -eq 'Startup probe reached the first request') { exit 0 }
    [Console]::WriteLine(('PS51 installer-error ms={0} line={1} column={2} type={3}' -f $traceClock.ElapsedMilliseconds,
        $_.InvocationInfo.ScriptLineNumber, $_.InvocationInfo.OffsetInLine, $_.Exception.GetType().Name))
    exit 1
}
'@
        [IO.File]::WriteAllText($wrapper, $wrapperSource)
        $current = Join-Path $traceRoot 'current-install.ps1'
        $legacy = Join-Path $traceRoot 'v0.5.34-install.ps1'
        Write-TracedInstaller ([IO.File]::ReadAllText($installer)) $current
        $legacySource = (& git -C (Split-Path -Parent $installer) show 'v0.5.34:install.ps1' 2>$null) -join "`n"
        if ($LASTEXITCODE -ne 0) { throw 'Cannot read v0.5.34 installer' }
        Write-TracedInstaller $legacySource $legacy

        Invoke-StartupCase 'current-reduced-control' $installer (Join-Path $traceRoot 'control-profile') -Reduced
        foreach ($source in @(@{ Name = 'current'; Script = $current }, @{ Name = 'v0.5.34'; Script = $legacy })) {
            $isLegacy = $source.Name -eq 'v0.5.34'
            foreach ($mode in 'reduced', 'ordinary') {
                $label = "$($source.Name)-$mode"
                $profilePath = Join-Path $traceRoot "$label-profile"
                $isReduced = $mode -eq 'reduced'
                Invoke-StartupCase "$label-fresh" $source.Script $profilePath -Reduced:$isReduced -Legacy:$isLegacy
                Invoke-StartupCase "$label-reused" $source.Script $profilePath -Reduced:$isReduced -Legacy:$isLegacy
            }
        }

        # Also time the default locations that a first install and an Orca upgrade use.
        $profilePath = Join-Path $traceRoot 'ordinary-default-profile'
        Invoke-StartupCase 'current-ordinary-default-fresh' $current $profilePath -DefaultInstallDir
        $null = [IO.Directory]::CreateDirectory((Join-Path $profilePath '.orca\windows-capabilities'))
        $installDir = Join-Path $profilePath 'AppData\Local\Programs\Orca\bin'
        $null = [IO.Directory]::CreateDirectory($installDir)
        [IO.File]::WriteAllText((Join-Path $installDir 'orca.exe'), 'fixture')
        Invoke-StartupCase 'current-ordinary-default-upgrade' $current $profilePath -DefaultInstallDir
    } catch {
        Write-Output "PS51 probe setup error line=$($_.InvocationInfo.ScriptLineNumber) type=$($_.Exception.GetType().Name)"
    } finally {
        Remove-Item -LiteralPath $traceRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
    exit 0
}

$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($installer, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw "$errors" }
$probe = $ast.Find({ param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Get-OrcaVersion'
}, $true)
if (-not $probe) { throw 'Get-OrcaVersion is missing' }
. ([scriptblock]::Create($probe.Extent.Text))

$dir = Join-Path ([IO.Path]::GetTempPath()) ('orca-alias-probe-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $dir | Out-Null
try {
    $exe = Join-Path $dir 'orca.cmd'
    Set-Content $exe -Encoding Ascii -Value @('@echo off', 'echo orca 0.5.34', 'echo legacy launcher warning 1>&2', 'exit /b 0')
    $version = Get-OrcaVersion $exe
    if ($version -ne 'orca 0.5.34') { throw "Unexpected version: $version" }
    Set-Content $exe -Encoding Ascii -Value @('@echo off', 'exit /b 1')
    $version = Get-OrcaVersion $exe
    if ($null -ne $version) { throw "Failed probe returned: $version" }
    Write-Output 'Legacy Orca alias probe passed with ErrorActionPreference=Stop'
    exit 0
} finally {
    Remove-Item -LiteralPath $dir -Recurse -Force
}
