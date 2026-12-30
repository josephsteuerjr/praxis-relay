# Embedded verbatim in both Windows binaries. Paths travel as data, not shell text.
$ErrorActionPreference = 'Stop'
$p = $env:RELAY_SWITCH | ConvertFrom-Json
$env:RELAY_SWITCH = $null
$dir = $p.dir
$stage = $p.stage
$gui = $p.mode -ne 'cli'
$ack = [IO.Path]::Combine($stage, 'accepted')
$recovery = [IO.Path]::Combine($stage, 'recovery')
$marker = [IO.Path]::Combine($dir, '.relay-ready-' + [guid]::NewGuid().ToString())
$old = [IO.Path]::Combine($dir, $p.exe)
$update = $run = $window = $null
$added = @()
$docs = @()
$links = @()
$targets = @{}
$reopen = $false
$clean = $false

function Check-Path($path) {
    if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) {
        throw "Недопустимая ссылка: $path"
    }
}
function Exclusive($name) {
    # FileShare.None rejects any open lease, including Rust shared byte locks,
    # and prevents new leases until the stream is disposed.
    $path = [IO.Path]::Combine($dir, $name)
    if ([IO.File]::Exists($path)) { Check-Path $path }
    [IO.File]::Open($path, 'OpenOrCreate', 'ReadWrite', 'None')
}
function Verify($path, $expected) {
    Check-Path $path
    $stream = [IO.File]::OpenRead($path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        if ([Convert]::ToBase64String($sha.ComputeHash($stream)) -cne $expected) {
            throw "Не совпадает SHA-256: $path"
        }
    } finally { $stream.Dispose(); $sha.Dispose() }
}
function Launch($path, $arguments, $result, $ready) {
    $info = [Diagnostics.ProcessStartInfo]::new($path, $arguments)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.WorkingDirectory = [Environment]::CurrentDirectory
    if ($result) { $info.EnvironmentVariables['RELAY_UPDATE_RESULT'] = $result }
    if ($ready) { $info.EnvironmentVariables['RELAY_UPDATE_READY'] = $ready }
    if (!$result) { $info.EnvironmentVariables.Remove('PRAXIS_VOICE_KEY') }
    [Diagnostics.Process]::Start($info)
}
function Redirect-Links {
    $shell = New-Object -ComObject WScript.Shell
    $folders = @([Environment]::GetFolderPath('Startup'), [Environment]::GetFolderPath('DesktopDirectory'),
        [Environment]::GetFolderPath('Programs'), $dir)
    foreach ($folder in $folders) {
        if (![IO.Directory]::Exists($folder)) { continue }
        foreach ($file in [IO.Directory]::GetFiles($folder, '*.lnk')) {
            if ([IO.File]::GetAttributes($file) -band [IO.FileAttributes]::ReparsePoint) { continue }
            $link = $shell.CreateShortcut($file)
            $target = $link.TargetPath
            if ($target -and $targets.ContainsKey($target)) {
                $script:links += @{ link = $link; old = $target }
                $link.TargetPath = $targets[$target]
                $link.Save()
                if ($shell.CreateShortcut($file).TargetPath -ne $targets[$target]) {
                    throw "Не удалось обновить ярлык: $file"
                }
            }
        }
    }
}
function Cleanup {
    # Do not recurse into a directory another process may have changed.
    Check-Path $stage
    foreach ($file in [IO.Directory]::GetFiles($stage)) { [IO.File]::Delete($file) }
    [IO.Directory]::Delete($stage)
}

