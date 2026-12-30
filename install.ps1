# SPDX-License-Identifier: GPL-3.0-or-later
#
# Installs Cadence on Windows with PowerShell alone, while install.sh does the same in Git Bash,
# WSL, Linux and macOS. It takes the release's binary once its checksum and bench match the
# release's, or builds from source at the release's tag with --source or where the release has no
# binary for this system.
#
# It asks before building, installing a compiler or Rust, replacing an install, changing the PATH or
# downloading tablebases, unless --yes is given. --tables downloads them without asking, and
# --build, --generic or --source replaces another build of the same version without asking.

Set-StrictMode -Version 2.0
# Native programs report through their exit codes, which are read one by one, so their error output
# must not stop the script by itself.
$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'

$Repo = 'grounzero/cadence'
$RepoUrl = "https://github.com/$Repo.git"
$IssuesUrl = "https://github.com/$Repo/issues"
# A test can put servers of its own in place of those below, but only as Test-Urls allows.
$ApiUrl = "https://api.github.com/repos/$Repo/releases"
# GitHub redirects this to the page of the latest stable release, whose address ends in its tag.
$LatestUrl = "https://github.com/$Repo/releases/latest"
$ReleasesUrl = "https://github.com/$Repo/releases/download"
$AssetsUrl = $ReleasesUrl
$TablesUrl = 'https://tablebase.lichess.ovh/tables/standard'
# The longest that a binary's bench, and its answer to uci, may take in seconds before it is
# stopped.
$BenchSeconds = 600
$UciSeconds = 30
# The size in bytes of the 290 tables of five pieces or fewer, so that the progress shown has a
# total from the start.
$TablesBytes = 983957920
# The workspace version that these scripts come with. CI checks it against Cargo.toml, so a new
# version must be changed here too.
$InstallerVersion = '0.7.3-rc.1'
# What a run returns when something does not match the release, when a download failed, and when
# Cadence cannot run here. A wrong option returns 2, and any other stop returns 1.
$NotTheRelease = 3
$NotDownloaded = 4
$CannotRun = 5

$script:Yes = $false
$script:KeepLog = $false
$script:Mode = 'install'
$script:Version = ''
$script:AskedVersion = ''
$script:Prefix = ''
$script:Build = ''
$script:Asked = ''
$script:Source = $false
$script:Tables = $false
$script:TestUrls = $false
$script:Stopped = $false
$script:Failed = $false
$script:StopCode = 1
$script:Why = ''
$script:Built = ''
$script:Id = ''
$script:Attested = ''
$script:From = ''
$script:Made = ''
$script:Limited = $false
$script:UpToDate = $false
$script:Replace = $false
$script:Installed = ''
$script:HeldBuild = ''
$script:HeldFrom = ''
$script:Released = ''
$script:Unlisted = ''
$script:Earlier = $false
$script:Tagged = ''
$script:Fault = ''
$script:CleanDirs = $false
$script:Adding = ''
$script:Where = 'default'
$script:Dest = ''
$script:Target = ''

function Show-Usage {
    @'
Usage: install.ps1 [options]

Installs Cadence's release binary for this system once its checksum and bench match the
release's, or builds it from source where no binary fits. It asks before building, installing a
compiler or Rust, replacing an install, changing your PATH or downloading tablebases. Without
--version it takes the latest stable release; a build from source names the tag it builds.

  --version V      this release rather than the default; with --source, also a test base x.y.z+n
  --dir DIR        install into DIR rather than the default folder; --prefix DIR is the same
  --generic        on x86-64, the generic build, for any processor with POPCNT
  --build TIER     on x86-64, the avx512, avx2 or generic build; avx512 and avx2 only where the
                   processor runs them, and avx512 only on Linux and Windows
  --source         build from source even where a release binary fits
  --update         as a plain run, which upgrades an older install, but also replace a file at
                   the install path that this script did not install, unless declined
  --uninstall      remove Cadence, and the PATH entry and tablebases if this script added them
  --tables         download the 3-4-5 piece tablebases without asking
  --yes            take every default without asking
  --keep-log       keep the log even when everything succeeds
  --test-urls      for tests: let CADENCE_RELEASES_URL, CADENCE_LATEST_URL, CADENCE_API_URL and
                   CADENCE_TABLES_URL name servers of their own; without it, CADENCE_RELEASES_URL
                   must be this repository's releases on github.com and the others are refused
  --help           show this and stop
'@
}

# Printed before anything else on every run, so that any output says which installer wrote it.
Write-Host "Cadence installer $InstallerVersion"

