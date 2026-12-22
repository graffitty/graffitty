$candidate = Join-Path $env:LOCALAPPDATA 'Programs\Graffitty\tools\gft.exe'
if (Test-Path -LiteralPath $candidate -PathType Leaf) {
    $actual = & $candidate --version 2>$null
    # Any installed release is used: both ends are taken to speak one protocol.
    if ($LASTEXITCODE -eq 0 -and $actual -clike 'gft *') {
        [Console]::WriteLine("installed`n$candidate")
        exit 0
    }
}

# A live custom binary can be outside the release installation. A lock
# violation on the first byte also detects gft's exclusive whole-file lock.
$base = if ($env:XDG_STATE_HOME -and ($env:XDG_STATE_HOME -match '^(?:[A-Za-z]:[\\/]|[\\/]{2})')) { $env:XDG_STATE_HOME } else { $env:LOCALAPPDATA }
$state = Join-Path $base 'graffitty'
$descriptor = Join-Path $state 'server.json'
$lockFile = Join-Path $state 'server.lock'
if ([IO.File]::Exists($descriptor) -and [IO.File]::Exists($lockFile)) {
    $lock = [IO.File]::Open($lockFile, 'Open', 'ReadWrite', 'ReadWrite')
    try {
        $lock.Lock(0, 1)
    } catch [IO.IOException] {
        if (($_.Exception.GetBaseException().HResult -band 65535) -ne 33) { throw }
        [Console]::WriteLine("running")
    } finally {
        $lock.Dispose()
    }
}
exit 0
