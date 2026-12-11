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

    function Invoke-StartupCase([string]$Name, [string]$Script,
        [ValidateSet('Default', 'Unset', 'Isolated', 'IsolatedAndAllUsers', 'Runner')][string]$ModulePath = 'Default',
        [switch]$Ordinary, [switch]$RunnerAnalysisCache, [switch]$ColdAnalysisCache,
        [switch]$CheckArchiveCmdlets) {
        $cwd = Join-Path $traceRoot $Name
        $bin = Join-Path $cwd 'bin'
        $earlier = Join-Path $cwd 'earlier'
        $profilePath = Join-Path $cwd 'profile'
        $null = [IO.Directory]::CreateDirectory($bin)
        $null = [IO.Directory]::CreateDirectory($earlier)
        $null = [IO.Directory]::CreateDirectory($profilePath)

        Write-Output "PS51 case $Name"

        $settings = [Diagnostics.ProcessStartInfo]::new()
        $settings.FileName = Join-Path $PSHOME 'powershell.exe'
        $settings.Arguments = '-NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + $wrapper + '"'
        $settings.Arguments += ' -AllUsersModules "' + $allUsersModules + '"'
        if ($CheckArchiveCmdlets) { $settings.Arguments += ' -CheckArchiveCmdlets' }
        $settings.WorkingDirectory = $cwd
        $settings.UseShellExecute = $false
        $settings.RedirectStandardOutput = $true
        $settings.RedirectStandardError = $true
        $environment = $settings.EnvironmentVariables
        if (-not $Ordinary) {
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
        foreach ($key in 'RISSO_HOME', 'ORCA_HOME', 'RISSO_REPO', 'ORCA_REPO', 'ORCA_VERSION') {
            $environment.Remove($key)
        }
        foreach ($key in 'USERPROFILE', 'LOCALAPPDATA', 'TEMP', 'TMP') { $environment[$key] = $profilePath }
        $environment['INSTALL_DIR'] = $bin
        $environment['RISSO_VERSION'] = 'v0.6.0'
        $environment['RISSO_TEST_INSTALLER'] = $Script
        $environment['RISSO_TEST_SERVER'] = 'http://127.0.0.1'

        if ($ModulePath -eq 'Unset') {
            $environment.Remove('PSModulePath')
        } elseif ($ModulePath -in 'Isolated', 'IsolatedAndAllUsers') {
            $environment['PSModulePath'] = Join-Path $profilePath 'Documents\WindowsPowerShell\Modules'
            if ($ModulePath -eq 'IsolatedAndAllUsers') {
                $environment['PSModulePath'] += ';' + $allUsersModules
            }
        } elseif ($ModulePath -eq 'Runner') {
            if ([string]::IsNullOrWhiteSpace($env:PSModulePath)) {
                Write-Output 'PS51 case skipped because PSModulePath is unavailable'
                return
            }
            $environment['PSModulePath'] = $env:PSModulePath
        }
        if ($ColdAnalysisCache) {
            $environment.Remove('PSModuleAnalysisCachePath')
        } elseif ($Ordinary -or $RunnerAnalysisCache) {
            # Use the cache for comparison without letting this child update the runner's copy.
            $cachePath = $env:PSModuleAnalysisCachePath
            if (-not [IO.File]::Exists($cachePath)) {
                Write-Output 'PS51 case skipped because the runner module analysis cache is unavailable'
                return
            }
            $cacheCopy = Join-Path $cwd 'ModuleAnalysisCache'
            try {
                [IO.File]::Copy($cachePath, $cacheCopy)
            } catch {
                Write-Output "PS51 cache copy error type=$($_.Exception.GetType().Name)"
                return
            }
            $environment['PSModuleAnalysisCachePath'] = $cacheCopy
        }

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
            $finished = $process.WaitForExit(40000)
            if (-not $finished) {
                $process.Kill()
                $null = $process.WaitForExit(3000)
            }
            $elapsed = $clock.ElapsedMilliseconds
            if ($stdout.Wait(3000)) {
                # Emit only probe records. Installer output and exception messages can contain paths.
                $stdout.Result -split '\r?\n' | Where-Object {
                    $_ -cmatch '^PS51 (wrapper|installer-start|statement|request-start|cmdlets-ready|installer-error) ms=\d+( line=\d+ column=\d+)?( type=[a-zA-Z.]+)?$' -or
                    $_ -cmatch '^PS51 module path includes AllUsers=(True|False)$'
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
        $allUsersModules = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'WindowsPowerShell\Modules'
        $wrapper = Join-Path $traceRoot 'startup-wrapper.ps1'
        $wrapperSource = @'
param([string]$AllUsersModules, [switch]$CheckArchiveCmdlets)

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
    [Console]::WriteLine('PS51 module path includes AllUsers={0}', $allUsersModules -in ($env:PSModulePath -split ';'))
    try {
        [Console]::WriteLine('PS51 installer-start ms={0}', $traceClock.ElapsedMilliseconds)
        & $env:RISSO_TEST_INSTALLER -NonInteractive
        exit 2
    } catch {
        if ($_.Exception.Message -ne 'Startup probe reached the first request') { throw }
    }
    if ($CheckArchiveCmdlets) {
        $inputFile = [IO.Path]::Combine($env:TEMP, 'input.txt')
        $archive = [IO.Path]::Combine($env:TEMP, 'test.zip')
        $outputDir = [IO.Path]::Combine($env:TEMP, 'extracted')
        $outputFile = [IO.Path]::Combine($outputDir, 'input.txt')
        [IO.File]::WriteAllText($inputFile, 'archive fixture')
        Compress-Archive -LiteralPath $inputFile -DestinationPath $archive
        Expand-Archive -LiteralPath $archive -DestinationPath $outputDir
        if ((Get-FileHash -LiteralPath $inputFile).Hash -ne (Get-FileHash -LiteralPath $outputFile).Hash) {
            throw 'Archive verification failed'
        }
        $null = Get-Command -Name 'Microsoft.PowerShell.Utility\Invoke-WebRequest'
        [Console]::WriteLine('PS51 cmdlets-ready ms={0}', $traceClock.ElapsedMilliseconds)
    }
    exit 0
} catch {
    [Console]::WriteLine(('PS51 installer-error ms={0} line={1} column={2} type={3}' -f $traceClock.ElapsedMilliseconds,
        $_.InvocationInfo.ScriptLineNumber, $_.InvocationInfo.OffsetInLine, $_.Exception.GetType().Name))
    exit 1
}
'@
        [IO.File]::WriteAllText($wrapper, $wrapperSource)
        $current = Join-Path $traceRoot 'current-install.ps1'
        Write-TracedInstaller ([IO.File]::ReadAllText($installer)) $current

        Invoke-StartupCase 'reduced-default' $current
        Invoke-StartupCase 'reduced-isolated-module-path' $current -ModulePath Isolated -CheckArchiveCmdlets
        Invoke-StartupCase 'reduced-isolated-plus-all-users' $current -ModulePath IsolatedAndAllUsers
        Invoke-StartupCase 'reduced-runner-module-path-only' $current -ModulePath Runner
        Invoke-StartupCase 'reduced-runner-analysis-cache-only' $current -RunnerAnalysisCache
        Invoke-StartupCase 'reduced-both-runner-variables' $current -ModulePath Runner -RunnerAnalysisCache
        Invoke-StartupCase 'ordinary-runner-cache' $current -Ordinary
        Invoke-StartupCase 'ordinary-cold-cache' $current -Ordinary -ColdAnalysisCache
        Invoke-StartupCase 'ordinary-unset-module-path' $current -Ordinary -ModulePath Unset
        Invoke-StartupCase 'reduced-default-repeat' $current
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