try {
    $parent = [Diagnostics.Process]::GetProcessById($p.parent)
    $null = $parent.Handle # bind this particular process before acknowledging it
    Check-Path $stage
    $update = Exclusive $p.update
    $passport = [IO.Path]::Combine($dir, 'BUILD-PASSPORT.json')
    if ([IO.File]::Exists($passport)) {
        Check-Path $passport
        $installed = [IO.File]::ReadAllText($passport) | ConvertFrom-Json
        if ([version]$installed.version -gt [version]$p.version) { throw 'Уже установлена более новая версия' }
    }
    if ($gui) {
        [IO.File]::WriteAllText($ack, 'ready')
        $clean = $true
        if (!$parent.WaitForExit(60000)) { throw 'Программа не завершилась' }
        $reopen = $true
    }
    $run = Exclusive $p.run
    foreach ($item in $p.files) {
        $source = [IO.Path]::Combine($stage, $item.src)
        $dest = [IO.Path]::Combine($dir, $item.dest)
        Verify $source $item.hash
        if ([IO.File]::Exists($dest)) { Check-Path $dest }
        if (!$item.old) { continue }
        $previous = [IO.Path]::Combine($dir, $item.old)
        Check-Path $previous
        $targets[$previous] = $dest
        if (![IO.File]::Exists($dest)) {
            [IO.File]::Move($source, $dest)
            $added += $dest
        }
        # A previous interrupted switch may already have moved one or both.
        Verify $dest $item.hash
        $probe = Launch $dest "--update-probe $($p.version)" $null $null
        if (!$probe.WaitForExit(30000)) { $probe.Kill(); $probe.WaitForExit(); throw "Таймаут проверки $dest" }
        if ($probe.ExitCode -ne 0) { throw "Проверка запуска не прошла: $dest" }
    }
    foreach ($item in $p.files) {
        if ($item.old) { continue }
        $source = [IO.Path]::Combine($stage, $item.src)
        $dest = [IO.Path]::Combine($dir, $item.dest)
        $backup = [IO.Path]::Combine($stage, $item.src + '.old')
        if ([IO.File]::Exists($dest)) { [IO.File]::Replace($source, $dest, $backup) }
        else { [IO.File]::Move($source, $dest) }
        $docs += @{ path = $dest; backup = $backup }
    }
    Redirect-Links
    if ($gui) {
        $run.Dispose(); $run = $null
        $token = [IO.Path]::GetFileName($marker).Substring('.relay-ready-'.Length)
        $window = Launch $targets[$old] $p.mode "Установлена версия $($p.version)." $token
        $timer = [Diagnostics.Stopwatch]::StartNew()
        while ($true) {
            if ($window.HasExited) { throw 'Новое окно закрылось при запуске' }
            if ([IO.File]::Exists($marker) -and [IO.File]::ReadAllText($marker) -ceq $p.version) { break }
            if ($timer.Elapsed.TotalSeconds -ge 45) { throw 'Окно не подтвердило запуск' }
            Start-Sleep -Milliseconds 150
        }
    } else {
        [IO.File]::WriteAllText($ack, 'installed')
        $clean = $true
    }
} catch {
    $reason = $_.Exception.Message
    try {
        if ($window -and !$window.HasExited) { $window.Kill(); $window.WaitForExit() }
        if (!$run -and ($links.Count + $docs.Count + $added.Count)) { $run = Exclusive $p.run }
        foreach ($entry in $links) { $entry.link.TargetPath = $entry.old; $entry.link.Save() }
        foreach ($doc in $docs) {
            if ([IO.File]::Exists($doc.backup)) { [IO.File]::Replace($doc.backup, $doc.path, $doc.backup + '.failed') }
            else { [IO.File]::Delete($doc.path) }
        }
        foreach ($file in $added) { [IO.File]::Delete($file) }
    } catch {
        $clean = $false
        $reason += ". Ошибка отката: $($_.Exception.Message). Резерв: $stage"
        [IO.File]::WriteAllText($recovery, '1')
    }
    if ($run) { $run.Dispose() }
    if ($update) { $update.Dispose() }
    if ($reopen) {
        $null = Launch $old $p.mode "Обновление не установлено. $reason" $null
    } else { [IO.File]::WriteAllText([IO.Path]::Combine($stage, 'error'), $reason) }
    if ($clean) { Cleanup }
    exit 1
} finally {
    if ([IO.File]::Exists($marker)) { [IO.File]::Delete($marker) }
}

# Commit point: keep a successful new version even if Windows still locks
# an old file. The CLI must first return its result and release its image.
if (!$gui) { $null = $parent.WaitForExit(60000) }
foreach ($path in @($targets.Keys) + [IO.Path]::Combine($dir, '.praxis-relay-update.cache')) {
    if ([IO.File]::Exists($path)) {
        try { Check-Path $path; [IO.File]::Delete($path) }
        catch { Write-Warning $_.Exception.Message }
    }
}
if ($run) { $run.Dispose() }
$update.Dispose()
Cleanup
