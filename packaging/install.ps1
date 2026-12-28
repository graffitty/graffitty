# Graffitty Windows install script: https://graffitty.com/install.ps1
#
#   powershell -c "irm https://graffitty.com/install.ps1 | iex"
#
# Set GRAFFITTY_VERSION to a release tag (e.g. v0.1.0); default: latest.
# Rerunning installs the published archive, even for the same tag.
# Set GRAFFITTY_INSTALL_SKIP_IF_EXISTS=1 to skip a matching installed archive SHA-256.
# Set GRAFFITTY_HANDOFF=1 to restart the running server after installation.
# Set GRAFFITTY_NO_DESKTOP=1 to skip Start menu and Explorer integration.
# Set GRAFFITTY_RELEASES to where releases are listed: an https URL or a local
# directory; default: https://graffitty.com/releases. The layout there:
#   latest.txt     the latest release tag
#   <tag>.txt      one line per archive of that release:
#                    <sha256>  <name>  <address>
#                  <name> is what this script asks for
#                  (graffitty-windows-x64.zip). <address> is where that file
#                  is: an https URL, or a path relative to the listing.
#
# This is always the current install script, also when an older Graffitty runs
# it (gft self update), so it must upgrade from every earlier version.
#
# Keep the published command free of -ExecutionPolicy Bypass and -NoProfile:
# uBlock Origin's ClickFix filter blocks copying commands that contain them.
# iex runs this text without a script file, so the execution policy does not
# apply and Bypass is not needed.
#
# Keep all work inside one script block so an incomplete download cannot
# install.
& {
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version 3.0

    function Get-GraffittyPlatform {
        if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
            throw 'This script installs on Windows. Use install.sh on Linux or macOS.'
        }
        if ($PSVersionTable.PSVersion -lt [Version]'5.1') {
            throw 'PowerShell 5.1 or later is required.'
        }
        $arch = $env:PROCESSOR_ARCHITEW6432
        if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
        if ($arch -ne 'AMD64') {
            throw "No Graffitty build is available for $arch. This release requires x64 Windows."
        }
        if ([Environment]::OSVersion.Version -lt [Version]'10.0.17763') {
            throw 'Graffitty requires Windows 10 version 1809 or later.'
        }
        if (-not $env:LOCALAPPDATA) { throw 'LOCALAPPDATA is not set.' }
    }

    function Get-GraffittyReleases {
        $releases = $env:GRAFFITTY_RELEASES
        if (-not $releases) { $releases = 'https://graffitty.com/releases' }
        $releases = $releases.TrimEnd('/', '\')
        if ($releases -notlike 'https://*' -and -not [IO.Path]::IsPathRooted($releases)) {
            throw "GRAFFITTY_RELEASES must be an https URL or an absolute directory, not '$releases'."
        }
        return $releases
    }

    # Copies $Source, an https URL or an absolute path, to $OutFile.
    # Windows 10 1803 and later ship curl.exe. Windows PowerShell's
    # Invoke-WebRequest redraws its progress bar for every chunk, which made a
    # release archive download about ten times slower than curl.
    function Get-GraffittyCurl {
        $curl = Get-Command curl.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($curl) { return $curl.Source }
        return $null
    }

    function Save-GraffittyFile {
        param([string]$Source, [string]$OutFile, [switch]$Progress)
        if ($Source -like 'https://*') {
            $curl = Get-GraffittyCurl
            if ($curl) {
                # Give up on a stalled transfer, never on a slow one.
                $display = if ($Progress) { '-#' } else { '-sS' }
                & $curl --proto '=https' --tlsv1.2 -fL --retry 3 --connect-timeout 30 `
                    --speed-limit 1024 --speed-time 60 $display -o $OutFile $Source
                if ($LASTEXITCODE -ne 0) { throw "Download failed (curl exit $LASTEXITCODE): $Source" }
            } else {
                $previous = $ProgressPreference
                $ProgressPreference = 'SilentlyContinue'
                try {
                    Invoke-WebRequest -UseBasicParsing -Uri $Source -OutFile $OutFile -TimeoutSec 60
                } finally {
                    $ProgressPreference = $previous
                }
            }
        } elseif ([IO.Path]::IsPathRooted($Source)) {
            [IO.File]::Copy($Source, $OutFile, $true)
        } else {
            throw "Cannot fetch '$Source': not an https URL or an absolute path."
        }
    }

    function Get-GraffittyFirstLine {
        param([string]$File)
        $lines = @([IO.File]::ReadAllLines($File))
        if ($lines.Count -eq 0) { return '' }
        return $lines[0].Trim()
    }

    function Get-GraffittyReleaseTag {
        param([string]$Requested, [string]$Releases)
        if (-not $Requested -or $Requested -eq 'latest') {
            $file = Join-Path ([IO.Path]::GetTempPath()) ('graffitty-latest-' + [Guid]::NewGuid().ToString('N'))
            try {
                Save-GraffittyFile "$Releases/latest.txt" $file
                $tag = Get-GraffittyFirstLine $file
            } finally {
                Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue
            }
        } else {
            $tag = $Requested
            if (-not $tag.StartsWith('v')) { $tag = 'v' + $tag }
        }
        if ($tag -cnotmatch '^v[0-9]+\.[0-9]+\.[0-9]+(?:[.-][0-9A-Za-z.-]+)?$') {
            throw "Invalid Graffitty release tag: $tag"
        }
        return $tag
    }

    # The checksum and address of $Asset in a release's listing file: the one
    # line "<sha256>  <name>  <address>" whose name is $Asset.
    function Get-GraffittyReleaseEntry {
        param([string]$Listing, [string]$Asset, [string]$Releases)
        $entries = @(
            foreach ($line in [IO.File]::ReadAllLines($Listing)) {
                if ($line.Trim() -match '^([0-9a-fA-F]{64})\s+(\S+)\s+(\S+)$' -and $Matches[2] -ceq $Asset) {
                    @{ Hash = $Matches[1]; Address = $Matches[3] }
                }
            }
        )
        if ($entries.Count -ne 1) { throw "The release must list $Asset exactly once." }
        $entry = $entries[0]
        # Another scheme, such as http, is never fetched and never taken for a path.
        if ($entry.Address -like '*://*' -and $entry.Address -notlike 'https://*') {
            throw "The release lists $Asset at an address that is not https: $($entry.Address)"
        }
        if ($entry.Address -notlike 'https://*' -and -not [IO.Path]::IsPathRooted($entry.Address)) {
            $entry.Address = "$Releases/" + $entry.Address
        }
        return $entry
    }

    function Assert-GraffittyChecksum {
        param([string]$Expected, [string]$Asset, [string]$File)
        $actual = (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash
        if ($actual -ne $Expected) { throw "Checksum mismatch for $Asset; refusing to install it." }
    }

    function Get-GraffittyUpdatedPath {
        param([AllowNull()][string]$Current, [string]$Tools)
        foreach ($entry in ($Current -split ';')) {
            if ([Environment]::ExpandEnvironmentVariables($entry.Trim().Trim('"')).TrimEnd('\') -ieq $Tools.TrimEnd('\')) {
                return $Current
            }
        }
        if ([string]::IsNullOrEmpty($Current)) { return $Tools }
        return $Current.TrimEnd(';') + ';' + $Tools
    }

    function Add-GraffittyPath {
        param([string]$Tools)
        $current = [Environment]::GetEnvironmentVariable('Path', 'User')
        $updated = Get-GraffittyUpdatedPath $current $Tools
        if ($updated -cne $current) {
            [Environment]::SetEnvironmentVariable('Path', $updated, 'User')
        }
        $env:Path = Get-GraffittyUpdatedPath $env:Path $Tools
    }

    # Runs a program without a window and returns its exit code. Calling a
    # console program directly would turn anything it writes to stderr into a
    # terminating error under Windows PowerShell 5.1.
    # It waits for the program only. `Start-Process -Wait` also waits for every
    # process the program starts, and `gft internal update finish` starts the
    # session server, which keeps running: the installer would never end. That
    # wait also holds the program in a job that its children cannot leave, so
    # ending the installer would end the server and every terminal.
    function Invoke-GraffittyTool {
        param([string]$File, [string[]]$Arguments)
        $process = Start-Process -FilePath $File -ArgumentList $Arguments -PassThru -WindowStyle Hidden
        # Reading the handle now keeps the exit code available after the program exits.
        $null = $process.Handle
        $process.WaitForExit()
        return $process.ExitCode
    }

    # The file `gft internal update prepare` leaves behind when it closed a
    # running Graffitty. It is in gft's state directory.
    function Get-GraffittyParkedRecord {
        $state = $env:XDG_STATE_HOME
        if (-not $state) { $state = $env:LOCALAPPDATA }
        return Join-Path $state 'graffitty\server.update.json'
    }

    # Whether a session server runs. It locks server.lock until it exits. A
    # server that crashed or ended with Windows leaves its server.json behind,
    # which gft 0.0.6 and earlier take for a running server.
    function Test-GraffittyServerRunning {
        $lock = Join-Path (Split-Path -Parent (Get-GraffittyParkedRecord)) 'server.lock'
        if (-not [IO.File]::Exists($lock)) { return $false }
        try {
            $stream = [IO.FileStream]::new($lock, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::ReadWrite)
        } catch {
            return $true
        }
        try {
            $stream.Lock(0, 1)
            $stream.Unlock(0, 1)
            return $false
        } catch [IO.IOException] {
            return $true
        } finally {
            $stream.Dispose()
        }
    }

    function Expand-GraffittyArchive {
        param([string]$Archive, [string]$Staging)
        # Expand-Archive takes minutes on an archive of this size in 5.1.
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory($Archive, $Staging)
        $payload = Join-Path $Staging 'Graffitty'
        foreach ($relative in @('Graffitty.exe', 'tools\gft.exe', 'tools\gft-gui.cmd')) {
            if (-not (Test-Path -LiteralPath (Join-Path $payload $relative) -PathType Leaf)) {
                throw "The downloaded archive holds no $relative."
            }
        }
        return $payload
    }

    function Get-GraffittyReleaseTarget([string]$Link, [string]$Root) {
        $item = Get-Item -LiteralPath $Link -Force -ErrorAction SilentlyContinue
        if (-not $item) { return $null }
        if ($item.LinkType -ne 'Junction') { throw "Not a Graffitty junction: $Link" }
        $target = [IO.Path]::GetFullPath([string](@($item.Target)[0]))
        if ((Split-Path $target -Parent) -ine $Root -or
            -not [IO.File]::Exists((Join-Path $target 'tools\gft.exe')) -or
            ([IO.File]::GetAttributes($target) -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Refusing to redirect an unmanaged junction: $Link"
        }
        return $target
    }

    # Rename prepared links. Never recursively remove a junction or its target.
    function Set-GraffittyRelease([string]$Root, [string]$Release, [string]$Current, [string]$Destination) {
        $nonce = [Guid]::NewGuid().ToString('N')
        $previous = Get-GraffittyReleaseTarget $Current $Root
        $legacy = $false
        $existing = Get-Item -LiteralPath $Destination -Force -ErrorAction SilentlyContinue
        if ($existing -and -not ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            if ($previous -or -not [IO.File]::Exists((Join-Path $Destination 'Graffitty.exe')) -or
                -not [IO.File]::Exists((Join-Path $Destination 'tools\gft.exe'))) {
                throw "Refusing to move an unknown installation: $Destination"
            }
            $legacy = $true
            $previous = Join-Path $Root "legacy-$nonce"
        } elseif ($existing) {
            $visible = Get-GraffittyReleaseTarget $Destination $Root
            if ($previous -and $visible -ine $previous) { throw 'Graffitty installation links disagree.' }
            $previous = $visible
        }
        $links = @($Current, $Destination)
        $saved = @{}
        $activated = @()
        try {
            foreach ($link in $links) {
                New-Item -ItemType Junction -Path "$link.new-$nonce" -Target $Release | Out-Null
            }
            foreach ($link in $links) {
                if ([IO.Directory]::Exists($link)) {
                    $backup = if ($legacy -and $link -eq $Destination) { $previous } else { "$link.old-$nonce" }
                    [IO.Directory]::Move($link, $backup)
                    $saved[$link] = $backup
                }
                [IO.Directory]::Move("$link.new-$nonce", $link)
                $activated += $link
            }
        } catch {
            foreach ($link in @($Destination, $Current)) {
                if ($activated -contains $link) { [IO.Directory]::Delete($link) }
                if ($saved.ContainsKey($link)) { [IO.Directory]::Move($saved[$link], $link) }
            }
            throw "Could not switch Graffitty releases. If the previous installation is in use, close it and retry. $_"
        } finally {
            foreach ($link in $links) {
                if ([IO.Directory]::Exists("$link.new-$nonce")) { [IO.Directory]::Delete("$link.new-$nonce") }
            }
        }
        foreach ($backup in $saved.Values) {
            if ($backup -ne $previous) { [IO.Directory]::Delete($backup) }
        }
        return $previous
    }

    # An open window of 0.0.15 or earlier works in the fixed installation
    # folder, which Windows then refuses to move. The installed gft closes the
    # windows and keeps the terminals; `gft internal update finish` starts the
    # server again and reopens the windows.
    function Switch-GraffittyRelease([string]$Root, [string]$Release, [string]$Current, [string]$Destination) {
        try {
            return Set-GraffittyRelease $Root $Release $Current $Destination
        } catch {
            $blocked = $_
        }
        $existing = Get-Item -LiteralPath $Destination -Force -ErrorAction SilentlyContinue
        $gft = Join-Path $Destination 'tools\gft.exe'
        if ($env:GRAFFITTY_HANDOFF -eq '0' -or -not $existing -or
            ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            -not [IO.File]::Exists($gft) -or -not (Test-GraffittyServerRunning)) { throw $blocked }
        Write-Host 'Closing the Graffitty windows. Your terminals keep running, and the windows reopen after the update.'
        if ((Invoke-GraffittyTool $gft @('internal', 'update', 'prepare')) -ne 0) { throw $blocked }
        try {
            return Set-GraffittyRelease $Root $Release $Current $Destination
        } catch {
            $blocked = $_
            # Still the old version: start its server and windows again.
            Invoke-GraffittyTool $gft @('internal', 'update', 'finish') | Out-Null
            throw $blocked
        }
    }

    function Remove-GraffittyOldReleases([string]$Root, [string]$Active, [string]$Previous) {
        foreach ($dir in Get-ChildItem -LiteralPath $Root -Directory -Force) {
            if ($dir.FullName -in @($Active, $Previous) -or
                $dir.Name -notmatch '^v?\d+\.\d+\.\d+[a-zA-Z0-9.+-]*-[0-9a-f]{32}$' -or
                ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                -not [IO.File]::Exists((Join-Path $dir.FullName '.archive-sha256'))) { continue }
            # A holder may still be executing in this release. Check before
            # removing anything, and retry locked releases on a later update.
            try {
                $busy = $false
                foreach ($file in Get-ChildItem -LiteralPath $dir.FullName -Recurse -Force -ErrorAction Stop) {
                    if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { $busy = $true; break }
                    if (-not $file.PSIsContainer) {
                        [IO.File]::Open($file.FullName, 'Open', 'ReadWrite', 'None').Dispose()
                    }
                }
                if (-not $busy) { [IO.Directory]::Delete($dir.FullName, $true) }
            } catch { Write-Verbose "Retaining $dir until a later update." }
        }
    }

    # The Start menu shortcut's description in the app's languages: the
    # AppDescription messages of packaging/windows/graffitty.iss as base64 of
    # UTF-8. This file stays ASCII because Windows PowerShell 5.1 reads a
    # script file without a byte order mark in the system code page.
    function Get-GraffittyDescription {
        $descriptions = @{
            en = 'VGVybWluYWxzIGFuZCBDaHJvbWl1bSBpbiBvbmUgY29ubmVjdGVkIHdvcmtzcGFjZQ=='
            fr = 'VGVybWluYXV4IGV0IENocm9taXVtIGRhbnMgdW4gbcOqbWUgZXNwYWNlIGRlIHRyYXZhaWwgY29ubmVjdMOp'
            pt = 'VGVybWluYWlzIGUgQ2hyb21pdW0gZW0gdW0gc8OzIGVzcGHDp28gZGUgdHJhYmFsaG8gY29uZWN0YWRv'
            es = 'VGVybWluYWxlcyB5IENocm9taXVtIGVuIHVuIG1pc21vIGVzcGFjaW8gZGUgdHJhYmFqbyBjb25lY3RhZG8='
            it = 'VGVybWluYWxpIGUgQ2hyb21pdW0gaW4gdW4gdW5pY28gc3BhemlvIGRpIGxhdm9ybyBjb2xsZWdhdG8='
            ko = '7YSw66+464SQ6rO8IENocm9taXVt7J2EIO2VmOuCmOuhnCDsl7DqsrDtlZjripQg7J6R7JeFIOqzteqwhA=='
            ja = '44K/44O844Of44OK44Or44GoIENocm9taXVtIOOCkuOBpOOBquOBkOOBsuOBqOOBpOOBruODr+ODvOOCr+OCueODmuODvOOCuQ=='
            de = 'VGVybWluYWxzIHVuZCBDaHJvbWl1bSBpbiBlaW5lbSB2ZXJidW5kZW5lbiBBcmJlaXRzYmVyZWljaA=='
            nb = 'VGVybWluYWxlciBvZyBDaHJvbWl1bSBpIGV0dCBzYW1tZW5rb2JsZXQgYXJiZWlkc29tcsOlZGU='
            sv = 'VGVybWluYWxlciBvY2ggQ2hyb21pdW0gaSBlbiBzYW1tYW5rb3BwbGFkIGFyYmV0c3l0YQ=='
            da = 'VGVybWluYWxlciBvZyBDaHJvbWl1bSBpIMOpdCBmb3JidW5kZXQgYXJiZWpkc29tcsOlZGU='
        }
        $language = [Globalization.CultureInfo]::CurrentUICulture.TwoLetterISOLanguageName
        if ($language -in @('no', 'nn')) { $language = 'nb' }
        if (-not $descriptions.ContainsKey($language)) { $language = 'en' }
        return [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($descriptions[$language]))
    }

    function New-GraffittyShortcut {
        param([string]$Executable)
        $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Graffitty.lnk'
        $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
        $link.TargetPath = $Executable
        $link.WorkingDirectory = $env:USERPROFILE
        $link.Description = Get-GraffittyDescription
        $link.Save()
    }

    # Adds Open in Graffitty to File Explorer with the script the bundle
    # ships. It is run as text, as this script is, so the execution policy
    # does not block it.
    function Register-GraffittyContextMenu {
        param([string]$Destination)
        $script = Join-Path $Destination 'install-context-menu.ps1'
        if (-not (Test-Path -LiteralPath $script -PathType Leaf)) { return }
        $text = [IO.File]::ReadAllText($script)
        & ([ScriptBlock]::Create($text)) -Executable (Join-Path $Destination 'Graffitty.exe')
    }

    function Update-GraffittyWorlds($tool, $release) {
        if ($release -match '^v?0\.0\.([0-9]|1[0-5])$') { return }
        try {
            & $tool internal update worlds | Out-Host
            if ($LASTEXITCODE -ne 0) { Write-Warning 'Could not update Bistro.' }
        } catch {
            Write-Warning "Could not update Bistro. $_"
        }
    }

    function Install-Graffitty {
        Get-GraffittyPlatform
        $releases = Get-GraffittyReleases
        $tag = Get-GraffittyReleaseTag $env:GRAFFITTY_VERSION $releases
        $asset = 'graffitty-windows-x64.zip'
        $destination = Join-Path $env:LOCALAPPDATA 'Programs\Graffitty'
        $temporary = Join-Path ([IO.Path]::GetTempPath()) ('graffitty-install-' + [Guid]::NewGuid().ToString('N'))
        $standalone = Join-Path $env:USERPROFILE '.graffitty\packages\standalone'
        $root = Join-Path $standalone 'releases'
        $current = Join-Path $standalone 'current'
        $nonce = [Guid]::NewGuid().ToString('N')
        $staging = Join-Path $root ".staging-$nonce"
        $release = Join-Path $root "$tag-$nonce"
        $gft = Join-Path $destination 'tools\gft.exe'
        $receipt = Join-Path $destination '.archive-sha256'
        $handoff = $env:GRAFFITTY_HANDOFF -eq '1'
        $installLock = $null
        New-Item -ItemType Directory -Path $temporary | Out-Null
        try {
            $archive = Join-Path $temporary $asset
            $listing = Join-Path $temporary 'release.txt'
            # The release's line for this archive gives both its checksum and
            # its address, so the file may be stored anywhere, under any name.
            Save-GraffittyFile "$releases/$tag.txt" $listing
            $entry = Get-GraffittyReleaseEntry $listing $asset $releases
            # Serialize the receipt check, link switch and running-session handoff.
            $lockPath = Join-Path $env:LOCALAPPDATA '.graffitty-install.lock'
            [IO.Directory]::CreateDirectory($env:LOCALAPPDATA) | Out-Null
            $installLock = [IO.FileStream]::new([string]$lockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None, [int]4096, [IO.FileOptions]::DeleteOnClose)
            [IO.Directory]::CreateDirectory($root) | Out-Null
            [IO.Directory]::CreateDirectory((Split-Path $destination)) | Out-Null
            $active = Get-GraffittyReleaseTarget $current $root
            if ($env:GRAFFITTY_INSTALL_SKIP_IF_EXISTS -eq '1' -and $active -and
                (Get-GraffittyReleaseTarget $destination $root) -eq $active -and
                [IO.File]::Exists((Join-Path $destination 'Graffitty.exe')) -and
                [IO.File]::Exists($receipt) -and [IO.File]::ReadAllText($receipt).Trim() -eq $entry.Hash) {
                Write-Host "Graffitty $tag is already installed (archive SHA-256 matches)."
            } else {
                Write-Host "Downloading Graffitty $tag..."
                Save-GraffittyFile $entry.Address $archive -Progress
                Assert-GraffittyChecksum $entry.Hash $asset $archive
                Write-Host 'Unpacking...'
                New-Item -ItemType Directory -Path $staging | Out-Null
                $payload = Expand-GraffittyArchive $archive $staging
                $chromium = Join-Path $payload 'chromium-windows'
                if (Test-Path -LiteralPath $chromium -PathType Container) {
                    $code = Invoke-GraffittyTool (Join-Path $env:SystemRoot 'System32\icacls.exe') `
                        @(('"' + $chromium + '"'), '/grant', '*S-1-15-2-2:(OI)(CI)(RX)', '/T', '/Q')
                    if ($code -ne 0) { throw 'Could not configure the Chromium sandbox runtime.' }
                }
                [IO.File]::WriteAllText((Join-Path $payload '.archive-sha256'), $entry.Hash.ToLowerInvariant())
                [IO.Directory]::Move($payload, $release)
                $previous = Switch-GraffittyRelease $root $release $current $destination
                Remove-GraffittyOldReleases $root $release $previous
                if ($env:GRAFFITTY_NO_DESKTOP -ne '1') {
                    New-GraffittyShortcut (Join-Path $destination 'Graffitty.exe')
                    Register-GraffittyContextMenu $destination
                }
                Add-GraffittyPath (Join-Path $destination 'tools')
                Write-Host "Graffitty $tag is installed at $destination."
            }
            Update-GraffittyWorlds $gft $tag
            if ($handoff -or [IO.File]::Exists((Get-GraffittyParkedRecord))) {
                if (Test-GraffittyServerRunning) { Write-Host 'Switching the running server to this version...' }
                if ((Invoke-GraffittyTool $gft @('internal', 'update', 'finish')) -ne 0) {
                    throw 'Graffitty is installed, but server handoff failed. Retry with gft internal update finish.'
                }
            } elseif (Test-GraffittyServerRunning) {
                Write-Host 'The running server was left in place. To switch now, run gft server restart --relaunch.'
            }
            Write-Host 'Open a new terminal to use gft and gft-gui.'
        } finally {
            if ($installLock) { $installLock.Dispose() }
            Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
            Remove-Item -LiteralPath $temporary -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    $previousTls = [Net.ServicePointManager]::SecurityProtocol
    try {
        [Net.ServicePointManager]::SecurityProtocol = $previousTls -bor [Net.SecurityProtocolType]::Tls12
        Install-Graffitty
    } finally {
        [Net.ServicePointManager]::SecurityProtocol = $previousTls
    }
}
