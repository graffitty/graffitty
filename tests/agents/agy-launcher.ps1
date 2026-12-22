# Run in a fresh powershell.exe -NoProfile process. No AGY login or real profile required.
$ErrorActionPreference = 'Stop'
$env:GRAFFITTY_PANE = 't1'
$env:AGY_ENABLE_SHARED_SERVER = 'old'
$script:calls = [System.Collections.Generic.List[string]]::new()
function gft.exe {
    $script:calls.Add(('{0}|{1}|{2}' -f $env:AGY_ENABLE_SHARED_SERVER, ($args -join ','), ($input -join ',')))
    $global:LASTEXITCODE = 0
}
function agy { if ($MyInvocation.ExpectingInput) { $input | & gft.exe agent run agy @args } else { & gft.exe agent run agy @args } }
agy -p 'a b'
'hello' | agy -p x
'hello' | agy
agy | Out-String | Out-Null
$expected = @('old|agent,run,agy,-p,a b|', 'old|agent,run,agy,-p,x|hello', 'old|agent,run,agy|hello', 'old|agent,run,agy|')
if (-not [Console]::IsInputRedirected -and -not [Console]::IsOutputRedirected) {
    agy
    $expected += @('old|agent,run,agy|')
}
$env:GRAFFITTY_PANE = ''
agy
$expected += 'old|agent,run,agy|'
if (($script:calls -join ';') -ne ($expected -join ';')) {
    throw "Unexpected AGY calls: $script:calls"
}
Write-Output 'AGY launcher passed'
