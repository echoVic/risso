$ErrorActionPreference = 'Stop'
$installer = Join-Path $PSScriptRoot '../install.ps1'
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($installer, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw ($errors | Out-String) }
$definition = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Resolve-RissoHome' }, $true)
. ([scriptblock]::Create($definition.Extent.Text))
$account = Join-Path ([IO.Path]::GetTempPath()) ("risso-resolver-" + [guid]::NewGuid())
$oldRisso, $oldOrca = $env:RISSO_HOME, $env:ORCA_HOME
try {
    $env:RISSO_HOME = $null
    $env:ORCA_HOME = $null
    $risso = Join-Path $account '.risso'
    $orca = Join-Path $account '.orca'
    New-Item -ItemType Directory -Path $risso, $orca | Out-Null
    Set-Content -LiteralPath (Join-Path $risso 'config.toml') -Value '# stray'
    if ((Resolve-RissoHome $account) -ne $orca) { throw 'Stray directory replaced Orca home' }
    foreach ($name in @('.risso-home', 'migrated-from-orca.json')) {
        $marker = Join-Path $risso $name
        New-Item -ItemType File -Path $marker | Out-Null
        if ((Resolve-RissoHome $account) -ne $risso) { throw "Marker $name did not select Risso" }
        Remove-Item -LiteralPath $marker -Force
    }
    $external = Join-Path $account 'external-home'
    New-Item -ItemType Directory -Path $external | Out-Null
    New-Item -ItemType Junction -Path $orca -Target $external | Out-Null
    if ((Resolve-RissoHome $account) -ne $orca) { throw 'External Orca junction was ignored' }
    Remove-Item -LiteralPath $orca -Force
    New-Item -ItemType Junction -Path $orca -Target $risso | Out-Null
    New-Item -ItemType File -Path (Join-Path $risso '.risso-home') | Out-Null
    if ((Resolve-RissoHome $account) -ne $risso) { throw 'Compatibility junction replaced the Risso home' }
    Remove-Item -LiteralPath (Join-Path $risso '.risso-home') -Force
    Write-Output 'PowerShell home resolution passed'
} finally {
    $env:RISSO_HOME, $env:ORCA_HOME = $oldRisso, $oldOrca
    Remove-Item -LiteralPath $account -Recurse -Force
}