$i = 0
while ($i -lt $args.Count) {
    $arg = [string]$args[$i]
    switch -Regex ($arg) {
        '^-{1,2}(yes|y)$' { $script:Yes = $true }
        '^-{1,2}keep-?log$' { $script:KeepLog = $true }
        '^-{1,2}update$' { $script:Mode = 'update' }
        '^-{1,2}uninstall$' { $script:Mode = 'uninstall' }
        '^-{1,2}source$' { $script:Source = $true }
        '^-{1,2}tables$' { $script:Tables = $true }
        '^-{1,2}test-urls$' { $script:TestUrls = $true }
        '^-{1,2}generic$' { $script:Build = 'generic' }
        '^-{1,2}(version|dir|prefix|build)$' {
            if ($i + 1 -ge $args.Count) { Write-Host "$arg needs a value"; exit 2 }
            $i++
            $value = [string]$args[$i]
            switch -Regex ($arg) {
                'version' { $script:Version = $value }
                '(dir|prefix)$' { $script:Prefix = $value }
                'build' { $script:Build = $value }
            }
        }
        '^-{1,2}(help|h)$' { Show-Usage; exit 0 }
        default { Write-Host "Unknown option: $arg"; Show-Usage; exit 2 }
    }
    $i++
}
if ($script:Build -notin @('', 'avx512', 'avx2', 'generic')) { Write-Host '--build takes avx512, avx2 or generic'; exit 2 }
# The build named on the command line, which replaces an install of another build at the same
# version.
$script:Asked = $script:Build
$script:AskedVersion = $script:Version
# Makes --dir one absolute path without trailing separators, so that the record names a folder in
# only one way.
if ($script:Prefix) {
    $full = [System.IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($script:Prefix))
    while ($full.Length -gt 3 -and ($full.EndsWith('\') -or $full.EndsWith('/'))) { $full = $full.Substring(0, $full.Length - 1) }
    $script:Prefix = $full
}

# --- The system --------------------------------------------------------------------------------

$machine = $env:PROCESSOR_ARCHITECTURE
if ($env:PROCESSOR_ARCHITEW6432) { $machine = $env:PROCESSOR_ARCHITEW6432 }
switch ($machine) {
    'AMD64' { $Arch = 'x86_64' }
    'ARM64' { $Arch = 'aarch64' }
    default { Write-Host "This processor, $machine, is not one Cadence is built for."; exit $CannotRun }
}
if (-not $env:LOCALAPPDATA) { Write-Host 'LOCALAPPDATA is not set, so give --dir.'; exit 1 }
$AppDir = Join-Path $env:LOCALAPPDATA 'Cadence'
$DefaultPrefix = $AppDir
$DataDir = $AppDir
$State = Join-Path $DataDir 'install-state'
$Work = Join-Path $DataDir "build.$PID"
$CargoBin = Join-Path $env:USERPROFILE '.cargo\bin'

# Returns the outermost folder that New-Item would have to make for a path, or an empty string if
# none is missing.
function Get-FirstMissing([string]$Path) {
    $top = ''
    $dir = [System.IO.Path]::GetFullPath($Path)
    while ($dir -and -not (Test-Path -LiteralPath $dir -PathType Container)) {
        $top = $dir
        $dir = Split-Path -Parent $dir
    }
    return $top
}

# Removes an empty folder and the empty ones above it, up to the outermost one that this installer
# made.
function Remove-Made([string]$Dir, [string]$Top) {
    if (-not $Dir -or -not $Top) { return }
    $Top = [System.IO.Path]::GetFullPath($Top).TrimEnd('\')
    $Dir = [System.IO.Path]::GetFullPath($Dir).TrimEnd('\')
    if ($Dir -ne $Top -and -not $Dir.StartsWith("$Top\", [System.StringComparison]::OrdinalIgnoreCase)) { return }
    while ((Test-Path -LiteralPath $Dir -PathType Container) -and @(Get-ChildItem -Force -LiteralPath $Dir).Count -eq 0) {
        Remove-Item -Force -LiteralPath $Dir -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $Dir) { return }
        Write-Host "Removed the empty folder $Dir."
        if ($Dir -eq $Top) { return }
        $Dir = Split-Path -Parent $Dir
    }
}

# --- The log -----------------------------------------------------------------------------------

$script:MadeData = Get-FirstMissing $AppDir
$script:MadeLog = ''
$script:MadeBin = ''
try {
    New-Item -ItemType Directory -Force -Path $AppDir -ErrorAction Stop | Out-Null
} catch {
    Write-Host "Cannot create $AppDir for the log."
    exit 1
}
$Log = Join-Path $AppDir ("install-{0}.log" -f (Get-Date -Format 'yyyyMMdd-HHmmss'))
Set-Content -Path $Log -Value $null -Encoding UTF8

# The home folder is written as ~ with either kind of slash, so that the log names no user.
function Hide-Home([string]$Text) {
    $homeDir = $env:USERPROFILE
    if (-not $homeDir) { return $Text }
    foreach ($form in @($homeDir, $homeDir.Replace('\', '/'))) {
        $Text = [regex]::Replace($Text, [regex]::Escape($form), '~', 'IgnoreCase')
    }
    return $Text
}

function Write-Log([string]$Text) { Add-Content -Path $Log -Value (Hide-Home $Text) -Encoding UTF8 }
function Say([string]$Text) { Write-Host $Text; Write-Log $Text }
function Step([string]$Text) { Say ''; Say "== $Text" }

function Fail([string]$Text, [int]$Code = 1) {
    Say "Error: $Text"
    $script:Failed = $true
    $script:StopCode = $Code
    throw 'cadence-install-stopped'
}

function Stop-Install([string]$Text, [int]$Code = 1) {
    Say $Text
    $script:Stopped = $true
    $script:StopCode = $Code
    throw 'cadence-install-stopped'
}

# Shows a program's output as it runs, writes it to the log with the exit status, and returns that
# status.
function Invoke-Logged([string]$File, [string[]]$Arguments) {
    Write-Log ('$ ' + $File + ' ' + ($Arguments -join ' '))
    & $File @Arguments 2>&1 | ForEach-Object {
        $line = "$_"
        Write-Host $line
        Write-Log $line
    }
    $code = $LASTEXITCODE
    Write-Log "(exit $code)"
    return $code
}

# Asks a yes or no question, with the default in capitals. --yes takes the default.
function Ask([string]$Question, [bool]$Default) {
    $hint = if ($Default) { '[Y/n]' } else { '[y/N]' }
    if ($script:Yes) {
        Say ("$Question ${hint}: " + $(if ($Default) { 'y' } else { 'n' }) + ' (--yes)')
        return $Default
    }
    while ($true) {
        $reply = Read-Host "$Question $hint"
        Write-Log ("$Question ${hint}: " + $(if ($reply) { $reply } else { '<enter>' }))
        if (-not $reply) { return $Default }
        if ($reply -match '^(y|yes)$') { return $true }
        if ($reply -match '^(n|no)$') { return $false }
        Write-Host 'Please answer y or n.'
    }
}

# Asks for one of several numbered choices. --yes takes the first.
function Select-Choice([string]$Question, [string[]]$Options) {
    Say $Question
    for ($n = 0; $n -lt $Options.Count; $n++) { Say ("  {0}. {1}" -f ($n + 1), $Options[$n]) }
    if ($script:Yes) { Say 'Choice: 1 (--yes)'; return 1 }
    while ($true) {
        $reply = Read-Host 'Choice [1]'
        Write-Log ('Choice: ' + $(if ($reply) { $reply } else { '<enter>' }))
        if (-not $reply) { return 1 }
        $number = 0
        if ([int]::TryParse($reply, [ref]$number) -and $number -ge 1 -and $number -le $Options.Count) {
            return $number
        }
        Write-Host 'Please answer with one of the numbers.'
    }
}

# Returns the install record's lines. They are read as UTF-8 past any byte order mark, which earlier
# versions of this script wrote.
function Get-StateLines {
    if (-not (Test-Path -LiteralPath $State)) { return @() }
    return @([System.IO.File]::ReadAllLines($State, [System.Text.Encoding]::UTF8))
}

function Get-StateValue([string]$Key) {
    foreach ($line in Get-StateLines) {
        if ($line.StartsWith("$Key=")) { return $line.Substring($Key.Length + 1) }
    }
    return ''
}

# Returns a recorded path as Windows names it, because earlier versions of install.sh wrote it in
# the /c/ form.
function Get-StatePath([string]$Key) {
    $value = Get-StateValue $Key
    if ($value -match '^/([A-Za-z])/(.*)$') { return $Matches[1].ToUpper() + ':\' + $Matches[2].Replace('/', '\') }
    return $value
}

# Writes nothing if the value is already there, so that a second run leaves the file as it was.
# install.sh reads the same file, so it is UTF-8 without a byte order mark and ends each line with a
# line feed alone.
function Set-StateValue([string]$Key, [string]$Value) {
    if ((Test-Path -LiteralPath $State) -and (Get-StateValue $Key) -ceq $Value) { return }
    $lines = @(Get-StateLines | Where-Object { -not $_.StartsWith("$Key=") })
    $lines += "$Key=$Value"
    [System.IO.File]::WriteAllText($State, (($lines -join "`n") + "`n"), (New-Object System.Text.UTF8Encoding $false))
}

function Remove-StateValue([string]$Key) {
    if (-not (Get-StateValue $Key)) { return }
    $lines = @(Get-StateLines | Where-Object { -not $_.StartsWith("$Key=") })
    [System.IO.File]::WriteAllText($State, (($lines -join "`n") + "`n"), (New-Object System.Text.UTF8Encoding $false))
}

# Runs a program in the work folder for at most Seconds, with Feed as its input, and returns its
# exit code and output, or in Failed the reason that Windows would not start it. If the time runs
# out, taskkill ends it and every process it started, and Limited is set.
function Invoke-Limited([string]$Binary, [string]$Arguments, [string]$Feed, [int]$Seconds) {
    $script:Limited = $false
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Binary
    $info.Arguments = $Arguments
    $info.WorkingDirectory = $Work
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    try {
        $process = [System.Diagnostics.Process]::Start($info)
    } catch {
        $cause = $_.Exception
        while ($cause.InnerException) { $cause = $cause.InnerException }
        Write-Log "starting $Binary failed: $($cause.Message)"
        $name = Split-Path -Leaf $Binary
        $number = if ($cause -is [System.ComponentModel.Win32Exception]) { $cause.NativeErrorCode } else { 0 }
        # These mean access denied, a virus, or a block by group policy or by application control,
        # so the run stops with its log kept. Any other failure counts only against this binary.
        if ($number -in @(5, 225, 1260, 4551)) {
            $script:KeepLog = $true
            Say "Windows blocked $name from running. This is most likely application control or antivirus software, which managed machines often have."
            Stop-Install "Installing Cadence here needs this machine's administrator, or a machine without that policy." $CannotRun
        }
        # These mean a file that is not a program, or a program for another processor.
        if ($number -in @(193, 216)) { return @{ Code = -1; Out = ''; Failed = 'which does not take it for a program' } }
        return @{ Code = -1; Out = ''; Failed = "which answered: $($cause.Message)" }
    }
    $out = $process.StandardOutput.ReadToEndAsync()
    $err = $process.StandardError.ReadToEndAsync()
    try {
        $bytes = [System.Text.Encoding]::ASCII.GetBytes($Feed)
        $process.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
        $process.StandardInput.BaseStream.Close()
    } catch { }
    if (-not $process.WaitForExit($Seconds * 1000)) {
        $script:Limited = $true
        & taskkill.exe /F /T /PID $process.Id 2>&1 | ForEach-Object { Write-Log "$_" }
        $process.WaitForExit(10000) | Out-Null
    }
    $code = if ($process.HasExited) { $process.ExitCode } else { -1 }
    $text = if ($out.Wait(10000)) { $out.Result } else { '' }
    if ($err.Wait(10000) -and $err.Result) { Write-Log $err.Result.TrimEnd() }
    return @{ Code = $code; Out = $text; Failed = '' }
}

# Returns the name that a binary gives in answer to uci, or nothing. UciRun holds how its run ended.
function Get-IdName([string]$Binary) {
    # The engine answered only its banner when Windows PowerShell piped this in, as if the first
    # command carried a byte order mark. An empty line goes first to take one.
    try { Write-Log ('console input encoding: ' + [Console]::InputEncoding.WebName) } catch { }
    $run = Invoke-Limited $Binary '' "`nuci`nquit`n" $UciSeconds
    $script:UciRun = $run
    $lines = @($run.Out -split "`r?`n" | Where-Object { $_ })
    Write-Log ('uci answered: ' + ($lines -join ' | '))
    foreach ($line in $lines) {
        if ($line -match '^id name (.*)$') { return $Matches[1].Trim() }
    }
    return ''
}

function Write-SystemReport {
    Write-Log "Cadence installer $InstallerVersion"
    Write-Log ("installer: $script:Mode " + $script:Version)
    Write-Log ('system: ' + [Environment]::OSVersion.VersionString + ", $machine")
    try { Write-Log ('os: ' + (Get-CimInstance Win32_OperatingSystem -ErrorAction Stop).Caption) } catch { }
    try { Write-Log ('cpu: ' + (Get-CimInstance Win32_Processor -ErrorAction Stop | Select-Object -First 1).Name) } catch { }
    Write-Log ('powershell: ' + $PSVersionTable.PSVersion)
}

# CADENCE_RELEASES_URL may name only this repository's releases, and no other server may be
# replaced, unless --test-urls lets a test name its own. The script prints where release files and
# tables come from, and any other server only when a test has replaced it.
function Test-Urls {
    if ($env:CADENCE_RELEASES_URL) {
        if ($env:CADENCE_RELEASES_URL -cnotin @($ReleasesUrl, "$ReleasesUrl/") -and -not $script:TestUrls) {
            Fail "CADENCE_RELEASES_URL is $env:CADENCE_RELEASES_URL, which is not $ReleasesUrl; only a test may name another server, with --test-urls"
        }
        $script:AssetsUrl = $env:CADENCE_RELEASES_URL.TrimEnd('/')
    }
    if ($env:CADENCE_LATEST_URL) {
        if (-not $script:TestUrls) { Fail 'CADENCE_LATEST_URL is set, which only a test may do, with --test-urls' }
        $script:LatestUrl = $env:CADENCE_LATEST_URL
        Say "GitHub's latest release is read from $($script:LatestUrl), as CADENCE_LATEST_URL and --test-urls ask."
    }
    if ($env:CADENCE_API_URL) {
        if (-not $script:TestUrls) { Fail 'CADENCE_API_URL is set, which only a test may do, with --test-urls' }
        $script:ApiUrl = $env:CADENCE_API_URL
        Say "GitHub's API is replaced by $($script:ApiUrl), as CADENCE_API_URL and --test-urls ask."
    }
    if ($env:CADENCE_TABLES_URL) {
        if (-not $script:TestUrls) { Fail 'CADENCE_TABLES_URL is set, which only a test may do, with --test-urls' }
        $script:TablesUrl = $env:CADENCE_TABLES_URL
    }
}

# A release is x.y.z or x.y.z-rc.n. With --source a test base, x.y.z+n, is allowed too, which has no
# release.
function Test-Version {
    if (-not $script:Version) { return }
    if ($script:Version -match '^\d+\.\d+\.\d+\+\d+$') {
        if (-not $script:Source) { Fail "$script:Version is a test base and not a release, so it has no binary; --source builds it" }
        return
    }
    if ($script:Version -notmatch '^\d+\.\d+\.\d+(-rc\.\d+)?$') {
        Fail "$script:Version is not a release's version, which reads x.y.z or x.y.z-rc.n"
    }
}

function Test-ProcessorFeature([uint32]$Feature) {
    try {
        if (-not ('CadenceInstall.Cpu' -as [type])) {
            Add-Type -Namespace CadenceInstall -Name Cpu -MemberDefinition @'
[DllImport("kernel32.dll")]
public static extern bool IsProcessorFeaturePresent(uint feature);
'@
        }
        # A Windows that does not know the feature answers no.
        return [CadenceInstall.Cpu]::IsProcessorFeaturePresent($Feature)
    } catch {
        return $false
    }
}

# Whether .NET says that the processor has an x86 instruction set, or null where it cannot say.
# Windows PowerShell's .NET cannot, because System.Runtime.Intrinsics came with .NET Core 3.
function Test-NetFeature([string]$Name) {
    $type = "System.Runtime.Intrinsics.X86.$Name" -as [type]
    if (-not $type) { return $null }
    try {
        return [bool]$type::IsSupported
    } catch {
        return $null
    }
}

function Confirm-System {
    Step 'This system'
    if ($Arch -ne 'x86_64') {
        $script:Build = 'native'
        Say "Windows on arm64: Cadence's releases have no binary for it, so it is built from source here."
        return
    }
    # Feature 40 is PF_AVX2_INSTRUCTIONS_AVAILABLE. Windows has no flag for POPCNT, but every
    # processor with AVX2 has it, and the bench catches a processor without it.
    $avx2 = Test-ProcessorFeature 40
    # Windows has no flag for BMI1 or LZCNT either, so they are read from .NET where it can say.
    $bmi1 = Test-NetFeature 'Bmi1'
    $lzcnt = Test-NetFeature 'Lzcnt'
    # Feature 41 is PF_AVX512F_INSTRUCTIONS_AVAILABLE. Windows has no flag for AVX-512BW, so it is
    # read from .NET, and where .NET cannot say a processor with AVX-512F is taken to have it and
    # the bench decides.
    $avx512f = Test-ProcessorFeature 41
    $avx512bw = Test-NetFeature 'Avx512BW'
    Write-Log "AVX2: $avx2; BMI1: $bmi1; LZCNT: $lzcnt; AVX-512F: $avx512f; AVX-512BW: $avx512bw"
    # What the AVX2 build needs and this processor is known to lack. The AVX-512 build needs all of
    # it too.
    $lacks = @()
    if (-not $avx2) { $lacks += 'AVX2' }
    if ($bmi1 -eq $false) { $lacks += 'BMI1' }
    if ($lzcnt -eq $false) { $lacks += 'LZCNT' }
    if ($null -eq $bmi1 -or $null -eq $lzcnt) {
        Say 'BMI1 and LZCNT could not be read here, so a processor with AVX2 is taken to have them, and the bench decides.'
    } elseif ($bmi1 -and $lzcnt) {
        Say 'BMI1 and LZCNT were read through .NET: this processor has both.'
    } else {
        Say "BMI1 and LZCNT were read through .NET: this processor lacks $(@($lacks | Where-Object { $_ -ne 'AVX2' }) -join ' and ')."
    }
    $avx512 = $lacks.Count -eq 0 -and $avx512f -and $avx512bw -ne $false
    if ($avx512f -and $null -eq $avx512bw) {
        Say 'AVX-512BW could not be read here, so a processor with AVX-512F is taken to have it, and the bench decides.'
    } elseif ($avx512f) {
        Say "AVX-512BW was read through .NET: this processor $(if ($avx512bw) { 'has' } else { 'lacks' }) it."
    }
    if ($avx512) {
        Say 'Windows on x86-64, with AVX-512F, AVX-512BW, AVX2, BMI1, LZCNT and POPCNT: the AVX-512 build runs here.'
    } elseif ($lacks.Count -eq 0) {
        Say 'Windows on x86-64, with AVX2, BMI1, LZCNT and POPCNT: the AVX2 build runs here.'
    } else {
        Say "Windows on x86-64, without $($lacks -join ', '): the generic build runs here, for any x86-64 with POPCNT."
    }
    if ($script:Build -eq 'avx512' -and -not $avx512) {
        $missing = @()
        if (-not $avx512f) { $missing += 'AVX-512F' }
        if ($avx512bw -eq $false) { $missing += 'AVX-512BW' }
        $missing += $lacks
        Fail "--build avx512 needs AVX-512F, AVX-512BW, AVX2, BMI1, LZCNT and POPCNT, and this processor lacks $($missing -join ', ')" $CannotRun
    } elseif ($script:Build -eq 'avx2' -and $lacks.Count -gt 0) {
        Fail "--build avx2 needs AVX2, BMI1, LZCNT and POPCNT, and this processor lacks $($lacks -join ', ')" $CannotRun
    } elseif ($script:Build) {
        Say "The $script:Build build, as asked."
    } elseif ($avx512) {
        $script:Build = 'avx512'
        Say '--build avx2 takes the AVX2 build instead, and --generic the generic one, for any x86-64 with POPCNT.'
    } elseif ($lacks.Count -eq 0) {
        $script:Build = 'avx2'
        Say '--generic takes the generic build instead, for any x86-64 with POPCNT.'
    } else {
        $script:Build = 'generic'
    }
}

# --- The release binary ------------------------------------------------------------------------

# Returns a version as five numbers that sort in release order. A candidate sorts before its
# release, and a test base after the release that it follows.
function Get-VersionKey([string]$Version) {
    if ($Version -match '^(\d+)\.(\d+)\.(\d+)-rc\.(\d+)') { return @([int]$Matches[1], [int]$Matches[2], [int]$Matches[3], 0, [int]$Matches[4]) }
    if ($Version -match '^(\d+)\.(\d+)\.(\d+)\+(\d+)') { return @([int]$Matches[1], [int]$Matches[2], [int]$Matches[3], 2, [int]$Matches[4]) }
    if ($Version -match '^(\d+)\.(\d+)\.(\d+)') { return @([int]$Matches[1], [int]$Matches[2], [int]$Matches[3], 1, 0) }
    return @(0, 0, 0, 0, 0)
}

# Returns -1, 0 or 1 when the first version is older than, the same as or newer than the second.
function Compare-Version([string]$First, [string]$Second) {
    $a = Get-VersionKey $First
    $b = Get-VersionKey $Second
    for ($n = 0; $n -lt 5; $n++) {
        if ($a[$n] -lt $b[$n]) { return -1 }
        if ($a[$n] -gt $b[$n]) { return 1 }
    }
    return 0
}

# Returns in Tag the version that GitHub's latest release redirects to, read from the answer without
# following it. Tag is empty if that is not x.y.z, and Rc is 2 if all four tries got no answer or a
# 5xx one.
function Get-LatestRelease {
    return Invoke-RetryOnce '' {
        Write-Log "redirect of $LatestUrl"
        $response = $null
        try {
            $request = [System.Net.HttpWebRequest]::Create($LatestUrl)
            $request.AllowAutoRedirect = $false
            $request.UserAgent = "Cadence installer $InstallerVersion"
            $response = $request.GetResponse()
            $code = [int]$response.StatusCode
            $location = "$($response.Headers['Location'])"
        } catch {
            # The answer can also come as an exception, because the redirect is not followed, and it
            # is then inside the exception.
            $failed = $_.Exception
            if ($failed.InnerException -is [System.Net.WebException]) { $failed = $failed.InnerException }
            $code = 0
            if ($failed.PSObject.Properties['Response'] -and $failed.Response) {
                try { $code = [int]$failed.Response.StatusCode } catch { $code = 0 }
            }
            if ($code -lt 300 -or $code -ge 400) {
                $trouble = Get-DownloadTrouble $_
                $refused = $trouble -eq ' (not found)' -or $trouble -like ' (the server answered 4*'
                return @{ Rc = $(if ($refused) { 0 } else { 2 }); Tag = ''; Trouble = $trouble }
            }
            $response = $failed.Response
            $location = "$($response.Headers['Location'])"
        } finally {
            if ($response) { $response.Close() }
        }
        Write-Log "answer: $code $location"
        $tag = ''
        if ($code -ge 300 -and $code -lt 400 -and $location -match '/releases/tag/([^/?#]+)$') { $tag = $Matches[1] }
        if ($tag -notmatch '^\d+\.\d+\.\d+$') { $tag = '' }
        return @{ Rc = 0; Tag = $tag; Trouble = '' }
    }
}

# GitHub's latest release is the newest stable one and never a pre-release. One is always published.
function Find-Release {
    Step 'Finding the release'
    if ($script:Version) {
        Say "Release $script:Version, as asked."
        return
    }
    $latest = Get-LatestRelease
    if ($latest.Rc -eq 2) { Stop-Offline "the name of Cadence's latest release from GitHub" $latest.Trouble }
    $tag = $latest.Tag
    if ($tag -notmatch '^\d+\.\d+\.\d+$') { Fail "GitHub's latest release named no version of Cadence; --version X.Y.Z names one" }
    $script:Version = $tag
    Say "The latest stable release is $tag."
    # The installer's own version is offered only where a release of it publishes a SHA256SUMS.
    if ($script:Version -ne $InstallerVersion) {
        $own = Invoke-Fetch "$AssetsUrl/$InstallerVersion/SHA256SUMS" (Join-Path $Work 'installer-sums')
        if ($own.Rc -eq 0) {
            Say "This installer comes with Cadence $InstallerVersion; --version $InstallerVersion installs that one instead."
        } else {
            Write-Log "release $InstallerVersion is not offered$($own.Trouble)"
        }
    }
}

# Returns why a download failed, in plain words and in parentheses. The exception's own text goes to
# the log.
function Get-DownloadTrouble($Failure) {
    $exception = $Failure.Exception
    Write-Log "$($exception.Message)"
    $code = 0
    if ($exception.PSObject.Properties['Response'] -and $exception.Response) {
        try { $code = [int]$exception.Response.StatusCode } catch { $code = 0 }
    }
    if (-not $code -and "$($exception.Message)" -match '\((\d{3})\)') { $code = [int]$Matches[1] }
    if ($code -eq 404) { return ' (not found)' }
    if ($code) { return " (the server answered $code)" }
    $message = "$($exception.Message)"
    if ($message -match 'could not be resolved|Unable to connect|No such host|actively refused|network') { return ' (no connection to the server)' }
    if ($message -match 'timed out') { return ' (timed out)' }
    if ($message -match 'closed unexpectedly|connection was closed|was aborted') { return ' (the server closed the connection)' }
    return ' (the log has the details)'
}

# Downloads a file, trying up to four times unless the server refuses with a 4xx status. Trouble
# holds the reason, and Rc is 1 for a refusal and 2 for the network or any other server error.
#
# Without OutFile the answer is read as Invoke-RestMethod reads it, into Answer.
function Invoke-Fetch([string]$Uri, [string]$OutFile, [hashtable]$Headers = @{}) {
    return Invoke-RetryOnce '' {
        Write-Log "downloading $Uri"
        try {
            if ($OutFile) {
                Invoke-WebRequest -UseBasicParsing -Uri $Uri -OutFile $OutFile -Headers $Headers -ErrorAction Stop
                return @{ Rc = 0; Trouble = ''; Failure = $null; Answer = $null }
            }
            $answer = Invoke-RestMethod -UseBasicParsing -Uri $Uri -Headers $Headers -ErrorAction Stop
            return @{ Rc = 0; Trouble = ''; Failure = $null; Answer = $answer }
        } catch {
            $failure = $_
            $trouble = Get-DownloadTrouble $failure
            # Logs the response's status and the headers that name the server that answered. An odd
            # status can then be traced to GitHub, to a proxy or to how this script read it.
            try {
                $response = $failure.Exception.Response
                if ($response) {
                    Write-Log "  response: $([int]$response.StatusCode) $($response.StatusDescription)"
                    foreach ($name in @('Server', 'Via', 'X-GitHub-Request-Id', 'X-Cache', 'X-Served-By')) {
                        $value = $response.Headers[$name]
                        if ($value) { Write-Log "  response: ${name}: $value" }
                    }
                }
            } catch { }
        }
        $refused = $trouble -eq ' (not found)' -or $trouble -like ' (the server answered 4*'
        return @{ Rc = $(if ($refused) { 1 } else { 2 }); Trouble = $trouble; Failure = $failure; Answer = $null }
    }
}

# Runs an attempt up to four times, 3, 10 and 30 seconds apart, until it succeeds or its Rc is 1, a
# refusal that another try would not change. Rc is 2 if all four failed, and What, if given, tells
# the user before each new try.
function Invoke-RetryOnce([string]$What, [scriptblock]$Attempt) {
    foreach ($wait in @(3, 10, 30, 0)) {
        $result = & $Attempt
        if ($result.Rc -eq 0 -or $result.Rc -eq 1) { return $result }
        if ($wait -eq 0) { $result.Rc = 2; return $result }
        Write-Log "trying again in $wait seconds"
        if ($What) { Say "$What failed, so it is tried again in $wait seconds." }
        Start-Sleep -Seconds $wait
    }
}

# Stops the run when a download has failed four times, for the network or for an error at the
# server. The tablebases' downloads use it too, after Cadence is installed.
function Stop-Offline([string]$What, [string]$Trouble) {
    Fail "could not download $What$Trouble, after trying four times. $NetworkHint" $NotDownloaded
}

$NetworkHint = 'Check the network connection, or a proxy or firewall in the way, then run this again'

# Stops the run when a file does not match what the release published. Nothing is built in its
# place, because a download that was changed on its way may be changed again.
function Stop-Tampered([string]$Detail) {
    Say "$Detail."
    Say 'The file may be corrupt, or tampered with on its way here, so it is not installed, and Cadence is not built from source in its place.'
    Say "Run this again to download it afresh. If the same happens, report it: $IssuesUrl"
    Fail 'the download does not match the release, so nothing was installed' $NotTheRelease
}

# Fetches a release file into the work folder, and returns what Invoke-Fetch does.
function Save-Asset([string]$Name) {
    return (Invoke-Fetch "$AssetsUrl/$($script:Version)/$Name" (Join-Path $Work $Name))
}

# Downloads the release's SHA256SUMS into the work folder, once. A release without one has no binary
# that can be checked, so the run stops, unless Tolerant is given because the caller only wants to
# recognise an earlier install.
function Get-ReleaseSums([switch]$Tolerant) {
    $sums = Join-Path $Work 'SHA256SUMS'
    if ((Test-Path -LiteralPath $sums) -and (Get-Item -LiteralPath $sums).Length -gt 0) { return $true }
    $fetched = Save-Asset 'SHA256SUMS'
    if ($fetched.Rc -eq 0) { return $true }
    Remove-Item -Force -LiteralPath $sums -ErrorAction SilentlyContinue
    if ($Tolerant) {
        Write-Log "release $($script:Version)'s SHA256SUMS was not read$($fetched.Trouble)"
        return $false
    }
    if ($fetched.Rc -eq 2) { Stop-Offline "release $($script:Version)'s SHA256SUMS" $fetched.Trouble }
    Fail "release $($script:Version) publishes no checksum file$($fetched.Trouble), so none of its binaries can be checked; if the release exists, --source builds it from source at its tag" $NotTheRelease
}

# Returns the file that has this SHA-256 in SHA256SUMS, or an empty string.
function Get-ListedAs([string]$Sum) {
    foreach ($line in Get-Content -Path (Join-Path $Work 'SHA256SUMS')) {
        $parts = @("$line".Trim() -split '\s+')
        if ($parts.Count -ge 2 -and $parts[0] -eq $Sum) { return $parts[1].TrimStart('*') }
    }
    return ''
}

# Every release has each x86-64 build for Windows, except for AVX-512 before 0.7.0, which
# Test-Binary deals with before it calls this. Any other SHA256SUMS with no SHA-256 for a build is
# damaged, so the run stops as it does for a mismatch.
function Assert-SumsEntry([string]$File, [string]$Want) {
    if ($Want -cmatch '^[0-9a-f]{64}$') { return }
    Stop-Tampered "Release $($script:Version)'s SHA256SUMS gives no SHA-256 for $File, which every release of $($script:Version) has, so the file is damaged"
}

# Returns the SHA-256 that SHA256SUMS gives a file, or an empty string.
function Get-Listed([string]$Name) {
    foreach ($line in Get-Content -Path (Join-Path $Work 'SHA256SUMS')) {
        $parts = @("$line".Trim() -split '\s+')
        if ($parts.Count -ge 2 -and ($parts[1] -eq $Name -or $parts[1] -eq "*$Name")) { return $parts[0].ToLower() }
    }
    return ''
}

# Returns what Windows knows a file or folder by, its volume's serial number and its file index, or
# an empty string if it cannot be opened. Links, junctions and subst drives to one file all give the
# same answer.
function Get-FileIdentity([string]$Path) {
    try {
        if (-not ('CadenceInstall.FileId' -as [type])) {
            Add-Type -Namespace CadenceInstall -Name FileId -MemberDefinition @'
[StructLayout(LayoutKind.Sequential)]
public struct Info {
    public uint Attributes, CreatedLow, CreatedHigh, AccessedLow, AccessedHigh, WrittenLow, WrittenHigh;
    public uint Volume, SizeHigh, SizeLow, Links, IndexHigh, IndexLow;
}
[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern Microsoft.Win32.SafeHandles.SafeFileHandle CreateFile(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
[DllImport("kernel32.dll", SetLastError = true)]
public static extern bool GetFileInformationByHandle(Microsoft.Win32.SafeHandles.SafeFileHandle handle, out Info info);
public static string Of(string path) {
    using (var handle = CreateFile(path, 0, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero)) {
        Info info;
        if (handle.IsInvalid || !GetFileInformationByHandle(handle, out info)) { return ""; }
        return info.Volume.ToString("x8") + ":" + info.IndexHigh.ToString("x8") + info.IndexLow.ToString("x8");
    }
}
'@
        }
        return [CadenceInstall.FileId]::Of($Path)
    } catch {
        Write-Log "the identity of $Path was not read: $_"
        return ''
    }
}

# Whether two paths are one file or folder. They are compared by what Windows knows them by where
# both can be opened, and by their full spelling where not.
function Test-SameFile([string]$First, [string]$Second) {
    if (-not $First -or -not $Second) { return $false }
    $one = Get-FileIdentity $First
    $two = Get-FileIdentity $Second
    if ($one -and $two) { return $one -eq $two }
    return [System.IO.Path]::GetFullPath($First).TrimEnd('\') -eq [System.IO.Path]::GetFullPath($Second).TrimEnd('\')
}

function Get-Sha256([string]$Path) { return (Get-FileHash -Algorithm SHA256 -Path $Path).Hash.ToLower() }

# The release workflow attests every binary, which is a signed statement of where it was built, and
# gh can check that if it is installed and signed in. Only a refusal by gh fails and leaves Why, and
# any other answer is a warning, because the checksum and the bench still check the file.
#
# $GhRefusal holds gh's own words for each refusal, as it prints them in English.
$GhRefusal = 'verifying with issuer|HTTP 404: Not Found \(https://api\.github\.com/repos/[^ ]+/attestations/sha256:'
function Test-Attestation([string]$File) {
    $script:Attested = 'no'
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
        Say "Its build attestation was not verified: gh, GitHub's command line tool, is not installed."
        return $true
    }
    $ghArgs = @('attestation', 'verify', (Join-Path $Work $File), '--repo', $Repo,
        '--cert-identity', "https://github.com/$Repo/.github/workflows/release.yml@refs/tags/$($script:Version)")
    Write-Log ('$ gh ' + ($ghArgs -join ' '))
    $said = @(& gh @ghArgs 2>&1 | ForEach-Object { "$_".Trim() })
    $code = $LASTEXITCODE
    foreach ($line in $said) { Write-Log $line }
    Write-Log "(exit $code)"
    $last = "$(@($said | Where-Object { $_ }) | Select-Object -Last 1)"
    if ($code -eq 0) {
        $script:Attested = 'yes'
        Say "Its build attestation verifies: GitHub's release workflow built it at the tag $($script:Version)."
        return $true
    }
    # This is a refusal: the signature, or the workflow and tag it names, does not verify, or GitHub
    # holds no attestation for this file.
    if (($said -join "`n") -cmatch $GhRefusal) {
        $script:Why = "$File's build attestation does not verify ($last)"
        return $false
    }
    # gh exits with 4 when it is not signed in, and an older gh does not know the command or its
    # options.
    if ($code -eq 4) {
        Say 'Warning: Its build attestation was not verified: gh is installed but not signed in (gh auth login).'
    } elseif (($said -join "`n") -match 'unknown (command|flag|shorthand flag)') {
        Say 'Warning: Its build attestation was not verified: this gh is too old to check one.'
    } else {
        Say "Warning: Its build attestation was not verified: gh could not check it ($last)."
    }
    return $true
}

# Leaves the checked binary in Built, or in Why the reason that there is none for this system. A
# binary that does not match the release stops the run, and so does one that cannot run here, unless
# a lower build may be tried in its place.
function Test-Binary {
    if ($Arch -ne 'x86_64') {
        $script:Why = "Cadence's releases have no binary for Windows on arm64."
        return
    }
    $file = "cadence-$($script:Version)-windows-x86-64-$($script:Build).exe"
    [void](Get-ReleaseSums)
    $want = Get-Listed $file
    # A release older than the AVX-512 builds has none, and its AVX2 build runs here too.
    if (-not $want -and $script:Build -eq 'avx512' -and (Compare-Version $script:Version '0.7.0') -lt 0) {
        if ($script:Asked) {
            $script:Why = "Release $script:Version has no AVX-512 binary, as no release before 0.7.0 has."
            return
        }
        $script:Build = 'avx2'
        Say "Release $script:Version has no AVX-512 binary, so its AVX2 build, which also runs here, is taken."
        $file = "cadence-$($script:Version)-windows-x86-64-$($script:Build).exe"
        $want = Get-Listed $file
    }
    Assert-SumsEntry $file $want
    Say "Release $script:Version has a binary for this system: $file."
    # A binary that cannot run here is replaced by the build below it, AVX-512 by AVX2 and AVX2 by
    # generic, unless a build was asked for by name. A timeout stops the run, because it is no sign
    # that a lower build would run.
    while ($true) {
        $cannot = Test-ReleaseFile $file $want
        if (-not $cannot) { return }
        Say "$file cannot be used here: $cannot."
        $next = ''
        if (-not $script:Asked -and -not $script:Limited) {
            $next = switch ($script:Build) { 'avx512' { 'avx2' } 'avx2' { 'generic' } default { '' } }
        }
        if (-not $next) { break }
        $script:Build = $next
        $file = "cadence-$($script:Version)-windows-x86-64-$($script:Build).exe"
        $want = Get-Listed $file
        Assert-SumsEntry $file $want
        Say "The release's $($script:Build) build, $file, is tried in its place."
    }
    if ($script:Build -ne 'generic' -and -not $script:Asked) { Say '--generic takes the generic build instead, for any x86-64 with POPCNT.' }
    # A user would report this case, so the log is kept, as it is for a binary that Windows refused.
    $script:KeepLog = $true
    Stop-Install "Nothing was installed. --source builds Cadence $($script:Version) from source here instead." $CannotRun
}

# Checks a release binary against SHA256SUMS, its attestation and its bench, and leaves it in Built
# or returns why it cannot run here. A file that does not match the release stops the run.
function Test-ReleaseFile([string]$File, [string]$Want) {
    Step "Checking $File"
    $fetched = Save-Asset $File
    if ($fetched.Rc -eq 2) { Stop-Offline $File $fetched.Trouble }
    if ($fetched.Rc -ne 0) { Stop-Tampered "Release $($script:Version) lists $File in its SHA256SUMS and does not serve it$($fetched.Trouble)" }
    $path = Join-Path $Work $File
    $got = Get-Sha256 $path
    Write-Log "${File}: SHA-256 $got; SHA256SUMS: $Want"
    if ($got -ne $Want) { Stop-Tampered "$File's SHA-256 is $got and the release's SHA256SUMS says $Want" }
    Say "Its SHA-256 matches the release's SHA256SUMS."
    if (-not (Test-Attestation $File)) { Stop-Tampered $script:Why }
    $benchSum = Get-Listed 'bench.txt'
    if (-not $benchSum) { Stop-Tampered "Release $($script:Version)'s SHA256SUMS lists no bench.txt to check $File against" }
    # A build tried after the first is checked against the bench.txt already fetched.
    $bench = Join-Path $Work 'bench.txt'
    if (-not (Test-Path -LiteralPath $bench) -or (Get-Sha256 $bench) -ne $benchSum) {
        $fetched = Save-Asset 'bench.txt'
        if ($fetched.Rc -eq 2) { Stop-Offline "release $($script:Version)'s bench.txt" $fetched.Trouble }
        if ($fetched.Rc -ne 0) { Stop-Tampered "Release $($script:Version) lists bench.txt in its SHA256SUMS and does not serve it$($fetched.Trouble)" }
        if ((Get-Sha256 $bench) -ne $benchSum) { Stop-Tampered "The release's bench.txt does not match its SHA256SUMS" }
    }
    $benchWant = "$(Get-Content -Raw -Path $bench)".Trim()
    if (Test-BenchAndName $path $benchWant "Cadence $script:Version") {
        $script:Built = $path
        $script:From = 'release'
        return ''
    }
    if ($script:Fault -eq 'mismatch') { Stop-Tampered "${File}: $($script:Why)" }
    return $script:Why
}

# --- The build ---------------------------------------------------------------------------------

function Request-Source {
    if ($script:Source) {
        Step 'Building from source, as --source asks'
    } else {
        Say $script:Why
        Say 'Only a system the releases have no binary for is built from source without --source.'
        Step 'Building from source instead'
    }
    Say 'Building takes several minutes and about 2 GB of disk space, for the source, the Rust'
    Say 'version Cadence pins if it is not installed yet, and the build. Both are estimates.'
    New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
    try {
        $drive = Get-PSDrive -Name ($DataDir.Substring(0, 1)) -ErrorAction Stop
        $free = [math]::Floor($drive.Free / 1MB)
        Say "$DataDir has $free MB free."
        if ($free -lt 2048) { Say 'That may not be enough.' }
    } catch { }
    if (-not (Ask "Build Cadence $($script:Version) from source, at its tag $($script:Version)?" $true)) { Stop-Install 'Nothing was installed.' }
}

function Test-Git {
    if (Get-Command git -ErrorAction SilentlyContinue) {
        Write-Log ('git: ' + (git --version))
        return
    }
    Say "Git is needed to fetch Cadence's source, and it is not installed."
    Say 'Install Git for Windows from https://git-scm.com/download/win, or with: winget install --id Git.Git -e'
    Fail 'git is not installed'
}

function Get-MsvcVersion {
    $component = 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64'
    if ($Arch -ne 'x86_64') { $component = 'Microsoft.VisualStudio.Component.VC.Tools.ARM64' }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (-not (Test-Path $vswhere)) { return '' }
    $found = & $vswhere -latest -products '*' -requires $component -property installationVersion 2>$null
    return "$($found | Select-Object -First 1)".Trim()
}

function Test-Linker {
    $found = Get-MsvcVersion
    if ($found) {
        Write-Log "linker: Visual Studio C++ build tools $found"
        return
    }
    Say "Rust needs Microsoft's C++ build tools to link with, and they are not installed."
    if (-not (Get-Command winget -ErrorAction SilentlyContinue)) {
        Fail 'winget is not available: install the Visual Studio Build Tools with C++ from https://visualstudio.microsoft.com/visual-cpp-build-tools/, then run this again'
    }
    if (-not (Ask 'Install them now with winget (several GB, and Windows may ask for permission)?' $true)) {
        Stop-Install 'Install the Visual Studio Build Tools with C++, then run this again.'
    }
    $code = Invoke-Logged 'winget' @('install', '--id', 'Microsoft.VisualStudio.2022.BuildTools', '-e',
        '--accept-package-agreements', '--accept-source-agreements', '--override',
        '--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended')
    if ($code -ne 0) { Fail "the build tools' install failed" }
    Set-StateValue 'installed_compiler' "the Visual Studio 2022 Build Tools, which 'winget uninstall --id Microsoft.VisualStudio.2022.BuildTools' removes"
    $found = Get-MsvcVersion
    if (-not $found) { Fail 'the C++ build tools are still not found after the install' }
    Write-Log "linker: Visual Studio C++ build tools $found"
}

function Install-Rustup {
    $rustupArch = 'x86_64'
    if ($Arch -ne 'x86_64') { $rustupArch = 'aarch64' }
    $init = Join-Path $Work 'rustup-init.exe'
    $fetched = Invoke-Fetch "https://win.rustup.rs/$rustupArch" $init
    if ($fetched.Rc -eq 2) { Stop-Offline 'rustup-init.exe' $fetched.Trouble }
    if ($fetched.Rc -ne 0) { Fail "could not download rustup-init.exe$($fetched.Trouble)" $NotDownloaded }
    if ((Invoke-Logged $init @('-y', '--default-toolchain', 'none')) -ne 0) { Fail "rustup's install failed" }
    $env:Path = "$CargoBin;$env:Path"
    if (-not (Get-Command rustup -ErrorAction SilentlyContinue)) { Fail 'rustup is still not found after its install' }
    Set-StateValue 'installed_rust' "rustup and every Rust toolchain it holds, which 'rustup self uninstall' removes"
}

function Test-Rust {
    if (Test-Path $CargoBin) { $env:Path = "$CargoBin;$env:Path" }
    if (Get-Command rustup -ErrorAction SilentlyContinue) {
        Write-Log ('rustup: ' + "$(rustup --version 2>$null | Select-Object -First 1)")
        return
    }
    if (Get-Command cargo -ErrorAction SilentlyContinue) {
        Say "This Rust came without rustup, as a package manager's does, so it cannot fetch the Rust version Cadence pins."
    } else {
        Say 'Rust is not installed.'
    }
    $choice = Select-Choice 'How would you like to go on?' @(
        'Install rustup now, from rust-lang.org',
        'Show the steps to install it by hand',
        'Quit')
    switch ($choice) {
        1 { Install-Rustup }
        2 {
            Say '1. Download rustup-init.exe from https://rustup.rs and run it.'
            Say '2. Open a new terminal, so cargo is on your PATH.'
            Say '3. Run this script again. The Rust version Cadence pins installs at its first build.'
            Stop-Install 'Nothing was installed.'
        }
        default { Stop-Install 'Nothing was installed.' }
    }
}

# Checks that the repository has a tag for the version, and leaves in Tagged the commit that an
# annotated tag names. A release's tag must be annotated, but a test base's may be plain, which
# leaves Tagged empty.
function Resolve-Tag {
    $listed = Invoke-RetryOnce "Listing the releases at $RepoUrl" {
        Write-Log "`$ git ls-remote --tags $RepoUrl"
        $listing = @(git ls-remote --tags $RepoUrl 2>&1)
        if ($LASTEXITCODE -eq 0) { return @{ Rc = 0; Lines = $listing } }
        foreach ($line in $listing) { Write-Log "$line" }
        return @{ Rc = 2; Lines = @() }
    }
    if ($listed.Rc -ne 0) { Fail "could not list the releases at $RepoUrl, after trying four times. $NetworkHint" $NotDownloaded }
    $tags = @($listed.Lines | ForEach-Object { "$_" -replace '^.*refs/tags/', '' })
    if ($tags -notcontains $script:Version) {
        if ($script:Version.Contains('+')) { Fail "there is no test base $script:Version at $RepoUrl" }
        Fail "there is no release $script:Version at $RepoUrl"
    }
    # An annotated tag is listed twice, the second time with the commit that it names.
    $script:Tagged = ''
    foreach ($line in $listed.Lines) {
        $parts = @("$line".Trim() -split '\s+')
        if ($parts.Count -ge 2 -and $parts[1] -ceq "refs/tags/$($script:Version)^{}") { $script:Tagged = $parts[0]; break }
    }
    if ($script:Version.Contains('+')) { return }
    if ($script:Tagged -cnotmatch '^[0-9a-f]{40}$') {
        Fail "the tag $($script:Version) at $RepoUrl is not an annotated tag naming a commit, as a release's is, so it is not built" $NotTheRelease
    }
}

function Get-Source {
    Step "Fetching Cadence $script:Version"
    $script:Src = Join-Path $Work 'cadence'
    if (Test-Path $script:Src) { Remove-Item -Recurse -Force $script:Src }
    $code = Invoke-Logged 'git' @('-c', 'init.defaultBranch=main', 'init', '--quiet', $script:Src)
    if ($code -ne 0) { Fail "could not create $($script:Src)" }
    $code = Invoke-Logged 'git' @('-C', $script:Src, 'remote', 'add', 'origin', $RepoUrl)
    if ($code -ne 0) { Fail "could not name the repository in $($script:Src)" }
    # The build names itself from the release's annotated tag, so the tag is fetched as itself.
    $fetched = Invoke-RetryOnce "Fetching Cadence $script:Version" {
        $code = Invoke-Logged 'git' @('-C', $script:Src, 'fetch', '--quiet', '--depth', '1', 'origin',
            "+refs/tags/$($script:Version):refs/tags/$($script:Version)")
        return @{ Rc = $(if ($code -eq 0) { 0 } else { 2 }) }
    }
    if ($fetched.Rc -ne 0) { Fail "could not fetch Cadence $script:Version, after trying four times. $NetworkHint" $NotDownloaded }
    $code = Invoke-Logged 'git' @('-C', $script:Src, '-c', 'advice.detachedHead=false', 'checkout', '--quiet',
        '--detach', "refs/tags/$($script:Version)")
    if ($code -ne 0) { Fail "could not check out Cadence $script:Version" }
}

# The source must be the commit that the release's tag names, and must match what the release
# publishes, before anything is built from it. A test base has no release to match.
function Test-Commit {
    $got = "$(git -C $script:Src rev-parse HEAD 2>$null)".Trim()
    if ($LASTEXITCODE -ne 0 -or -not $got) { Fail "could not read the commit Cadence $($script:Version) was fetched at" }
    Write-Log "fetched commit: $got; the tag names: $(if ($script:Tagged) { $script:Tagged } else { 'none' })"
    if ($script:Version.Contains('+')) {
        Say "Test base $($script:Version) is commit $got; a test base has no release to name one."
        return
    }
    if ($got -ne $script:Tagged) {
        Fail "the tag $($script:Version) names commit $($script:Tagged), and the source fetched at it is commit $got, so it is not built" $NotTheRelease
    }
    Say "The tag $($script:Version) names commit $got, the one fetched."
    Test-Released $got
}

# Fetches a file that the release's SHA256SUMS lists into the work folder, and checks its SHA-256.
function Save-ReleaseFile([string]$Name) {
    $fetched = Save-Asset $Name
    if ($fetched.Rc -eq 2) { Stop-Offline "release $($script:Version)'s $Name" $fetched.Trouble }
    if ($fetched.Rc -ne 0) { Stop-Tampered "Release $($script:Version) lists $Name in its SHA256SUMS and does not serve it$($fetched.Trouble)" }
    if ((Get-Sha256 (Join-Path $Work $Name)) -ne (Get-Listed $Name)) { Stop-Tampered "The release's $Name does not match its SHA256SUMS" }
}

# Checks the source against the release's bench.txt and against the commit that its SOURCE names, if
# the release has one. A version with no SHA256SUMS has no release to check against.
function Test-Released([string]$Got) {
    $sums = Join-Path $Work 'SHA256SUMS'
    if (-not ((Test-Path -LiteralPath $sums) -and (Get-Item -LiteralPath $sums).Length -gt 0)) {
        $fetched = Save-Asset 'SHA256SUMS'
        if ($fetched.Rc -eq 2) { Stop-Offline "release $($script:Version)'s SHA256SUMS" $fetched.Trouble }
        if ($fetched.Rc -ne 0) {
            Remove-Item -Force -LiteralPath $sums -ErrorAction SilentlyContinue
            Say "Version $($script:Version) publishes no SHA256SUMS$($fetched.Trouble), so it has no release to hold its source to, and it is built at its tag."
            return
        }
    }
    if (-not (Get-Listed 'bench.txt')) { Stop-Tampered "Release $($script:Version)'s SHA256SUMS lists no bench.txt to check its source against" }
    Save-ReleaseFile 'bench.txt'
    $released = "$(Get-Content -Raw -Path (Join-Path $Work 'bench.txt'))".Trim()
    $own = ''
    $ownPath = Join-Path $script:Src 'bench.txt'
    if (Test-Path -LiteralPath $ownPath) { $own = "$(Get-Content -Raw -Path $ownPath)".Trim() }
    if ($released -cne $own) {
        Fail "release $($script:Version)'s bench.txt says $(if ($released) { $released } else { 'nothing' }) and the source at its tag says $(if ($own) { $own } else { 'nothing' }), so it is not built" $NotTheRelease
    }
    Say "The source's bench.txt says $own, as the release's does."
    if (-not (Get-Listed 'SOURCE')) {
        Say "Release $($script:Version) lists no SOURCE in its SHA256SUMS, so it predates the file naming a release's commit, and its tag and bench.txt are the checks."
        return
    }
    Save-ReleaseFile 'SOURCE'
    Say "Release $($script:Version)'s SOURCE matches its SHA256SUMS."
    if (-not (Test-Attestation 'SOURCE')) { Stop-Tampered $script:Why }
    $named = "$(Get-Content -Raw -Path (Join-Path $Work 'SOURCE'))".Trim()
    if ($named -cnotmatch '^[0-9a-f]{40}$') { Stop-Tampered "Release $($script:Version)'s SOURCE names no commit" }
    if ($named -ne $Got) {
        Fail "release $($script:Version)'s SOURCE names commit $named, and its tag names $Got, so it is not built" $NotTheRelease
    }
    Say "Release $($script:Version)'s SOURCE names commit $Got, the one fetched."
}

function Test-Toolchain([string]$Channel) {
    return [bool](@(rustup toolchain list 2>$null) -match ('^' + [regex]::Escape($Channel) + '-'))
}

# Records the toolchain that this run added, so that the uninstall can name it.
function Add-ToolchainRecord {
    if (-not $script:Adding) { return }
    Set-StateValue 'installed_toolchain' "Rust $($script:Adding), which 'rustup toolchain uninstall $($script:Adding)' removes"
    $script:Adding = ''
}

function Initialize-Toolchain {
    Step 'The Rust toolchain'
    # A toolchain that this run adds is recorded only once it is there.
    $pinned = ''
    $pin = Join-Path $script:Src 'rust-toolchain.toml'
    if (Test-Path -LiteralPath $pin) {
        foreach ($line in Get-Content -LiteralPath $pin) {
            if ($line -match '^channel\s*=\s*"(.*)"$') { $pinned = $Matches[1] }
        }
    }
    $script:Adding = ''
    if ($pinned -and -not (Test-Toolchain $pinned)) { $script:Adding = $pinned }
    Push-Location $script:Src
    try {
        if ((Invoke-Logged 'rustup' @('toolchain', 'install')) -eq 0) {
            Add-ToolchainRecord
        } else {
            Say 'This rustup installs the Rust version Cadence pins as the build starts instead.'
        }
        Write-Log ('rustc: ' + "$(rustc --version 2>&1)")
        Write-Log ('cargo: ' + "$(cargo --version 2>&1)")
        $script:Triple = "$(rustc -vV 2>$null | Where-Object { $_ -match '^host: ' })" -replace '^host: ', ''
    } finally {
        Pop-Location
    }
    if (-not $script:Triple) { Fail 'rustc does not name the system it builds for' }
    Write-Log "target: $script:Triple"
}

# Returns the rustflags that a config file of the repository sets for the target. It reads an array
# of strings or one string of words, and sets Unreadable for any other form.
function Get-RepoFlags([string]$Path) {
    $result = @{ Flags = @(); Unreadable = $false }
    if (-not (Test-Path -LiteralPath $Path)) { return $result }
    $on = $false
    $grab = $false
    $key = $false
    $raw = ''
    foreach ($line in Get-Content -LiteralPath $Path) {
        if ($line -match '^\s*#') { continue }
        $line = $line -replace '\s*#[^"]*$', ''
        if ($line -eq "[target.$($script:Triple)]") { $on = $true; continue }
        if ($line -match '^\[') { $on = $false }
        if ($on -and $line -match '^\s*rustflags\s*=') {
            $key = $true
            $grab = $true
            $line = $line.Substring($line.IndexOf('=') + 1)
        }
        if ($grab) {
            $raw += ' ' + $line
            if ($raw -match '^\s*"' -or $line.Contains(']')) { $grab = $false }
        }
    }
    if (-not $key) { return $result }
    if ($raw -match '^\s*\[') {
        foreach ($match in [regex]::Matches($raw, '"([^"]*)"')) { $result.Flags += $match.Groups[1].Value }
        if ([regex]::Replace($raw, '"[^"]*"', '') -match '[^\[\]\s,]') { $result.Unreadable = $true }
    } elseif ($raw -match '^\s*"([^"]*)"\s*$') {
        $result.Flags = @($Matches[1] -split '\s+' | Where-Object { $_ })
    } else {
        $result.Unreadable = $true
    }
    return $result
}

# Sets a variable for this process and the programs it starts. The .NET of Windows PowerShell
# deletes a variable that is set to an empty value, so kernel32 sets that one.
function Set-ProcessVariable([string]$Name, $Value) {
    if ($null -eq $Value -or "$Value") {
        [Environment]::SetEnvironmentVariable($Name, $Value, 'Process')
        return
    }
    try {
        if (-not ('CadenceInstall.Env' -as [type])) {
            Add-Type -Namespace CadenceInstall -Name Env -MemberDefinition @'
[DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
public static extern bool SetEnvironmentVariable(string name, string value);
'@
        }
        [void][CadenceInstall.Env]::SetEnvironmentVariable($Name, '')
    } catch {
        Write-Log "could not set $Name empty: $_"
    }
}

function Invoke-Build {
    Step "Building Cadence $script:Version"
    $cargoArgs = @('build', '--release', '--locked', '-p', 'cadence-engine', '--bin', 'cadence')
    $files = @('.cargo\config.toml')
    $section = '^\[target\.' + [regex]::Escape($script:Triple) + '\]'
    $script:Made = $script:Build
    if ($script:Build -eq 'generic') {
        $generic = Join-Path $script:Src '.cargo\x86-64-generic.toml'
        if ((Test-Path $generic) -and (Select-String -Path $generic -Pattern $section -Quiet)) {
            $cargoArgs += @('--config', '.cargo/x86-64-generic.toml')
            $files += '.cargo\x86-64-generic.toml'
        } else {
            Say "Cadence $script:Version has no generic settings for $script:Triple, so it is built for that system's baseline."
            $script:Made = 'baseline'
        }
    } elseif ($script:Build -eq 'avx512') {
        # A version older than the AVX-512 builds has no settings for them, but its AVX2 ones run
        # here.
        $avx512 = Join-Path $script:Src '.cargo\x86-64-avx512.toml'
        if ((Test-Path $avx512) -and (Select-String -Path $avx512 -Pattern $section -Quiet)) {
            $cargoArgs += @('--config', '.cargo/x86-64-avx512.toml')
            $files += '.cargo\x86-64-avx512.toml'
        } else {
            Say "Cadence $script:Version has no AVX-512 settings for $script:Triple, so it is built as the AVX2 build."
            $script:Made = 'avx2'
        }
    } elseif ($script:Build -eq 'avx2') {
        if (-not (Select-String -Path (Join-Path $script:Src '.cargo\config.toml') -Pattern $section -Quiet)) {
            Say "Cadence $script:Version has no AVX2 settings for $script:Triple, so it is built for that system's baseline."
            $script:Made = 'baseline'
        }
    }
    # The repository's own flags, in the order Cargo would join them, are passed in
    # CARGO_ENCODED_RUSTFLAGS. That variable takes the place of every other source: RUSTFLAGS, a
    # target's own variable and any config file.
    $flags = @()
    foreach ($file in $files) {
        $read = Get-RepoFlags (Join-Path $script:Src $file)
        # If this script cannot read a rustflags key, the build would run without those flags, so
        # nothing is built.
        if ($read.Unreadable) { Fail "$file sets rustflags for $($script:Triple) in a form this script cannot read, so nothing is built" }
        $flags += $read.Flags
    }
    $encoded = $flags -join [char]0x1f
    Write-Log ('rustflags: ' + ($flags -join ' '))
    $names = @('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', ('CARGO_TARGET_' + $script:Triple.ToUpper().Replace('-', '_') + '_RUSTFLAGS'))
    $saved = @{}
    foreach ($name in $names) {
        $saved[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
        [Environment]::SetEnvironmentVariable($name, $null, 'Process')
    }
    Set-ProcessVariable 'CARGO_ENCODED_RUSTFLAGS' $encoded
    Push-Location $script:Src
    try {
        $code = Invoke-Logged 'cargo' $cargoArgs
    } finally {
        Pop-Location
        foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $saved[$name], 'Process') }
    }
    if ($code -ne 0) { Fail 'the build failed' }
    # rustup may have installed the toolchain only as the build started, so this looks again.
    if ($script:Adding -and (Test-Toolchain $script:Adding)) { Add-ToolchainRecord }
    $script:Built = Join-Path $script:Src 'target\release\cadence.exe'
    if (-not (Test-Path $script:Built)) { Fail "the build left no binary at $script:Built" }
    $script:From = 'source'
}

# Runs a binary's bench and asks for its name, and leaves the reason in Why if either is not the one
# wanted. Fault is mismatch if it ran and answered otherwise, and run if it could not run here.
function Test-BenchAndName([string]$Binary, [string]$Want, [string]$Name) {
    $script:Fault = 'run'
    Say 'Running its bench.'
    Write-Log '$ cadence bench'
    $run = Invoke-Limited $Binary 'bench' '' $BenchSeconds
    if ($run.Failed) {
        $script:Why = "it cannot start on this system, $($run.Failed)"
        return $false
    }
    if ($script:Limited) {
        $script:Why = "its bench did not finish within $BenchSeconds seconds, so it was stopped"
        return $false
    }
    $code = $run.Code
    $lines = @($run.Out -split "`r?`n" | Where-Object { $_.Trim() })
    $got = ''
    if ($lines.Count -gt 0) { $got = ("$($lines[-1])".Trim() -split '\s+')[0] }
    Write-Log "bench: exit $code, $got; bench.txt: $Want"
    if ($code -ne 0) {
        # This is STATUS_ILLEGAL_INSTRUCTION.
        $what = if ($code -eq -1073741795) { ' (an illegal instruction, one this processor lacks)' } else { '' }
        $script:Why = "it stopped in its bench with exit $code$what"
        return $false
    }
    if (-not $got -or $got -ne $Want) {
        $script:Fault = 'mismatch'
        $script:Why = "its bench counts $(if ($got) { "$got nodes" } else { 'no nodes' }) and bench.txt says $Want"
        return $false
    }
    $script:Id = Get-IdName $Binary
    Write-Log "id name: $script:Id, exit $($script:UciRun.Code)"
    if ($script:Limited) {
        $script:Why = "it did not answer uci within $UciSeconds seconds, so it was stopped"
        return $false
    }
    # A binary that stops while it answers cannot run here, as one that stops in its bench cannot.
    # Only one that runs and gives another name is a mismatch.
    if ($script:UciRun.Failed) {
        $script:Why = "it cannot start on this system, $($script:UciRun.Failed)"
        return $false
    }
    if ($script:UciRun.Code -ne 0) {
        $what = if ($script:UciRun.Code -eq -1073741795) { ' (an illegal instruction, one this processor lacks)' } else { '' }
        $script:Why = "it stopped while answering uci with exit $($script:UciRun.Code)$what"
        return $false
    }
    if ($script:Id -ne $Name) {
        $script:Fault = 'mismatch'
        $script:Why = "it calls itself '$script:Id' and not '$Name'"
        return $false
    }
    Say "The bench counts $got nodes, as bench.txt says, and the engine calls itself $script:Id."
    return $true
}

# A release calls itself by its version. A test base's build calls itself by the version's -dev-
# name and its commit.
function Test-Build {
    Step 'Checking the build'
    $name = "Cadence $script:Version"
    if ($script:Version.Contains('+')) {
        $commit = "$(git -C $script:Src rev-parse HEAD)".Trim()
        $name = 'Cadence ' + $script:Version.Split('+')[0] + '-dev-' + $commit.Substring(0, 7)
    }
    $want = (Get-Content -Raw -Path (Join-Path $script:Src 'bench.txt')).Trim()
    if (-not (Test-BenchAndName $script:Built $want $name)) {
        $code = if ($script:Fault -eq 'mismatch') { $NotTheRelease } else { $CannotRun }
        Fail "$script:Why, so it is not installed" $code
    }
}

# --- The install -------------------------------------------------------------------------------

# Sets Dest and Target, where the binary goes: --dir's folder, or the recorded folder while the
# binary is still there, or the default.
function Get-TargetPath {
    $previous = Get-StatePath 'binary'
    $script:Where = 'default'
    $script:Dest = $DefaultPrefix
    if ($script:Prefix) {
        $script:Where = 'dir'
        $script:Dest = $script:Prefix
    } elseif ($previous -and (Test-Path -LiteralPath $previous)) {
        $script:Where = 'before'
        $script:Dest = Split-Path -Parent $previous
    }
    $script:Target = Join-Path $script:Dest 'cadence.exe'
}

# Leaves in Installed the version recorded for Target, and in HeldBuild and HeldFrom its build and
# whether it came from a release or from source. The record is trusted only while the file has the
# SHA-256 recorded with it, and the file itself is never run.
function Get-InstalledVersion {
    $script:Installed = ''
    $script:HeldBuild = ''
    $script:HeldFrom = ''
    $script:Earlier = $false
    if (-not (Test-Path -LiteralPath $script:Target -PathType Leaf)) { return }
    if (-not (Test-SameFile (Get-StatePath 'binary') $script:Target)) { return }
    $sum = Get-StateValue 'sha256'
    if (-not $sum) {
        $script:Earlier = $true
        return
    }
    if ((Get-Sha256 $script:Target) -ne $sum) { return }
    $script:Installed = Get-StateValue 'version'
    $script:HeldBuild = Get-StateValue 'build'
    $script:HeldFrom = Get-StateValue 'from'
}

# Leaves in Released the published binary with this SHA-256, from the digests that GitHub's API
# lists for the newest 100 releases. It returns false, with the reason in Unlisted, if that list
# cannot be read.
function Find-ReleasedAs([string]$Sum) {
    $script:Released = ''
    $script:Unlisted = ''
    $headers = @{}
    if ($env:GITHUB_TOKEN) { $headers['Authorization'] = "Bearer $env:GITHUB_TOKEN" }
    $fetched = Invoke-Fetch "${ApiUrl}?per_page=100" '' $headers
    if ($fetched.Rc -ne 0) {
        $script:Unlisted = $fetched.Trouble
        return $false
    }
    $releases = $fetched.Answer
    foreach ($release in @($releases)) {
        foreach ($asset in @($release.assets)) {
            if ($asset -and $asset.PSObject.Properties['digest'] -and "$($asset.digest)" -eq "sha256:$Sum") {
                $script:Released = "$($asset.name)"
                return $true
            }
        }
    }
    return $true
}

# Earlier installers recorded only the binary's path, so their install is recognised by its SHA-256
# among the release's binaries and then recorded in full. Any other file there may be replaced.
function Find-EarlierInstall {
    Step 'The installed Cadence'
    $sum = Get-Sha256 $script:Target
    $name = ''
    $sums = $false
    if (-not $script:Version.Contains('+') -and (Get-ReleaseSums -Tolerant)) {
        $sums = $true
        $name = Get-ListedAs $sum
    }
    if ($name.StartsWith("cadence-$($script:Version)-")) {
        Say "An earlier installer put Cadence at $($script:Target) without recording its version; its SHA-256 is release $($script:Version)'s $name."
        $script:Installed = $script:Version
        $script:HeldBuild = if ($name -match '-generic(\.exe)?$') { 'generic' } elseif ($name -match '-avx512(\.exe)?$') { 'avx512' } elseif ($name -match '-avx2(\.exe)?$') { 'avx2' } else { 'native' }
        $script:HeldFrom = 'release'
        Set-StateValue 'version' $script:Installed
        Set-StateValue 'sha256' $sum
        Set-StateValue 'build' $script:HeldBuild
        Set-StateValue 'from' 'release'
        return
    }
    if ($sums) {
        Say "An earlier installer put Cadence at $($script:Target) without recording its version, and its SHA-256 is none of release $($script:Version)'s."
    } else {
        Say "An earlier installer put Cadence at $($script:Target) without recording its version."
    }
    # The version is unknown, so the file is replaced by default only with the newest release, and
    # only if it is another release's binary and not one put there by hand.
    $default = $false
    if (-not $script:AskedVersion) {
        if (-not (Find-ReleasedAs $sum)) {
            Say "The list of published releases could not be read$($script:Unlisted), so whether it is a release's binary is not known."
        } elseif ($script:Released) {
            Say "Its SHA-256 is that of $($script:Released), another release's binary."
            $default = $true
        } else {
            Say "Its SHA-256 is that of no published release's binary."
        }
    }
    # --yes with --version installs that version over whatever is there.
    if ($script:Yes -and $script:AskedVersion) {
        Say "Replacing it with Cadence $($script:Version), as --yes and --version $($script:Version) ask."
    } elseif (-not (Ask "Replace it with Cadence $($script:Version)?" $default)) {
        Stop-Install 'Kept the one there; nothing was installed.'
    }
    $script:Replace = $true
}

# If the same version is installed the run stops as up to date, unless another build or a build from
# source is asked for. An older one is upgraded unless declined, and a newer one is kept unless a
# downgrade is asked for.
function Compare-Installed {
    Get-TargetPath
    Get-InstalledVersion
    if ($script:Earlier) { Find-EarlierInstall }
    if (-not $script:Installed) { return }
    if (-not $script:Earlier) { Step 'The installed Cadence' }
    $order = Compare-Version $script:Installed $script:Version
    if ($order -eq 0) {
        # A baseline build was made for a target with no AVX2 or generic settings, so any build
        # asked for there is that same one.
        if ($Arch -eq 'x86_64' -and $script:Asked -and $script:HeldBuild -ne $script:Build -and $script:HeldBuild -ne 'baseline') {
            $held = if ($script:HeldBuild) { " in the $($script:HeldBuild) build" } else { '' }
            Say "Cadence $($script:Version) is installed at $($script:Target)$held, and the $($script:Build) build is asked for, so it is replaced."
            $script:Replace = $true
        } elseif ($script:Source -and $script:HeldFrom -ne 'source') {
            Say "Cadence $($script:Version) is installed at $($script:Target), and --source asks for it built from source, so it is replaced."
            $script:Replace = $true
        } else {
            Say "Cadence $($script:Version) is already installed at $($script:Target), so it is up to date."
            $script:UpToDate = $true
        }
    } elseif ($order -lt 0) {
        Say "Cadence $($script:Installed) is installed at $($script:Target), and $($script:Version) is available."
        if (-not (Ask "Upgrade it to $($script:Version)?" $true)) { Stop-Install "Kept Cadence $($script:Installed); nothing was installed." }
        $script:Replace = $true
    } else {
        Say "Cadence $($script:Installed) is installed at $($script:Target). It is newer than $($script:Version), so installing $($script:Version) would be a downgrade."
        # --yes takes a downgrade only where --version names the release.
        if ($script:Yes -and $script:AskedVersion) {
            Say "Downgrading it to $($script:Version), as --yes and --version $($script:Version) ask."
        } elseif (-not (Ask "Downgrade it to $($script:Version)?" $false)) {
            Stop-Install "Kept Cadence $($script:Installed); nothing was installed."
        }
        $script:Replace = $true
    }
}

function Install-Binary {
    Step 'Installing'
    switch ($script:Where) {
        'dir' { Say "Installing into $($script:Dest), as --dir asks." }
        'before' { Say "Installing into $($script:Dest), where Cadence was installed before." }
        default { Say "Installing into $($script:Dest), the default folder; --dir DIR installs into DIR instead." }
    }
    $script:MadeBin = Get-FirstMissing $script:Dest
    New-Item -ItemType Directory -Force -Path $script:Dest | Out-Null
    # A file that this script has no record of is never run to ask its name, because it may not be
    # Cadence.
    if ((Test-Path -LiteralPath $script:Target) -and -not $script:Replace) {
        Say "There is already a file at $($script:Target), whose version this script has no record of."
        if (-not (Ask 'Replace it?' ($script:Mode -eq 'update'))) { Stop-Install 'Kept the one there; nothing was installed.' }
    }
    try {
        Copy-Item -Force -Path $script:Built -Destination $script:Target -ErrorAction Stop
    } catch {
        Fail "could not write $($script:Target); if Cadence is running, close it and run this again"
    }
    $previous = Get-StatePath 'binary'
    if ($previous -and (Test-Path -LiteralPath $previous) -and -not (Test-SameFile $previous $script:Target)) { Remove-Previous $previous }
    # Whatever the steps above did, the install must end with the checked binary at the target.
    $want = Get-Sha256 $script:Built
    if (-not (Test-Path -LiteralPath $script:Target -PathType Leaf) -or (Get-Sha256 $script:Target) -ne $want) {
        Say "The binary at $($script:Target) was missing or changed after the install, so it is copied again."
        try {
            Copy-Item -Force -Path $script:Built -Destination $script:Target -ErrorAction Stop
        } catch {
            Fail "could not write $($script:Target)"
        }
        if ((Get-Sha256 $script:Target) -ne $want) { Fail "the binary at $($script:Target) does not match the one checked" $NotTheRelease }
    }
    Set-StateValue 'binary' $script:Target
    Clear-KeptAt $script:Target
    Set-StateValue 'version' $script:Version
    Set-StateValue 'sha256' (Get-Sha256 $script:Target)
    Set-StateValue 'build' $(if ($script:Made) { $script:Made } else { $script:Build })
    Set-StateValue 'from' $script:From
    # The folders that this run made are recorded, so that an uninstall can remove them once they
    # are empty.
    foreach ($made in @(@('made_bin', $script:MadeBin), @('made_data', $script:MadeData))) {
        if ($made[1] -and -not (Get-StateValue $made[0])) { Set-StateValue $made[0] $made[1] }
    }
    Say "Installed $script:Target."
}

# Returns the user PATH's entries as the registry holds them, with any %VARIABLE% left unexpanded.
function Get-UserPath {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    if (-not $key) { return @() }
    try {
        return @([string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames') -split ';' | Where-Object { $_ })
    } finally {
        $key.Close()
    }
}

# Writes the user PATH back as the kind of value it was, so that a %VARIABLE% in it stays one, or
# deletes it once empty. Clearing a variable that was never set then tells running programs that the
# environment changed.
function Set-UserPath([string[]]$Entries) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    try {
        $kind = [Microsoft.Win32.RegistryValueKind]::ExpandString
        if ($key.GetValueNames() -contains 'Path') { $kind = $key.GetValueKind('Path') }
        $kept = @($Entries | Where-Object { $_ })
        if ($kept.Count -gt 0) { $key.SetValue('Path', ($kept -join ';'), $kind) } else { $key.DeleteValue('Path', $false) }
    } finally {
        $key.Close()
    }
    [Environment]::SetEnvironmentVariable('CADENCE_INSTALLER_UNSET', $null, 'User')
}

# Removes a folder that this script added to the user PATH, and asks first unless Now is given. It
# returns whether the folder is off the PATH, which is false if the user keeps it.
function Remove-FromPath([string]$Added, [switch]$Now) {
    $entries = @(Get-UserPath)
    if ($entries -notcontains $Added) {
        Say "$Added is not on your user PATH, so there is nothing to remove there."
    } elseif ($Now -or (Ask "Remove $Added from your PATH, which this script added?" $true)) {
        Set-UserPath @($entries | Where-Object { $_ -ne $Added })
        Say "Removed $Added from your PATH."
    } else {
        return $false
    }
    return $true
}

# Offers to remove a copy that an earlier run installed in another folder, with the PATH entry this
# script added for it. The record then names one install, and the uninstall leaves nothing behind.
function Remove-Previous([string]$Previous) {
    if (Test-SameFile $Previous $script:Target) { return }
    $folder = Split-Path -Parent $Previous
    $sum = Get-StateValue 'sha256'
    $default = $true
    Say "An earlier run installed Cadence at $Previous."
    # A copy that is not the file recorded there may be the user's own, so it is kept by default.
    if (-not $sum) {
        Say 'No SHA-256 was recorded for it, so it may not be the file installed there.'
        $default = $false
    } elseif ((Get-Sha256 $Previous) -ne $sum) {
        Say 'It has changed since it was installed: its SHA-256 is not the one recorded.'
        $default = $false
    }
    if (-not (Ask 'Remove that copy, and the PATH entry this script added for it?' $default)) {
        Save-Kept $Previous $folder $sum
        Say 'Kept it. The install record still names it, so an uninstall offers to remove it and its PATH entry.'
        return
    }
    try {
        Remove-Item -Force -LiteralPath $Previous -ErrorAction Stop
    } catch {
        Fail "could not remove $Previous; if Cadence is running, close it and run this again"
    }
    Say "Removed $Previous."
    $added = Get-StateValue 'path_windows'
    if ($added -and (Test-SameFile $added $folder)) {
        [void](Remove-FromPath $added -Now)
        Remove-StateValue 'path_windows'
    }
}

# Returns the slot name of each kept copy in the record.
function Get-KeptSlots {
    return @(Get-StateLines | Where-Object { $_ -match '^(kept[0-9]+)_binary=' } | ForEach-Object { ($_ -split '_binary=')[0] })
}

# Records a copy that the user keeps under a slot of its own, with the PATH entry this script added
# for its folder. The uninstall can then still offer to remove them.
function Save-Kept([string]$Previous, [string]$Folder, [string]$Sum) {
    $last = @(Get-KeptSlots | ForEach-Object { [int]$_.Substring(4) } | Sort-Object | Select-Object -Last 1)
    $slot = 'kept' + $(if ($last.Count -gt 0) { $last[0] + 1 } else { 1 })
    Set-StateValue "$($slot)_binary" $Previous
    # The SHA-256 is recorded only while the copy matches it, because it marks the copy as the file
    # that was installed.
    if ($Sum -and (Get-Sha256 $Previous) -eq $Sum) { Set-StateValue "$($slot)_sha256" $Sum }
    $added = Get-StateValue 'path_windows'
    if ($added -and (Test-SameFile $added $Folder)) {
        Set-StateValue "$($slot)_path_windows" $added
        Remove-StateValue 'path_windows'
    }
}

# A kept copy that is installed over becomes the recorded install. Its PATH entry goes back to the
# key that an install uses, where that is free.
function Clear-KeptAt([string]$Target) {
    foreach ($slot in Get-KeptSlots) {
        if (-not (Test-SameFile (Get-StatePath "$($slot)_binary") $Target)) { continue }
        $added = Get-StateValue "$($slot)_path_windows"
        if ($added -and -not (Get-StateValue 'path_windows')) { Set-StateValue 'path_windows' $added }
        foreach ($key in @('binary', 'sha256', 'path_rc', 'path_line', 'path_rc_made', 'path_windows')) { Remove-StateValue "$($slot)_$key" }
    }
}

# Offers to remove a kept copy at the uninstall, with its PATH entry, and returns what stays. The
# default is yes only while it is still the file that was installed.
function Uninstall-Kept([string]$Slot) {
    $left = @()
    $bin = Get-StatePath "$($Slot)_binary"
    $sum = Get-StateValue "$($Slot)_sha256"
    if (Test-Path -LiteralPath $bin) {
        $default = [bool]($sum -and (Get-Sha256 $bin) -eq $sum)
        if (-not $default) { Say "The copy kept at $bin has changed since it was installed, or has no SHA-256 recorded, so it may be your own." }
        if (Ask "Remove the copy kept at $($bin)?" $default) {
            try {
                Remove-Item -Force -LiteralPath $bin -ErrorAction Stop
            } catch {
                Fail "could not remove $($bin); if Cadence is running, close it and run this again"
            }
            Say 'Removed it.'
        } else {
            $left += "Cadence at $bin"
        }
    } else {
        Say "There is no Cadence at $bin any more."
    }
    # install.sh writes a PATH line to a profile only outside Windows, so this key is not expected
    # here. If the record has one, only install.sh can remove the line, so it is only named.
    $rc = Get-StateValue "$($Slot)_path_rc"
    if ($rc) { $left += "the PATH line in $rc" }
    $added = Get-StateValue "$($Slot)_path_windows"
    if ($added) {
        if (Remove-FromPath $added) { Remove-StateValue "$($Slot)_path_windows" } else { $left += "$added on your PATH" }
    }
    if ($left.Count -eq 0) {
        Remove-StateValue "$($Slot)_binary"
        Remove-StateValue "$($Slot)_sha256"
    }
    return $left
}

# A folder other than the default is the user's own to manage, so the offer defaults to no there.
function Add-ToPath {
    $dest = Split-Path -Parent $script:Target
    if (@($env:Path -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -eq $dest.TrimEnd('\') }).Count -gt 0) {
        Say "$dest is already on your PATH."
        return
    }
    # The user PATH that a new terminal reads, which this terminal does not see.
    $entries = @(Get-UserPath)
    if (@($entries | Where-Object { [Environment]::ExpandEnvironmentVariables($_).TrimEnd('\') -eq $dest.TrimEnd('\') }).Count -gt 0) {
        Say "$dest is already on your user PATH, for each new terminal."
        return
    }
    if (-not (Ask "Add $dest to your PATH, so a terminal finds cadence?" (Test-SameFile $dest $DefaultPrefix))) { return }
    Set-UserPath ($entries + $dest)
    Set-StateValue 'path_windows' $dest
    # Each command is printed on a line of its own, so that it can be copied whole. A path with a
    # space or a quote in it runs only through &.
    Say 'Added. This window will not find cadence until you open a new one. To run it here now:'
    Say $(if ($script:Target -match "[ ']") { "& '" + $script:Target.Replace("'", "''") + "'" } else { $script:Target })
    Say "or put it on this window's PATH with:"
    Say ("`$env:Path = '" + $dest.Replace("'", "''") + ";' + `$env:Path")
    Say 'If a new Windows Terminal tab still does not find cadence, close all of its windows and start it again.'
}

# Returns how many tables a download left in the recorded folder. A finished download has all 290.
function Get-TablesHeld {
    $dir = Get-StatePath 'tables'
    if (-not $dir -or -not (Test-Path -LiteralPath $dir -PathType Container)) { return 0 }
    return @(Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -cmatch '^K[QRBNP]*vK[QRBNP]*\.rtb[wz]$' }).Count
}

# Whether a recorded download stopped part way, which leaves some tables, or half of one, in its
# folder. A folder that was emptied or removed since is not offered again.
function Test-TablesUnfinished {
    if (-not (Get-StateValue 'tables')) { return $false }
    $held = Get-TablesHeld
    if ($held -ge 290) { return $false }
    if ($held -gt 0) { return $true }
    $dir = Get-StatePath 'tables'
    return [bool]((Test-Path -LiteralPath $dir -PathType Container) -and @(Get-ChildItem -LiteralPath $dir -File -Filter '*.part').Count -gt 0)
}

function Get-Tables {
    Step 'Syzygy tablebases, if you want them'
    Say 'Cadence can read the 3-4-5 piece Syzygy tablebases, 290 files and about 1 GB, to play every'
    Say "ending of five pieces or fewer perfectly. They are downloaded from $TablesUrl."
    $default = $false
    if (Test-TablesUnfinished) {
        Say "An earlier download stopped with $(Get-TablesHeld) of the 290 tables in $(Get-StatePath 'tables')."
        $default = $true
    }
    if ($script:Tables) {
        Say 'Downloading them, as --tables asks.'
    } elseif (-not (Ask 'Download them now?' $default)) {
        Say 'Skipped.'
        return
    }
    $dir = Join-Path $DataDir 'syzygy\3-4-5'
    # Recorded before anything is fetched, so that a download which stops is offered again.
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Set-StateValue 'tables' $dir
    $sums = Join-Path $Work 'sha256'
    $listing = Invoke-Fetch "$TablesUrl/sha256" $sums
    if ($listing.Rc -eq 2) { Stop-Offline "the tables' published checksums" $listing.Trouble }
    if ($listing.Rc -ne 0) { Fail "could not download the tables' published checksums$($listing.Trouble)" $NotDownloaded }
    # Every name becomes a path below, so each must be a table's file name and each sum a SHA-256.
    $wanted = @(Get-Content -Path $sums | ForEach-Object {
        $parts = @("$_".Trim() -split '\s+')
        if ($parts.Count -ge 2) {
            $pieces = ($parts[1] -replace '\.rtb[wz]$', '') -replace 'v', ''
            if ($pieces.Length -le 5) { [pscustomobject]@{ Sum = $parts[0].ToLower(); File = $parts[1]; Fields = $parts.Count } }
        }
    })
    if ($wanted.Count -ne 290) { Fail "the published checksums list $($wanted.Count) tables of five pieces or fewer, not 290" $NotTheRelease }
    foreach ($table in $wanted) {
        if ($table.Fields -ne 2 -or $table.Sum -cnotmatch '^[0-9a-f]{64}$' -or $table.File -cnotmatch '^K[QRBNP]*vK[QRBNP]*\.rtb[wz]$') {
            Fail "the published checksums name '$($table.File)', which is not a table's file name, so nothing was downloaded" $NotTheRelease
        }
    }
    $checked = 0
    $fetched = 0
    $bytes = 0
    foreach ($table in $wanted) {
        $group = if ($table.File.EndsWith('.rtbw')) { '3-4-5-wdl' } else { '3-4-5-dtz' }
        $path = Join-Path $dir $table.File
        # A table that is already here and matches its checksum is kept.
        $have = (Test-Path -LiteralPath $path) -and ((Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLower() -eq $table.Sum)
        if (-not $have) {
            $fetched++
            $part = "$path.part"
            $download = Invoke-Fetch "$TablesUrl/$group/$($table.File)" $part
            if ($download.Rc -eq 2) { Stop-Offline $table.File $download.Trouble }
            if ($download.Rc -ne 0) { Fail "could not download $($table.File)$($download.Trouble)" $NotDownloaded }
            if ((Get-FileHash -Algorithm SHA256 -Path $part).Hash.ToLower() -ne $table.Sum) {
                Remove-Item -Force $part
                Fail "$($table.File) does not match its published checksum" $NotTheRelease
            }
            Move-Item -Force -Path $part -Destination $path
        }
        $checked++
        $bytes += (Get-Item -LiteralPath $path).Length
        if ($checked % 29 -eq 0) {
            Say ("  $checked of 290 downloaded and checked, {0} of {1} MB" -f [math]::Floor($bytes / 1MB), [math]::Floor($TablesBytes / 1MB))
        }
    }
    Say "All 290 tables are in $dir, each matching its published checksum: $fetched downloaded now, $(290 - $fetched) already there."
    Say 'To use them, set the engine option SyzygyPath in your chess program to this folder:'
    Say $dir
}

function Show-Done {
    Step 'Done'
    Say "Cadence is at $script:Target and calls itself $script:Id."
    if ($script:From -eq 'source') {
        Say "It was built here from source at the tag $($script:Version), so its bench is the check it passed."
    } elseif ($script:Attested -eq 'no') {
        Say 'Its build attestation was not verified, so its SHA-256 and its bench are the checks it passed.'
    }
    Say ''
    Say 'To play it in a chess program, add it as a UCI engine and choose that file:'
    Say '  Arena: Engines, Install New Engine, choose the file, then UCI when asked.'
    Say '  Cute Chess: Tools, Settings, Engines, the + button, the file as the command, UCI as the protocol.'
    Say '  Banksia: add an engine in its engine manager and choose the file.'
    if (Test-SameFile (Split-Path -Parent $script:Target) $DefaultPrefix) {
        Say 'AppData is hidden, so paste the path above into the GUI''s file dialog, or type %LOCALAPPDATA%\Cadence into its address bar.'
    }
    Say ''
    Say "Report bugs as GitHub issues: $IssuesUrl"
}

# The install record keeps the keys of whatever the user keeps. Once nothing is left it is deleted,
# with the folders that the install made, once they are empty.
function Uninstall-Cadence {
    Step 'Uninstalling Cadence'
    $kept = @()
    $bin = Get-StatePath 'binary'
    $recorded = [bool]$bin
    if (-not $bin) {
        $folder = if ($script:Prefix) { $script:Prefix } else { $DefaultPrefix }
        $bin = Join-Path $folder 'cadence.exe'
    }
    # A kept copy that stands where an install would be is offered further down, as the kept copy it
    # is.
    $keptThere = (-not $recorded) -and @(Get-KeptSlots | Where-Object { Test-SameFile (Get-StatePath "$($_)_binary") $bin }).Count -gt 0
    if ($keptThere) {
    } elseif (Test-Path $bin) {
        $remove = $false
        if ($recorded) {
            $remove = Ask "Remove $($bin)?" $true
        } else {
            # A file that this script has no record of may not be its own.
            Say "There is no install record, so $bin may not be one this installer put there: it is removed only if you answer yes here, and --yes alone keeps it."
            if (-not $script:Yes) { $remove = Ask "Remove $($bin)?" $false }
        }
        if ($remove) {
            try {
                Remove-Item -Force -Path $bin -ErrorAction Stop
            } catch {
                Fail "could not remove $($bin); if Cadence is running, close it and run this again"
            }
            Say 'Removed it.'
            Remove-Made (Split-Path -Parent $bin) (Get-StatePath 'made_bin')
            Remove-StateValue 'made_bin'
        } else {
            $kept += "Cadence at $bin"
        }
    } else {
        Say "There is no Cadence at $bin."
    }
    if ($kept.Count -eq 0) {
        foreach ($key in @('binary', 'version', 'sha256', 'build', 'from')) { Remove-StateValue $key }
    }
    $added = Get-StateValue 'path_windows'
    if ($added) {
        if (Remove-FromPath $added) { Remove-StateValue 'path_windows' } else { $kept += "$added on your PATH" }
    }
    foreach ($slot in Get-KeptSlots) { $kept += @(Uninstall-Kept $slot) }
    $tables = Get-StatePath 'tables'
    if ($tables -and (Test-Path -LiteralPath $tables)) {
        if (Ask "Remove the tablebases at $tables, about 1 GB?" $true) {
            Remove-Item -Recurse -Force -LiteralPath $tables -ErrorAction SilentlyContinue
            if (Test-Path -LiteralPath $tables) { Fail "could not remove $tables; if a chess program has them open, close it and run this again" }
            Say 'Removed them.'
            Remove-StateValue 'tables'
        } else {
            $kept += "the tablebases at $tables"
        }
    } else {
        Remove-StateValue 'tables'
    }
    # What this script installed to build Cadence is for the user to keep or remove, so it is only
    # named.
    foreach ($key in @('installed_compiler', 'installed_rust', 'installed_toolchain')) {
        $what = Get-StateValue $key
        if ($what) { Say "To build Cadence, this installer also installed $what." }
    }
    if ($kept.Count -gt 0) {
        if (Test-Path -LiteralPath $State) { Say "The install record at $State is kept for what stays: $($kept -join ', ')." }
    } else {
        # The folders that the first install made are removed once they are empty, after the record
        # that names them.
        $script:MadeData = Get-StatePath 'made_data'
        $script:MadeLog = Get-StatePath 'made_log'
        if (Test-Path -LiteralPath $State) { Remove-Item -Force -LiteralPath $State }
        $old = @(Get-ChildItem -Force -File -Path $AppDir -Filter 'install-*.log*' -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -ne $Log -and $_.FullName -ne "$Log.out" })
        foreach ($file in $old) { Remove-Item -Force -LiteralPath $file.FullName -ErrorAction SilentlyContinue }
        if ($old.Count -gt 0) { Say "Removed $($old.Count) log file(s) of earlier runs from $AppDir." }
        $script:CleanDirs = $true
    }
    Say 'Done.'
}

# --- The run -----------------------------------------------------------------------------------

$code = 0
try {
    Write-SystemReport
    Test-Urls
    if ($script:Mode -eq 'uninstall') {
        Uninstall-Cadence
    } else {
        Step "Cadence's installer"
        Say "This installs Cadence's release binary for this system once its checksum and bench match the"
        Say "release's, and stops if they do not. It builds from source with --source, or where the release"
        Say 'has no binary for this system. It asks before building, installing a compiler or Rust, replacing'
        Say 'an install, changing your PATH or downloading tablebases.'
        Say "Release files come from $AssetsUrl."
        Test-Version
        New-Item -ItemType Directory -Force -Path $Work | Out-Null
        Confirm-System
        if (-not $script:Source -or -not $script:Version) { Find-Release }
        Compare-Installed
        if ($script:UpToDate) {
            # When Cadence is up to date the run stops here, and still fetches only tables asked for
            # by name or a download that stopped.
            if ($script:Tables -or (Test-TablesUnfinished)) { Get-Tables }
        } else {
            if (-not $script:Source) { Test-Binary }
            if (-not $script:Built) {
                Request-Source
                Test-Git
                Resolve-Tag
                Get-Source
                Test-Commit
                Test-Linker
                Test-Rust
                Initialize-Toolchain
                Invoke-Build
                Test-Build
            }
            Install-Binary
            Add-ToPath
            Get-Tables
            Show-Done
        }
    }
} catch {
    if ("$_" -ne 'cadence-install-stopped') {
        Say "Error: $_"
        $script:Failed = $true
        $script:StopCode = 1
    }
    $code = $script:StopCode
} finally {
    if (Test-Path $Work) { Remove-Item -Recurse -Force -Path $Work -ErrorAction SilentlyContinue }
    if ($script:Failed) {
        Write-Host ''
        Write-Host "The log is at $Log."
        Write-Host "Attach this file to a GitHub issue: $IssuesUrl"
    } elseif ($script:KeepLog) {
        Write-Host "The log is at $Log."
    } else {
        Remove-Item -Force -Path $Log -ErrorAction SilentlyContinue
        # These can be removed only now, because the uninstall's own log was the last thing in them.
        if ($script:CleanDirs) {
            foreach ($dir in @((Join-Path $AppDir 'syzygy'), $AppDir)) {
                if ((Test-Path -LiteralPath $dir -PathType Container) -and @(Get-ChildItem -Force -LiteralPath $dir).Count -eq 0) {
                    Remove-Item -Force -LiteralPath $dir -ErrorAction SilentlyContinue
                    if (-not (Test-Path -LiteralPath $dir)) { Write-Host "Removed the empty folder $dir." }
                }
            }
            foreach ($top in @($script:MadeData, $script:MadeLog)) { Remove-Made (Split-Path -Parent $AppDir) $top }
        }
    }
}
exit $code
