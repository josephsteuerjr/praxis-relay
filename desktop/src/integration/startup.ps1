# Embedded in the desktop app. Inputs are passed as values, never script text.
param([string]$Folder, [string]$Exe, [string]$Action)
$ErrorActionPreference = 'Stop'
if (-not $Folder) { throw 'Startup folder unavailable' }
# A launcher may pass the extended-length spelling to CreateProcess. Shell
# shortcuts use normal drive/UNC syntax, even for the same running image.
if ($Exe.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase)) {
    $Exe = '\\' + $Exe.Substring(8)
} elseif ($Exe.StartsWith('\\?\')) {
    $Exe = $Exe.Substring(4)
}
$path = [IO.Path]::Combine($Folder, 'Praxis Relay.lnk')
$description = 'Praxis Relay (app.praxis.relay)'
$desktop = '^praxis-relay-desktop(-[0-9]+\.[0-9]+\.[0-9]+)?\.exe$'
if ([IO.Path]::GetFileName($Exe) -notmatch $desktop) { return 'unsupported' }
$shell = New-Object -ComObject WScript.Shell

function Read-Entry([string]$file) {
    try { $item = Get-Item -LiteralPath $file -Force }
    catch [System.Management.Automation.ItemNotFoundException] { return 'missing' }
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        return 'occupied'
    }
    $link = $shell.CreateShortcut($file)
    if ($link.Description -cne $description -or $link.Arguments -or
        [IO.Path]::GetFileName($link.TargetPath) -notmatch $desktop) { return 'occupied' }
    if ([string]::Equals($link.TargetPath, $Exe, [StringComparison]::OrdinalIgnoreCase)) {
        return 'current'
    }
    return 'other'
}

$before = Read-Entry $path
if ($Action -eq 'disable' -and $before -eq 'current') {
    [IO.File]::Delete($path)
} elseif (($Action -eq 'enable' -and $before -eq 'missing') -or
          ($Action -eq 'repair' -and $before -eq 'other')) {
    [void][IO.Directory]::CreateDirectory($Folder)
    $stage = [IO.Path]::Combine($Folder, ([guid]::NewGuid().ToString() + '.lnk'))
    try {
        $link = $shell.CreateShortcut($stage)
        $link.TargetPath = $Exe
        $link.WorkingDirectory = [IO.Path]::GetDirectoryName($Exe)
        $link.Description = $description
        $link.Save()
        if ((Read-Entry $stage) -ne 'current') { throw 'Invalid shortcut target' }
        if ($before -eq 'missing') {
            [IO.File]::Move($stage, $path)
        } else {
            if ((Read-Entry $path) -ne 'other') { throw 'Shortcut changed' }
            [IO.File]::Replace($stage, $path, [System.Management.Automation.Language.NullString]::Value)
        }
    } finally {
        [IO.File]::Delete($stage)
    }
}
Read-Entry $path
