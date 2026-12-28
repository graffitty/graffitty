# Run on Windows with pwsh -NoProfile -File packaging/windows/test_install.ps1
# (or powershell.exe). Downloads, gft, icacls, the Start menu shortcut, the
# Explorer menu and persistent PATH changes are mocked. Files are installed
# only under temporary USERPROFILE and LOCALAPPDATA directories.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 3.0
$source = Join-Path $PSScriptRoot '..\install.ps1'
$tokens = $null
$parseErrors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw ($parseErrors | Out-String) }
foreach ($definition in $ast.FindAll({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] }, $true)) {
    . ([ScriptBlock]::Create($definition.Extent.Text))
}
function Assert($Condition, $Message) { if (-not $Condition) { throw $Message } }
function Expect-Failure([ScriptBlock]$Action, [string]$Message, [string]$Pattern = $null) {
    $failed = $false
    $errorText = ''
    try { & $Action } catch { $failed = $true; $errorText = $_.Exception.Message }
    Assert $failed $Message
    if ($Pattern) {
        Assert ($errorText -match $Pattern) "$Message (got: $errorText)"
    }
}
function Write-Fixture([string]$Path, [string]$Text) {
    New-Item -ItemType Directory -Path (Split-Path $Path) -Force | Out-Null
    [IO.File]::WriteAllText($Path, $Text)
}
# Removes directories and junctions safely in both PowerShell 5.1 and 7 without
# following junction targets.
function Remove-TestTree([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if (-not $item) { return }
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        [IO.Directory]::Delete($Path)
        return
    }
    if ($item.PSIsContainer) {
        foreach ($child in @(Get-ChildItem -LiteralPath $Path -Force -ErrorAction SilentlyContinue)) {
            Remove-TestTree $child.FullName
        }
        [IO.Directory]::Delete($Path)
    } else {
        [IO.File]::SetAttributes($Path, [IO.FileAttributes]::Normal)
        [IO.File]::Delete($Path)
    }
}
function Test-IsJunction([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if (-not $item) { return $false }
    return [bool]($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -and ($item.LinkType -eq 'Junction')
}
function Get-JunctionTarget([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force
    $target = $item.Target
    if ($target -is [Array]) { $target = $target[0] }
    if (-not $target) { return $null }
    $target = [string]$target
    if ($target.StartsWith('\??\')) { $target = $target.Substring(4) }
    return [IO.Path]::GetFullPath($target).TrimEnd('\')
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
$root = Join-Path ([IO.Path]::GetTempPath()) ('graffitty-ps-test-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
$originalProfile = $env:USERPROFILE
$originalLocal = $env:LOCALAPPDATA
$originalState = $env:XDG_STATE_HOME
$originalVersion = $env:GRAFFITTY_VERSION
$originalReleases = $env:GRAFFITTY_RELEASES
$originalSkip = $env:GRAFFITTY_INSTALL_SKIP_IF_EXISTS
$originalHandoff = $env:GRAFFITTY_HANDOFF
$originalNoDesktop = $env:GRAFFITTY_NO_DESKTOP
$env:GRAFFITTY_RELEASES = $null
$env:GRAFFITTY_HANDOFF = $null
$env:GRAFFITTY_NO_DESKTOP = $null
$originalCulture = [Threading.Thread]::CurrentThread.CurrentUICulture
try {
    $env:USERPROFILE = Join-Path $root 'profile with spaces'
    $env:LOCALAPPDATA = Join-Path $root 'user with spaces'
    $env:XDG_STATE_HOME = Join-Path $root 'state'
    $standalone = Join-Path $env:USERPROFILE '.graffitty\packages\standalone'
    $releasesRoot = Join-Path $standalone 'releases'
    $currentLink = Join-Path $standalone 'current'
    $destination = Join-Path $env:LOCALAPPDATA 'Programs\Graffitty'
    $record = Join-Path $env:XDG_STATE_HOME 'graffitty\server.update.json'

    # Release archives: a complete one, a republished build, and one missing gft.
    $complete = Join-Path $root 'complete'
    foreach ($relative in @('Graffitty.exe', 'tools\gft.exe', 'tools\gft-gui.cmd', 'chromium-windows\libcef.dll', 'install-context-menu.ps1')) {
        Write-Fixture (Join-Path $complete "Graffitty\$relative") 'new'
    }
    $completeZip = Join-Path $root 'complete.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($complete, $completeZip)
    Write-Fixture (Join-Path $complete 'Graffitty\Graffitty.exe') 'republished'
    $republishedZip = Join-Path $root 'republished.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($complete, $republishedZip)
    $partial = Join-Path $root 'partial'
    Write-Fixture (Join-Path $partial 'Graffitty\Graffitty.exe') 'new'
    $partialZip = Join-Path $root 'partial.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($partial, $partialZip)
    $completeHash = (Get-FileHash $completeZip -Algorithm SHA256).Hash
    $republishedHash = (Get-FileHash $republishedZip -Algorithm SHA256).Hash

    # The real Explorer registration runs the bundled script as text, with the
    # installed executable.
    $menu = Join-Path $root 'menu'
    Write-Fixture (Join-Path $menu 'install-context-menu.ps1') 'param([string]$Executable) [IO.File]::WriteAllText((Join-Path (Split-Path $Executable) ''registered.txt''), $Executable)'
    Register-GraffittyContextMenu $menu
    Assert ([IO.File]::ReadAllText((Join-Path $menu 'registered.txt')) -eq (Join-Path $menu 'Graffitty.exe')) 'Explorer registration did not receive the executable'
    Register-GraffittyContextMenu (Join-Path $root 'no-such-bundle')

    # Every language's description decodes; unknown languages read English.
    foreach ($culture in @('en-US', 'fr-FR', 'pt-BR', 'es-ES', 'it-IT', 'ko-KR', 'ja-JP', 'de-DE', 'nb-NO', 'nn-NO', 'sv-SE', 'da-DK', 'fi-FI')) {
        [Threading.Thread]::CurrentThread.CurrentUICulture = $culture
        Assert ((Get-GraffittyDescription).Contains('Chromium')) "No shortcut description for $culture"
    }
    [Threading.Thread]::CurrentThread.CurrentUICulture = 'ko-KR'
    Assert ((Get-GraffittyDescription)[0] -eq [char]0xD130) 'Korean description is not decoded as UTF-8'
    [Threading.Thread]::CurrentThread.CurrentUICulture = 'fi-FI'
    Assert ((Get-GraffittyDescription).StartsWith('Terminals and')) 'Unknown language does not fall back to English'
    [Threading.Thread]::CurrentThread.CurrentUICulture = $originalCulture

    $script:mode = 'ok'
    $script:calls = @()
    $script:processes = @()
    $script:integrated = @()
    $script:messages = @()
    $script:tempDirectories = @()
    $script:tempFiles = @()
    $script:webRequests = 0
    $script:archiveRequests = 0
    $script:finishTarget = $null
    $script:finishReceipt = $null
    $script:window = $null
    $script:windowCloses = $false
    $archiveAddress = 'https://storage.example/builds/win-1.2.3-build7.bin'
    function Get-GraffittyPlatform { }
    # Exercise the Invoke-WebRequest fallback, which the mock below replaces.
    function Get-GraffittyCurl { return $null }
    # Avoid invoking fake text-fixture gft.exe for world updates.
    function Update-GraffittyWorlds { }
    function Write-Host {
        param(
            [Parameter(Position = 0, ValueFromRemainingArguments = $true)]$Object,
            [switch]$NoNewline,
            $Separator = ' ',
            $ForegroundColor,
            $BackgroundColor
        )
        $script:messages += (@($Object) -join $Separator)
    }
    function Write-Warning {
        param([Parameter(Position = 0, ValueFromRemainingArguments = $true)]$Message)
        $script:messages += (@($Message) -join ' ')
    }
    # The release listing is on the site; this release's archives are stored elsewhere.
    function Invoke-WebRequest {
        param([switch]$UseBasicParsing, $Uri, $OutFile, $TimeoutSec)
        $script:webRequests += 1
        # latest.txt is fetched to a file directly in the temporary directory;
        # everything else goes into the install's own temporary folder.
        if ((Split-Path (Split-Path $OutFile) -Leaf) -like 'graffitty-install-*') {
            $script:tempDirectories += Split-Path $OutFile
        } else {
            $script:tempFiles += $OutFile
        }
        if ($script:mode -eq 'network-failure') { throw 'Download failed' }
        $payload = switch ($script:mode) {
            'missing-payload' { $partialZip }
            'republished' { $republishedZip }
            default { $completeZip }
        }
        if ($Uri -eq 'https://graffitty.com/releases/latest.txt') {
            [IO.File]::WriteAllText($OutFile, "v1.2.3`r`n")
        } elseif ($Uri -match '^https://graffitty\.com/releases/v1\.2\.[0-9]+\.txt$') {
            # The archive is stored on another host under another name: only
            # the line's address says where. Other platforms share the file,
            # and the lines end in CRLF.
            $hash = (Get-FileHash $payload -Algorithm SHA256).Hash
            $line = "$hash  graffitty-windows-x64.zip  $archiveAddress"
            switch ($script:mode) {
                'bad-hash' { $line = ('0' * 64) + "  graffitty-windows-x64.zip  $archiveAddress" }
                'missing-hash' { $line = "$hash  unrelated.zip  $archiveAddress" }
                'duplicate-hash' { $line += "`r`n$line" }
                'http-address' { $line = "$hash  graffitty-windows-x64.zip  http://storage.example/builds/win-1.2.3-build7.bin" }
            }
            $others = @(
                (('a' * 64) + '  graffitty-macos-arm64.tar.gz  https://storage.example/builds/mac-1.2.3.bin'),
                (('b' * 64) + '  graffitty-linux-x86_64.tar.gz  linux/x86_64.tar.gz')
            )
            [IO.File]::WriteAllText($OutFile, (@($others[0], $line, $others[1]) -join "`r`n") + "`r`n")
        } else {
            Assert ($Uri -eq $archiveAddress) "Wrong archive URL: $Uri"
            $script:archiveRequests += 1
            Copy-Item -LiteralPath $payload -Destination $OutFile
        }
    }
    function Start-Process {
        param($FilePath, $ArgumentList, [switch]$Wait, [switch]$PassThru, $WindowStyle)
        # -Wait would also wait for the server that `finish` starts, forever.
        Assert ($PassThru -and -not $Wait) 'Tools must be awaited by their own process only'
        $call = (Split-Path $FilePath -Leaf) + ' ' + ($ArgumentList -join ' ')
        $script:calls += $call
        $code = 0
        if ($call -eq 'gft.exe internal update finish') {
            $script:finishTarget = if (Test-IsJunction $destination) { Get-JunctionTarget $destination } else { $null }
            $script:finishReceipt = Read-Installed '.archive-sha256'
            if ($script:window) { Remove-Item -LiteralPath $record -ErrorAction SilentlyContinue }
        } elseif ($call -eq 'gft.exe --version' -or $call -eq 'gft.exe internal update prepare') {
            # Recorded in $script:calls. Only a window that works in the old fixed folder needs prepare.
            if ($call -like '*prepare' -and $script:window) {
                if ($script:windowCloses) {
                    $script:window.Kill()
                    $script:window.WaitForExit()
                }
                Write-Fixture $record '{}'
            }
        } else {
            Assert ($call.StartsWith('icacls.exe ')) "Unexpected program: $call"
            $quotedChromium = @($ArgumentList | Where-Object { $_ -like '"*\chromium-windows"' })
            Assert ($quotedChromium.Count -eq 1) "Sandbox path must be quoted: $($ArgumentList -join ' ')"
            $chromiumPath = $quotedChromium[0].Trim('"')
            Assert ($chromiumPath.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) "Sandbox path escaped test root: $chromiumPath"
            if ($script:mode -eq 'icacls-failure') { $code = 5 }
        }
        $process = [pscustomobject]@{ ExitCode = $code; Handle = [IntPtr]::Zero; Awaited = $false }
        $process | Add-Member -MemberType ScriptMethod -Name WaitForExit -Value { $this.Awaited = $true }
        $script:processes += $process
        return $process
    }
    function Add-GraffittyPath {
        param($Tools)
        Assert ($Tools -eq (Join-Path $destination 'tools')) 'Wrong PATH entry'
        $script:integrated += 'path'
    }
    function New-GraffittyShortcut {
        param($Executable)
        Assert ($Executable -eq (Join-Path $destination 'Graffitty.exe')) 'Wrong shortcut target'
        $script:integrated += 'shortcut'
    }
    function Register-GraffittyContextMenu {
        param($Destination)
        Assert ($Destination -eq $destination) 'Wrong Explorer menu destination'
        $script:integrated += 'menu'
    }
    # What the user owns, outside the install directory: an upgrade never changes it.
    $userFiles = @(
        (Join-Path $root 'config\graffitty\client.toml'),
        (Join-Path $root 'config\graffitty\server.toml'),
        (Join-Path $root 'data\graffitty\worlds\mine\world.json')
    )
    function Write-UserFiles {
        foreach ($file in $userFiles + @((Join-Path $env:LOCALAPPDATA 'graffitty\server.json'), (Join-Path $env:LOCALAPPDATA 'graffitty\auth.json'))) {
            Write-Fixture $file 'mine'
        }
    }
    function Assert-UserFilesKept {
        foreach ($file in $userFiles + @((Join-Path $env:LOCALAPPDATA 'graffitty\server.json'), (Join-Path $env:LOCALAPPDATA 'graffitty\auth.json'))) {
            Assert ((Test-Path -LiteralPath $file) -and [IO.File]::ReadAllText($file) -eq 'mine') "The upgrade changed the user's $file"
        }
    }
    function Hold-ServerLock {
        $path = Join-Path (Split-Path $record) 'server.lock'
        Write-Fixture $path ''
        return [IO.File]::Open($path, 'Open', 'ReadWrite', 'None')
    }
    # Simulates an older fixed-directory installation at %LOCALAPPDATA%\Programs\Graffitty.
    function Install-OldFixed {
        foreach ($relative in @('Graffitty.exe', 'tools\gft.exe', 'tools\gft-gui.cmd', 'tools\gft-gui.exe', 'retired.dat', 'tools\gft.exe.old-1',
                'filetree\plugins\dropped\init.lua', 'shell-integration\old.ps1', 'chromium-windows\VkLayer_khronos_validation.dll',
                'unins000.exe', 'unins000.dat')) {
            Write-Fixture (Join-Path $destination $relative) 'old'
        }
        Write-Fixture (Join-Path $destination 'my-user-file.txt') 'keep-me'
        Write-UserFiles
    }
    function Read-Installed([string]$Relative) {
        $file = Join-Path $destination $Relative
        if (Test-Path -LiteralPath $file) { return [IO.File]::ReadAllText($file) }
        return $null
    }
    function Assert-ActiveRelease([string]$VersionPrefix, [string]$ExpectedHash) {
        Assert (Test-IsJunction $currentLink) "standalone\\current is not a junction at $currentLink"
        Assert (Test-IsJunction $destination) "Programs\\Graffitty is not a junction at $destination"
        $currentTarget = Get-JunctionTarget $currentLink
        $destTarget = Get-JunctionTarget $destination
        Assert ($currentTarget -ieq $destTarget) "Junctions disagree: current=$currentTarget destination=$destTarget"
        $expectedParent = [IO.Path]::GetFullPath($releasesRoot).TrimEnd('\')
        $actualParent = [IO.Path]::GetFullPath((Split-Path $currentTarget -Parent)).TrimEnd('\')
        Assert ($actualParent -ieq $expectedParent) "Active release is not under $expectedParent (got $currentTarget)"
        $leaf = Split-Path $currentTarget -Leaf
        Assert ($leaf -match ('^v?' + [regex]::Escape($VersionPrefix) + '-[0-9A-Za-z._-]+$')) "Release folder name does not match <version>-<unique>: $leaf"
        $marker = Join-Path $currentTarget '.archive-sha256'
        Assert (Test-Path -LiteralPath $marker -PathType Leaf) 'Managed release marker .archive-sha256 is missing'
        Assert (([IO.File]::ReadAllText($marker).Trim()) -eq $ExpectedHash) 'Managed release marker .archive-sha256 does not match archive hash'
        return $currentTarget
    }

    Assert ((Get-GraffittyReleaseTag '1.2.3' 'https://graffitty.com/releases') -eq 'v1.2.3') 'Version normalization failed'
    Assert ((Get-GraffittyReleaseTag 'latest' 'https://graffitty.com/releases') -eq 'v1.2.3') 'Latest release failed'
    Assert ((Get-GraffittyReleaseTag 'v1.2.3-rc.1' 'https://graffitty.com/releases') -eq 'v1.2.3-rc.1') 'Prerelease failed'
    Expect-Failure { Get-GraffittyReleaseTag '../bad' 'https://graffitty.com/releases' } 'Unsafe tag accepted'
    $tools = 'C:\User With Spaces\Programs\Graffitty\tools'
    Assert ((Get-GraffittyUpdatedPath '' $tools) -eq $tools) 'Empty PATH failed'
    Assert ((Get-GraffittyUpdatedPath 'C:\Other' $tools) -eq ('C:\Other;' + $tools)) 'Existing PATH lost'
    Assert ((Get-GraffittyUpdatedPath ($tools.ToUpper() + '\;C:\Other') $tools) -eq ($tools.ToUpper() + '\;C:\Other')) 'Duplicate PATH entry added'

    # A release listing in a local directory; the address is relative to it
    # and the stored file has another name than the archive.
    $listing = Join-Path $root 'listing'
    Write-Fixture (Join-Path $listing 'latest.txt') "v1.2.3`r`n"
    Write-Fixture (Join-Path $listing 'v1.2.3.txt') "$completeHash  graffitty-windows-x64.zip  files/win.bin`n"
    New-Item -ItemType Directory -Path (Join-Path $listing 'files') -Force | Out-Null
    Copy-Item -LiteralPath $completeZip -Destination (Join-Path $listing 'files\win.bin')

    # One line per archive: checksum, name, address.
    $lines = Join-Path $root 'lines.txt'
    $mac = ('a' * 64) + '  graffitty-macos-arm64.tar.gz  https://storage.example/mac.bin'
    [IO.File]::WriteAllText($lines, "$mac`r`n$completeHash  graffitty-windows-x64.zip  https://storage.example/win.bin`r`n")
    $entry = Get-GraffittyReleaseEntry $lines 'graffitty-windows-x64.zip' 'https://graffitty.com/releases'
    Assert ($entry.Hash -eq $completeHash -and $entry.Address -eq 'https://storage.example/win.bin') 'Another platform or CRLF confused the listing'
    [IO.File]::WriteAllText($lines, "$completeHash  graffitty-windows-x64.zip  files/win.bin`n")
    Assert ((Get-GraffittyReleaseEntry $lines 'graffitty-windows-x64.zip' 'https://graffitty.com/releases').Address -eq 'https://graffitty.com/releases/files/win.bin') 'A relative address was not resolved against the listing'
    [IO.File]::WriteAllText($lines, "$completeHash  graffitty-windows-x64.zip  C:\Releases\win.bin`n")
    Assert ((Get-GraffittyReleaseEntry $lines 'graffitty-windows-x64.zip' 'https://graffitty.com/releases').Address -eq 'C:\Releases\win.bin') 'An absolute path was changed'
    [IO.File]::WriteAllText($lines, "$completeHash  graffitty-windows-x64.zip  http://storage.example/win.bin`n")
    Expect-Failure { Get-GraffittyReleaseEntry $lines 'graffitty-windows-x64.zip' 'https://graffitty.com/releases' } 'An http address was accepted'
    [IO.File]::WriteAllText($lines, "$mac`n")
    Expect-Failure { Get-GraffittyReleaseEntry $lines 'graffitty-windows-x64.zip' 'https://graffitty.com/releases' } 'A listing without this platform was accepted'

    $cases = @(
        'fresh', 'reinstall', 'upgrade-running-default', 'upgrade-running-handoff',
        'migrate-old-fixed', 'migrate-old-fixed-locked', 'migrate-old-fixed-window', 'migrate-old-fixed-window-stays', 'safety-unmanaged-destination',
        'retention-and-locked', 'icacls-failure',
        'local-listing', 'relative-listing', 'http-listing', 'missing-tag',
        'http-address', 'missing-payload', 'bad-hash', 'missing-hash', 'duplicate-hash', 'network-failure'
    )
    foreach ($case in $cases) {
        $script:mode = $case
        $script:calls = @()
        $script:processes = @()
        $script:integrated = @()
        $script:messages = @()
        $script:finishTarget = $null
        $script:finishReceipt = $null
        Remove-TestTree $env:USERPROFILE
        Remove-TestTree $env:LOCALAPPDATA
        Remove-TestTree $env:XDG_STATE_HOME
        $env:GRAFFITTY_VERSION = '1.2.3'
        $env:GRAFFITTY_INSTALL_SKIP_IF_EXISTS = $null
        $env:GRAFFITTY_RELEASES = $null
        $env:GRAFFITTY_HANDOFF = $null
        $env:GRAFFITTY_NO_DESKTOP = $null
        $script:webRequests = 0
        $script:archiveRequests = 0
        $held = $null
        $running = $null
        $serverLock = $null
        try {
            switch ($case) {
                'fresh' {
                    Install-Graffitty
                    $active = Assert-ActiveRelease '1.2.3' $completeHash
                    Assert ((Read-Installed 'tools\gft.exe') -eq 'new') 'Fresh install copied nothing'
                    Assert (($script:calls -join '|') -match '^icacls\.exe ') 'A fresh install must only configure the sandbox'
                    Assert (-not ($script:calls -contains 'gft.exe internal update prepare')) 'Fresh install must never park'
                    Assert (-not ($script:calls -contains 'gft.exe internal update finish')) 'Default install must not run update finish'
                    Assert (($script:integrated -join ',') -eq 'shortcut,menu,path') 'Fresh install did not integrate'
                    Assert ($script:archiveRequests -eq 1) 'The archive was not fetched from the address in the listing'
                    $shipped = @([IO.Directory]::GetFiles((Join-Path $complete 'Graffitty'), '*', 'AllDirectories')).Count
                    Assert (@([IO.Directory]::GetFiles($active, '*', 'AllDirectories')).Count -eq ($shipped + 1)) 'Unexpected files beside the payload and its receipt'
                }
                'reinstall' {
                    Install-Graffitty
                    $rel1 = Assert-ActiveRelease '1.2.3' $completeHash
                    Write-Fixture (Join-Path $rel1 'Graffitty.exe') 'locally modified'

                    # Default reinstall fetches again into a new unique release and keeps previous.
                    Install-Graffitty
                    $rel2 = Assert-ActiveRelease '1.2.3' $completeHash
                    Assert ($rel2 -ine $rel1) 'Reinstall reused the previous release directory'
                    Assert ((Read-Installed 'Graffitty.exe') -eq 'new') 'A default reinstall did not restore the published executable'
                    Assert ($script:archiveRequests -eq 2) 'A default reinstall did not fetch the archive again'
                    Assert (Test-Path -LiteralPath $rel1 -PathType Container) 'Previous release was not kept on reinstall'

                    # Checksum match with SKIP_IF_EXISTS=1 and default HANDOFF=0 skips download and does not call finish.
                    $serverLock = Hold-ServerLock
                    $script:calls = @()
                    $script:integrated = @()
                    $env:GRAFFITTY_INSTALL_SKIP_IF_EXISTS = '1'
                    $env:GRAFFITTY_HANDOFF = '0'
                    Install-Graffitty
                    Assert ($script:archiveRequests -eq 2 -and $script:calls.Count -eq 0 -and $script:integrated.Count -eq 0) 'An identical archive was not skipped when handoff is off'
                    Assert ((Get-JunctionTarget $destination) -ieq $rel2) 'Skip changed the active release'

                    # An older installer may have left live terminals parked.
                    Write-Fixture $record '{}'
                    try {
                        Install-Graffitty
                        Assert ($script:calls[-1] -eq 'gft.exe internal update finish') 'Parked sessions were left behind'
                        Assert ($script:archiveRequests -eq 2) 'Parked recovery downloaded an identical release'
                    } finally {
                        Remove-Item -LiteralPath $record
                    }

                    # Checksum match with SKIP_IF_EXISTS=1 and opt-in HANDOFF=1 still runs finish without re-downloading.
                    $script:calls = @()
                    $script:finishTarget = $null
                    $env:GRAFFITTY_HANDOFF = '1'
                    Install-Graffitty
                    Assert ($script:archiveRequests -eq 2) 'Checksum match with handoff re-downloaded the archive'
                    Assert (-not ($script:calls -contains 'gft.exe internal update prepare')) 'Opt-in handoff must never park'
                    Assert ($script:calls[-1] -eq 'gft.exe internal update finish') 'Opt-in handoff did not run finish on checksum match'
                    Assert ($script:finishTarget -ieq $rel2) 'Finish ran against the wrong release on checksum match'

                    # Republished archive under the same tag installs into a new release and runs finish AFTER installing.
                    $script:calls = @()
                    $script:finishTarget = $null
                    $script:finishReceipt = $null
                    $script:mode = 'republished'
                    Install-Graffitty
                    $rel3 = Assert-ActiveRelease '1.2.3' $republishedHash
                    Assert ($rel3 -ine $rel2) 'Republished release did not use a fresh release directory'
                    Assert ($script:archiveRequests -eq 3 -and (Read-Installed 'Graffitty.exe') -eq 'republished') 'The new build under the same tag was skipped'
                    Assert (-not ($script:calls -contains 'gft.exe internal update prepare')) 'Republishing must never park'
                    Assert ($script:calls[-1] -eq 'gft.exe internal update finish') 'Republishing with handoff did not run finish'
                    Assert ($script:finishTarget -ieq $rel3) 'Finish ran before junctions switched to the new release'
                    Assert ($null -ne $script:finishReceipt -and $script:finishReceipt.Trim() -eq $republishedHash) 'Finish ran before the new release receipt was written'
                    Assert (Test-Path -LiteralPath $rel2 -PathType Container) 'Previous release was not kept after republish'
                }
                'upgrade-running-default' {
                    $script:mode = 'ok'
                    Write-UserFiles
                    $env:GRAFFITTY_VERSION = '1.2.2'
                    Install-Graffitty
                    $rel1 = Assert-ActiveRelease '1.2.2' $completeHash

                    # Server is running and active release binary is locked; default installs without parking or restarting.
                    $serverLock = Hold-ServerLock
                    $held = [IO.File]::Open((Join-Path $rel1 'tools\gft.exe'), 'Open', 'Read', 'None')
                    $script:calls = @()
                    $script:messages = @()
                    $env:GRAFFITTY_VERSION = '1.2.3'
                    $env:GRAFFITTY_HANDOFF = $null
                    $out1 = @(Install-Graffitty)
                    $rel2 = Assert-ActiveRelease '1.2.3' $completeHash
                    Assert ($rel2 -ine $rel1) 'Upgrade did not create a new release directory'
                    Assert (-not ($script:calls -contains 'gft.exe internal update prepare')) 'Default upgrade parked the running server'
                    Assert (-not ($script:calls -contains 'gft.exe internal update finish')) 'Default upgrade ran finish without opt-in'
                    $text1 = (@($script:messages) + @($out1)) -join "`n"
                    Assert ($text1 -match 'gft server restart --relaunch') "Default upgrade did not print restart advice (got: $text1)"
                    Assert (Test-Path -LiteralPath (Join-Path $rel1 'tools\gft.exe')) 'Locked previous release was removed'
                    Assert-UserFilesKept

                    # Explicit GRAFFITTY_HANDOFF=0 also leaves running server untouched and prints advice.
                    $script:calls = @()
                    $script:messages = @()
                    $script:mode = 'republished'
                    $env:GRAFFITTY_HANDOFF = '0'
                    $out2 = @(Install-Graffitty)
                    $rel3 = Assert-ActiveRelease '1.2.3' $republishedHash
                    Assert ($rel3 -ine $rel2) 'Explicit handoff=0 upgrade did not create a new release'
                    Assert (-not ($script:calls -contains 'gft.exe internal update prepare')) 'GRAFFITTY_HANDOFF=0 parked the running server'
                    Assert (-not ($script:calls -contains 'gft.exe internal update finish')) 'GRAFFITTY_HANDOFF=0 ran update finish'
                    $text2 = (@($script:messages) + @($out2)) -join "`n"
                    Assert ($text2 -match 'gft server restart --relaunch') "GRAFFITTY_HANDOFF=0 did not print restart advice (got: $text2)"
                    Assert (Test-Path -LiteralPath (Join-Path $rel1 'tools\gft.exe')) 'Locked in-use release was removed'
                    Assert (Test-Path -LiteralPath $rel2 -PathType Container) 'Previous release was removed'
                }
                'upgrade-running-handoff' {
                    $script:mode = 'ok'
                    Write-UserFiles
                    $env:GRAFFITTY_VERSION = '1.2.2'
                    Install-Graffitty
                    $rel1 = Assert-ActiveRelease '1.2.2' $completeHash

                    $serverLock = Hold-ServerLock
                    $held = [IO.File]::Open((Join-Path $rel1 'tools\gft.exe'), 'Open', 'Read', 'None')
                    $script:calls = @()
                    $script:processes = @()
                    $script:finishTarget = $null
                    $script:finishReceipt = $null
                    $script:mode = 'republished'
                    $env:GRAFFITTY_VERSION = '1.2.3'
                    $env:GRAFFITTY_HANDOFF = '1'
                    Install-Graffitty
                    $rel2 = Assert-ActiveRelease '1.2.3' $republishedHash
                    Assert ((Read-Installed 'Graffitty.exe') -eq 'republished' -and (Read-Installed 'tools\gft.exe') -eq 'new') 'Opt-in handoff upgrade left old files'
                    Assert (-not ($script:calls -contains 'gft.exe internal update prepare')) 'Opt-in handoff must never park before install'
                    Assert ($script:calls[-1] -eq 'gft.exe internal update finish') 'Opt-in handoff did not run finish last'
                    Assert (@($script:calls | Where-Object { $_ -like '*finish' }).Count -eq 1) 'Ran finish more than once'
                    Assert ($script:finishTarget -ieq $rel2) 'Finish ran before junctions switched to the new release'
                    Assert ($null -ne $script:finishReceipt -and $script:finishReceipt.Trim() -eq $republishedHash) 'Finish ran before the new release marker was written'
                    Assert (@($script:processes | Where-Object { -not $_.Awaited }).Count -eq 0) 'A tool was not awaited before the installer went on'
                    Assert (Test-Path -LiteralPath (Join-Path $rel1 'tools\gft.exe')) 'Locked previous release was removed'
                    Assert-UserFilesKept
                }
                'migrate-old-fixed' {
                    Install-OldFixed
                    $script:mode = 'ok'
                    Install-Graffitty
                    $active = Assert-ActiveRelease '1.2.3' $completeHash
                    Assert ((Read-Installed 'Graffitty.exe') -eq 'new' -and (Read-Installed 'tools\gft.exe') -eq 'new') 'Migrated upgrade left old files active'
                    Assert ($null -eq (Read-Installed 'retired.dat')) 'A retired file survived in the new release'
                    Assert ($null -eq (Read-Installed 'filetree\plugins\dropped\init.lua')) 'Dropped plugin survived in the new release'
                    Assert (-not ($script:calls -contains 'gft.exe internal update prepare')) 'Migration must not park'
                    Assert (-not ($script:calls -contains 'gft.exe internal update finish')) 'Default migration must not call finish'
                    $migratedDirs = @(Get-ChildItem -LiteralPath $releasesRoot -Force -Directory | Where-Object {
                        [IO.Path]::GetFullPath($_.FullName).TrimEnd('\') -ine $active
                    })
                    Assert ($migratedDirs.Count -eq 1) "Expected 1 migrated previous release under $releasesRoot, found $($migratedDirs.Count)"
                    $migrated = $migratedDirs[0].FullName
                    Assert ([IO.File]::ReadAllText((Join-Path $migrated 'Graffitty.exe')) -eq 'old') 'Migrated previous release lost Graffitty.exe'
                    Assert ([IO.File]::ReadAllText((Join-Path $migrated 'unins000.exe')) -eq 'old') 'Migrated previous release lost unins000.exe'
                    Assert ([IO.File]::ReadAllText((Join-Path $migrated 'my-user-file.txt')) -eq 'keep-me') 'Migration deleted a user file inside the old fixed directory'
                    Assert-UserFilesKept
                }
                'migrate-old-fixed-locked' {
                    Install-OldFixed
                    $script:mode = 'ok'
                    $held = [IO.File]::Open((Join-Path $destination 'tools\gft-gui.cmd'), 'Open', 'Read', 'None')
                    Expect-Failure { Install-Graffitty } 'Migrated over a locked old fixed install directory' 'in use|locked|close|running|migrat|move'
                    Assert (-not (Test-IsJunction $destination)) 'Locked old fixed directory was turned into a junction'
                    Assert ((Read-Installed 'Graffitty.exe') -eq 'old' -and (Read-Installed 'tools\gft.exe') -eq 'old') 'Old fixed directory files were altered after lock failure'
                    Assert ((Read-Installed 'my-user-file.txt') -eq 'keep-me') 'User file in locked old fixed directory was lost'
                    Assert (-not (Test-IsJunction $currentLink)) 'Failed migration left an active standalone\current junction'
                    Assert (-not ($script:calls -contains 'gft.exe internal update finish')) 'Failed migration ran finish'
                    Assert-UserFilesKept
                }
                { $_ -like 'migrate-old-fixed-window*' } {
                    # A window of 0.0.15 works in the installation folder.
                    foreach ($outcome in $(if ($case -like '*-stays') { 'opted-out', 'stays' } else { 'closes' })) {
                        Remove-TestTree $env:LOCALAPPDATA
                        Remove-TestTree $env:USERPROFILE
                        Install-OldFixed
                        $script:mode = 'ok'
                        $script:calls = @()
                        $script:windowCloses = $outcome -eq 'closes'
                        $info = [Diagnostics.ProcessStartInfo]::new("$env:SystemRoot\System32\PING.EXE", '-n 60 127.0.0.1')
                        $info.WorkingDirectory = $destination
                        $info.UseShellExecute = $false
                        $info.CreateNoWindow = $true
                        $info.RedirectStandardOutput = $true
                        $script:window = [Diagnostics.Process]::Start($info)
                        $server = Hold-ServerLock
                        try {
                            Start-Sleep -Milliseconds 300
                            $env:GRAFFITTY_HANDOFF = if ($outcome -eq 'opted-out') { '0' } else { $null }
                            if ($outcome -eq 'closes') {
                                Install-Graffitty
                                Assert-ActiveRelease '1.2.3' $completeHash | Out-Null
                                Assert (@($script:calls | Where-Object { $_ -like '*prepare' }).Count -eq 1) 'The window was not asked to close once'
                                Assert ($script:calls[-1] -eq 'gft.exe internal update finish') 'The windows were not reopened'
                                Assert ($null -ne $script:finishTarget) 'The windows reopened before the new release was active'
                            } else {
                                Expect-Failure { Install-Graffitty } 'Moved a folder a window works in' 'close it and retry'
                                Assert (-not (Test-IsJunction $destination)) 'The old folder became a junction'
                                Assert ((Read-Installed 'Graffitty.exe') -eq 'old') 'The old version changed'
                                Assert (-not (Test-IsJunction $currentLink)) 'A failed migration left a release link'
                                $expected = if ($outcome -eq 'stays') { 1 } else { 0 }
                                foreach ($step in 'prepare', 'finish') {
                                    Assert (@($script:calls | Where-Object { $_ -like "*$step" }).Count -eq $expected) "$outcome ran $step a wrong number of times"
                                }
                            }
                            Assert-UserFilesKept
                        } finally {
                            $server.Dispose()
                            if (-not $script:window.HasExited) { $script:window.Kill(); $script:window.WaitForExit() }
                            $script:window = $null
                            $env:GRAFFITTY_HANDOFF = $null
                        }
                    }
                }
                'safety-unmanaged-destination' {
                    $script:mode = 'ok'

                    # 1. Non-empty directory without Graffitty binaries must never be deleted or replaced.
                    Write-Fixture (Join-Path $destination 'user-note.txt') 'mine'
                    Expect-Failure { Install-Graffitty } 'Replaced an unmanaged non-empty directory at Programs\Graffitty'
                    Assert (-not (Test-IsJunction $destination)) 'Unmanaged directory was replaced with a junction'
                    Assert ([IO.File]::ReadAllText((Join-Path $destination 'user-note.txt')) -eq 'mine') 'User file in unmanaged directory was lost'
                    Assert (-not (Test-IsJunction $currentLink)) 'Failed unmanaged check activated standalone\current'
                    Remove-TestTree $env:LOCALAPPDATA
                    Remove-TestTree $env:USERPROFILE

                    # 2. Regular file at destination must never be deleted or replaced.
                    Write-Fixture $destination 'plain-file'
                    Expect-Failure { Install-Graffitty } 'Replaced a regular file at Programs\Graffitty'
                    Assert ([IO.File]::Exists($destination) -and [IO.File]::ReadAllText($destination) -eq 'plain-file') 'Regular file at destination was altered'
                    Remove-TestTree $env:LOCALAPPDATA
                    Remove-TestTree $env:USERPROFILE

                    # 3. Foreign junction at destination pointing outside standalone must not be retargeted.
                    $foreign = Join-Path $root 'foreign-target'
                    Write-Fixture (Join-Path $foreign 'keep.txt') 'foreign'
                    New-Item -ItemType Directory -Path (Split-Path $destination) -Force | Out-Null
                    New-Item -ItemType Junction -Path $destination -Target $foreign | Out-Null
                    Expect-Failure { Install-Graffitty } 'Retargeted a foreign junction at Programs\Graffitty'
                    Assert ((Get-JunctionTarget $destination) -ieq ([IO.Path]::GetFullPath($foreign).TrimEnd('\'))) 'Foreign junction target was changed'
                    Assert ([IO.File]::ReadAllText((Join-Path $foreign 'keep.txt')) -eq 'foreign') 'Foreign target files were changed'
                    Remove-TestTree $env:LOCALAPPDATA
                    Remove-TestTree $env:USERPROFILE
                    Remove-TestTree $foreign

                    # 4. Real directory at standalone\current must not be deleted or replaced.
                    Write-Fixture (Join-Path $currentLink 'keep.txt') 'keep-current'
                    Expect-Failure { Install-Graffitty } 'Replaced a real directory at standalone\current'
                    Assert (-not (Test-IsJunction $currentLink)) 'Real standalone\current directory was replaced'
                    Assert ([IO.File]::ReadAllText((Join-Path $currentLink 'keep.txt')) -eq 'keep-current') 'File in real standalone\current was lost'
                }
                'retention-and-locked' {
                    $script:mode = 'ok'
                    # An unmanaged directory without .archive-sha256 must never be pruned.
                    $unmanaged = Join-Path $releasesRoot 'manual-keep'
                    Write-Fixture (Join-Path $unmanaged 'notes.txt') 'do-not-delete'

                    $env:GRAFFITTY_VERSION = '1.2.0'
                    Install-Graffitty
                    $rel0 = Assert-ActiveRelease '1.2.0' $completeHash
                    (Get-Item -LiteralPath $rel0).LastWriteTimeUtc = [DateTime]::UtcNow.AddMinutes(-20)

                    $env:GRAFFITTY_VERSION = '1.2.1'
                    Install-Graffitty
                    $rel1 = Assert-ActiveRelease '1.2.1' $completeHash
                    (Get-Item -LiteralPath $rel1).LastWriteTimeUtc = [DateTime]::UtcNow.AddMinutes(-15)
                    # Run a real Windows executable from rel1 to map its PE image (SEC_IMAGE),
                    # matching a draining holder where FileAccess.Read + FileShare.None still succeeds.
                    $rel1Gft = Join-Path $rel1 'tools\gft.exe'
                    Copy-Item -LiteralPath (Join-Path $env:SystemRoot 'System32\cmd.exe') -Destination $rel1Gft -Force
                    $psi = [Diagnostics.ProcessStartInfo]::new($rel1Gft, '/d /q')
                    $psi.WorkingDirectory = $root
                    $psi.UseShellExecute = $false
                    $psi.CreateNoWindow = $true
                    $psi.RedirectStandardInput = $true
                    $psi.RedirectStandardOutput = $true
                    $psi.RedirectStandardError = $true
                    $running = [Diagnostics.Process]::Start($psi)
                    Assert (-not $running.WaitForExit(100)) 'Simulated holder process exited before retention check'

                    $env:GRAFFITTY_VERSION = '1.2.2'
                    Install-Graffitty
                    $rel2 = Assert-ActiveRelease '1.2.2' $completeHash
                    (Get-Item -LiteralPath $rel2).LastWriteTimeUtc = [DateTime]::UtcNow.AddMinutes(-10)
                    Assert (-not (Test-Path -LiteralPath $rel0)) 'Older unlocked managed release was not pruned'

                    $env:GRAFFITTY_VERSION = '1.2.3'
                    Install-Graffitty
                    $rel3 = Assert-ActiveRelease '1.2.3' $completeHash
                    Assert (Test-Path -LiteralPath $rel3 -PathType Container) 'Current release missing'
                    Assert (Test-Path -LiteralPath $rel2 -PathType Container) 'Previous release was pruned'
                    Assert (Test-Path -LiteralPath $rel1Gft -PathType Leaf) 'Running in-use release executable was not retained'
                    Assert (Test-Path -LiteralPath (Join-Path $rel1 'Graffitty.exe') -PathType Leaf) 'Running in-use release sibling executable was deleted'
                    Assert (Test-Path -LiteralPath (Join-Path $rel1 'tools\gft-gui.cmd') -PathType Leaf) 'Running in-use release sibling script was deleted'
                    Assert (Test-Path -LiteralPath (Join-Path $rel1 '.archive-sha256') -PathType Leaf) 'Running in-use release lost its managed marker'
                    Assert ([IO.File]::ReadAllText((Join-Path $unmanaged 'notes.txt')) -eq 'do-not-delete') 'Unmanaged directory without .archive-sha256 was pruned'

                    # Once the holder process exits, a subsequent install prunes the older release.
                    $running.Kill()
                    Assert ($running.WaitForExit(5000)) 'Simulated holder process did not exit'
                    $running.Dispose()
                    $running = $null
                    $env:GRAFFITTY_VERSION = '1.2.4'
                    Install-Graffitty
                    $rel4 = Assert-ActiveRelease '1.2.4' $completeHash
                    Assert (Test-Path -LiteralPath $rel4 -PathType Container) 'New current release missing'
                    Assert (Test-Path -LiteralPath $rel3 -PathType Container) 'New previous release missing'
                    Assert (-not (Test-Path -LiteralPath $rel1)) 'Previously running release was not pruned after process exit'
                    Assert (-not (Test-Path -LiteralPath $rel2)) 'Older previous release was not pruned'
                    Assert ([IO.File]::ReadAllText((Join-Path $unmanaged 'notes.txt')) -eq 'do-not-delete') 'Unmanaged directory was pruned on later install'
                }
                'icacls-failure' {
                    $script:mode = 'ok'
                    Install-Graffitty
                    $rel1 = Assert-ActiveRelease '1.2.3' $completeHash

                    $script:calls = @()
                    $script:integrated = @()
                    $script:mode = 'icacls-failure'
                    $env:GRAFFITTY_HANDOFF = '1'
                    Expect-Failure { Install-Graffitty } 'A sandbox failure was reported as success'
                    Assert ((Get-JunctionTarget $currentLink) -ieq $rel1) 'Sandbox failure altered standalone\current'
                    Assert ((Get-JunctionTarget $destination) -ieq $rel1) 'Sandbox failure altered Programs\Graffitty'
                    Assert ((Read-Installed 'Graffitty.exe') -eq 'new') 'Sandbox failure corrupted active release'
                    Assert ((Read-Installed '.archive-sha256').Trim() -eq $completeHash) 'Sandbox failure altered active release receipt'
                    Assert (-not ($script:calls -contains 'gft.exe internal update finish')) 'Sandbox failure still ran finish'
                    $leftover = @(Get-ChildItem -LiteralPath $releasesRoot -Force -Directory | Where-Object {
                        [IO.Path]::GetFullPath($_.FullName).TrimEnd('\') -ine $rel1
                    })
                    Assert ($leftover.Count -eq 0) "Failed release directory was left behind after icacls failure: $(($leftover | ForEach-Object { $_.Name }) -join ', ')"
                }
                'local-listing' {
                    # latest.txt, the checksums and the archive all come from a directory.
                    $env:GRAFFITTY_RELEASES = $listing
                    $env:GRAFFITTY_VERSION = $null
                    Install-Graffitty
                    $null = Assert-ActiveRelease '1.2.3' $completeHash
                    Assert ((Read-Installed 'tools\gft.exe') -eq 'new') 'A local listing installed nothing'
                    Assert ($script:webRequests -eq 0) 'A local listing made a web request'
                }
                { $_ -in @('relative-listing', 'http-listing') } {
                    $env:GRAFFITTY_RELEASES = if ($case -eq 'relative-listing') { 'releases' } else { 'http://graffitty.com/releases' }
                    Expect-Failure { Install-Graffitty } "GRAFFITTY_RELEASES was accepted in $case"
                    Assert ($script:webRequests -eq 0) 'Something was downloaded from a refused listing'
                    Assert ($script:calls.Count -eq 0) 'A refused listing ran a program'
                    Assert (-not (Test-Path -LiteralPath $destination)) 'A refused listing was installed'
                    Assert (-not (Test-Path -LiteralPath $currentLink)) 'A refused listing created standalone\current'
                }
                'http-address' {
                    $script:mode = 'ok'
                    Install-Graffitty
                    $rel1 = Assert-ActiveRelease '1.2.3' $completeHash
                    $script:calls = @()
                    $script:integrated = @()
                    $script:webRequests = 0
                    $script:archiveRequests = 0
                    $script:mode = 'http-address'
                    Expect-Failure { Install-Graffitty } 'An archive address that is not https was fetched'
                    Assert ($script:webRequests -eq 1 -and $script:archiveRequests -eq 0) 'More than the listing was requested for a refused address'
                    Assert ($script:calls.Count -eq 0) 'Refused address ran a program'
                    Assert ((Get-JunctionTarget $destination) -ieq $rel1) 'Active release changed for a refused address'
                }
                'missing-tag' {
                    $script:mode = 'ok'
                    Install-Graffitty
                    $rel1 = Assert-ActiveRelease '1.2.3' $completeHash
                    $script:calls = @()
                    $script:integrated = @()
                    $env:GRAFFITTY_RELEASES = $listing
                    $env:GRAFFITTY_VERSION = '9.9.9'
                    Expect-Failure { Install-Graffitty } 'A release the listing does not have was installed'
                    Assert ($script:calls.Count -eq 0) 'Missing release ran a program'
                    Assert ((Get-JunctionTarget $destination) -ieq $rel1) 'Active release changed for a missing release'
                }
                'missing-payload' {
                    $script:mode = 'ok'
                    Install-Graffitty
                    $rel1 = Assert-ActiveRelease '1.2.3' $completeHash
                    $script:calls = @()
                    $script:integrated = @()
                    $script:mode = 'missing-payload'
                    Expect-Failure { Install-Graffitty } 'An incomplete archive was installed'
                    Assert ($script:calls.Count -eq 0) 'Incomplete archive ran a program'
                    Assert ((Get-JunctionTarget $destination) -ieq $rel1) 'Incomplete archive changed active release'
                }
                default {
                    Expect-Failure { Install-Graffitty } "Case $case unexpectedly succeeded"
                    Assert ($script:calls.Count -eq 0) 'An unverified download ran a program'
                    Assert (-not (Test-Path -LiteralPath $destination)) 'An unverified download was installed'
                    Assert (-not (Test-Path -LiteralPath $currentLink)) 'An unverified download created standalone\current'
                }
            }
        } finally {
            if ($running) {
                try { if (-not $running.HasExited) { $running.Kill() } } catch { }
                try { $null = $running.WaitForExit(5000) } catch { }
                $running.Dispose()
            }
            if ($held) { $held.Dispose() }
            if ($serverLock) { $serverLock.Dispose() }
        }
        if ($case -notin @('fresh', 'reinstall', 'upgrade-running-default', 'upgrade-running-handoff', 'migrate-old-fixed', 'migrate-old-fixed-window', 'retention-and-locked', 'local-listing')) {
            Assert ($script:integrated.Count -eq 0) "PATH, shortcut or menu changed after failure in $case"
        }
        Assert (-not (Test-Path -LiteralPath $record)) "A parked record was left behind in $case"
        foreach ($directory in $script:tempDirectories + $script:tempFiles) {
            Assert (-not (Test-Path -LiteralPath $directory)) 'Temporary download was not cleaned up'
        }
        foreach ($parent in @((Join-Path $env:LOCALAPPDATA 'Programs'), $standalone, $releasesRoot)) {
            if (Test-Path -LiteralPath $parent) {
                Assert (@(Get-ChildItem -LiteralPath $parent -Force -Filter '.graffitty-install-*').Count -eq 0) "Unpacked files were left behind in $parent ($case)"
                Assert (@(Get-ChildItem -LiteralPath $parent -Force -Filter '.staging*').Count -eq 0) "Staged files were left behind in $parent ($case)"
            }
        }
        Microsoft.PowerShell.Utility\Write-Host "PASS: $case"
    }
    Microsoft.PowerShell.Utility\Write-Host 'PASS: release tags, PATH preservation, descriptions, Explorer registration, script parsing'
} finally {
    [Threading.Thread]::CurrentThread.CurrentUICulture = $originalCulture
    $env:USERPROFILE = $originalProfile
    $env:LOCALAPPDATA = $originalLocal
    $env:XDG_STATE_HOME = $originalState
    $env:GRAFFITTY_VERSION = $originalVersion
    $env:GRAFFITTY_RELEASES = $originalReleases
    $env:GRAFFITTY_INSTALL_SKIP_IF_EXISTS = $originalSkip
    $env:GRAFFITTY_HANDOFF = $originalHandoff
    $env:GRAFFITTY_NO_DESKTOP = $originalNoDesktop
    Remove-TestTree $root
}
