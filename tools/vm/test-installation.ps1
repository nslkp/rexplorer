# Installe tout Rexplorer avec le vrai installeur, vérifie, provoque des plantages, puis remet Windows avec --restore.
# L'essai prend deux redémarrages. La suite s'ouvre seule après chacun.
# Refuse de tourner ailleurs que dans une machine virtuelle.
param([ValidateSet('Installer', 'Verifier', 'Controler')][string]$Etape = 'Installer')

$ErrorActionPreference = 'Stop'

$machine = Get-CimInstance Win32_ComputerSystem
$bios = Get-CimInstance Win32_BIOS
$signature = "$($machine.Manufacturer) $($machine.Model) $($bios.Manufacturer) $($bios.SerialNumber)"
if ($signature -notmatch 'VMware|VirtualBox|innotek|QEMU|Virtual Machine') {
    Write-Host "Ce PC n'est pas une machine virtuelle. Rien n'a été fait." -ForegroundColor Red
    exit 1
}

$folder = Join-Path $env:LOCALAPPDATA 'Rexplorer-installation'
$identity = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $identity.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    # Copie locale : un dossier partagé n'est pas visible depuis la session administrateur.
    New-Item -ItemType Directory -Force $folder | Out-Null
    Copy-Item (Join-Path $PSScriptRoot '*') $folder -Recurse -Force
    Start-Process powershell -Verb RunAs -Wait -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$folder\test-installation.ps1`""
    exit
}

$service = 'rexplorer-svc'
$bin = Join-Path $env:ProgramFiles 'Rexplorer'
$svc = Join-Path $bin 'rexplorer-svc.exe'
$setup = Join-Path $bin 'rexplorer-setup.exe'
$files = 'rexplorer-setup.exe', 'rexplorer-shell.exe', 'rexplorer-files.exe', 'rexplorer-settings.exe', 'rexplorer-svc.exe', 'rexplorer_dwm.dll', 'rexplorer_logon.dll'
$state = 'HKLM:\SOFTWARE\Rexplorer\Service'
$winlogon = 'HKCU:\Software\Microsoft\Windows NT\CurrentVersion\Winlogon'
$task = 'RexplorerInstallation'
$backup = Join-Path $env:LOCALAPPDATA 'Rexplorer\backups\system-backup.json'
$saved = Join-Path $folder 'avant.json'
$hashes = Join-Path $folder 'windows.json'
$serviceLog = "$env:SystemRoot\System32\config\systemprofile\AppData\Local\Rexplorer\logs\rexplorer-svc.log"
$setupLog = Join-Path $env:LOCALAPPDATA 'Rexplorer\logs\rexplorer-setup.log'
$report = Join-Path ([Environment]::GetFolderPath('Desktop')) 'rapport-installation.txt'

function Write-Line($text) {
    Write-Host $text
    Add-Content $report $text -Encoding UTF8
}

# Les échecs sont comptés dans le rapport, qui survit aux redémarrages.
function Test-Step($name, [scriptblock]$check) {
    try { $ok = [bool](& $check) } catch { $ok = $false; Write-Line "         $_" }
    Write-Line ('[{0}] {1}' -f $(if ($ok) { ' OK  ' } else { 'ECHEC' }), $name)
}

function Ask($question) {
    do { $answer = Read-Host "$question (o/n)" } until ($answer -match '^[on]$')
    $answer -eq 'o'
}

function Wait-For([scriptblock]$check, $seconds) {
    $limit = (Get-Date).AddSeconds($seconds)
    do {
        if (& $check) { return $true }
        Start-Sleep -Milliseconds 500
    } while ((Get-Date) -lt $limit)
    $false
}

# Passe par cmd : PowerShell traiterait un message d'erreur comme un arrêt du script.
function Get-Status { (cmd /c "`"$svc`" status 2>&1") -join "`n" }

function Write-Status { (Get-Status) -split "`n" | ForEach-Object { Write-Line "         $_" } }

function Wait-Status($pattern, $seconds) {
    if (Wait-For { (Get-Status) -match $pattern } $seconds) { return $true }
    Write-Status
    $false
}

function Enable-Dwm { & $svc enable dwm | Out-Null; Wait-Status '(?m)^dwm enabled: true processes: \[\d' 120 }

function Get-DwmIds { (Get-Process dwm | Sort-Object Id | ForEach-Object Id) -join ',' }

function Test-DwmDll { [bool]((tasklist /m rexplorer_dwm.dll) -match 'dwm\.exe') }

function Read-State($name) { (Get-ItemProperty $state).$name }

function Get-SystemHashes {
    $result = [ordered]@{}
    foreach ($name in 'dwm.exe', 'LogonUI.exe', 'Taskmgr.exe') { $result[$name] = (Get-FileHash "$env:SystemRoot\System32\$name").Hash }
    $result['explorer.exe'] = (Get-FileHash "$env:SystemRoot\explorer.exe").Hash
    $result
}

# Compare une valeur du registre à celle que l'installeur a notée avant de toucher à Windows.
function Test-Entry($entry) {
    $root = if ($entry.hive -eq 'HKLM') { [Microsoft.Win32.RegistryHive]::LocalMachine } else { [Microsoft.Win32.RegistryHive]::CurrentUser }
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($root, [Microsoft.Win32.RegistryView]::Registry64)
    $key = $base.OpenSubKey($entry.subkey)
    $now = if ($key) { $key.GetValue($entry.value_name, $null, 'DoNotExpandEnvironmentNames') }
    if ($null -eq $entry.previous_value) { return $null -eq $now }
    if ($null -eq $now) { return $false }
    # Le registre rend les nombres signés.
    if ($entry.previous_value.type -eq 'dword') { return [BitConverter]::ToUInt32([BitConverter]::GetBytes([int]$now), 0) -eq $entry.previous_value.data }
    "$now" -eq "$($entry.previous_value.data)"
}

function Register-Next($step) {
    $script = Join-Path $folder 'test-installation.ps1'
    $user = "$env:USERDOMAIN\$env:USERNAME"
    # Ne dépend pas du bureau : si l'écran reste noir, la fenêtre de l'essai s'ouvre quand même.
    Register-ScheduledTask -Force -TaskName $task `
        -Action (New-ScheduledTaskAction -Execute powershell.exe -Argument "-NoProfile -ExecutionPolicy Bypass -File `"$script`" -Etape $step") `
        -Trigger (New-ScheduledTaskTrigger -AtLogOn -User $user) `
        -Principal (New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest) `
        -Settings (New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries) | Out-Null
}

function Restart-Vm {
    Write-Host 'La VM va redémarrer. Reconnecte-toi : la suite s''ouvre toute seule.' -ForegroundColor Yellow
    Read-Host 'Appuie sur Entrée pour redémarrer'
    shutdown.exe /r /f /t 0
    exit
}

function Write-Journals {
    foreach ($log in $serviceLog, $setupLog) {
        Write-Line ''
        Write-Line "Journal $(Split-Path $log -Leaf) :"
        if (Test-Path $log) {
            Get-Content $log -Encoding UTF8 | Where-Object { $_ -match '^\S+Z +(WARN|ERROR|INFO \S+ rexplorer)' } | Select-Object -Last 60 | Add-Content $report -Encoding UTF8
        }
    }
}

function Complete-Test {
    Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue
    Write-Journals
    $failed = @(Select-String -Path $report -Pattern '^\[ECHEC\]').Count
    Write-Host ''
    if ($failed) { Write-Host "$failed étape(s) en échec." -ForegroundColor Red } else { Write-Host 'Tout est bon.' -ForegroundColor Green }
    Write-Host "Rapport : $report"
    Read-Host 'Appuie sur Entrée pour fermer'
    exit
}

Add-Type @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class Win {
    [DllImport("user32.dll")] static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string type, string title);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint rights, bool inherit, int process);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool TerminateProcess(IntPtr process, uint code);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
    static string Name(IntPtr window) {
        uint id;
        if (window == IntPtr.Zero || GetWindowThreadProcessId(window, out id) == 0) return "";
        try { return Process.GetProcessById((int)id).ProcessName; } catch { return ""; }
    }
    public static string Desktop() { return Name(GetShellWindow()); }
    public static bool HasTaskBar() {
        IntPtr window = IntPtr.Zero;
        while ((window = FindWindowEx(IntPtr.Zero, window, "Shell_TrayWnd", null)) != IntPtr.Zero)
            if (IsWindowVisible(window) && Name(window) == "explorer") return true;
        return false;
    }
    // Finit un programme avec le code d'un vrai plantage.
    public static bool Crash(int id) {
        Process.EnterDebugMode();
        IntPtr process = OpenProcess(1, false, id);
        if (process == IntPtr.Zero) return false;
        try { return TerminateProcess(process, 0xC0000005); } finally { CloseHandle(process); }
    }
}
'@

if ($Etape -eq 'Installer') {
    Write-Host 'Prends d''abord un instantané de la VM. C''est ton retour si quelque chose tourne mal.' -ForegroundColor Yellow
    if (-not (Ask 'C''est fait, et tes fichiers sont enregistrés')) { exit }
    if ((Test-Path $bin) -or (Get-Service $service -ErrorAction SilentlyContinue) -or (Test-Path $backup)) {
        Write-Host 'Il reste un ancien essai de Rexplorer dans cette VM. Reviens à un instantané propre, puis relance.' -ForegroundColor Red
        Read-Host 'Appuie sur Entrée pour fermer'
        exit 1
    }
    Set-Content $report "Rapport d'installation Rexplorer - $(Get-Date -Format 'yyyy-MM-dd HH:mm')" -Encoding UTF8
    $windows = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    Write-Line "Windows $($windows.DisplayVersion), build $($windows.CurrentBuild).$($windows.UBR)"
    Get-SystemHashes | ConvertTo-Json | Set-Content $hashes -Encoding UTF8
    $before = Get-DwmIds

    Write-Host ''
    Write-Host 'L''installeur s''ouvre. Laisse tout coché, sauf « Point de restauration » s''il est refusé.' -ForegroundColor Yellow
    Write-Host 'À la fin, choisis « Plus tard » : le test redémarrera lui-même.' -ForegroundColor Yellow
    Start-Process (Join-Path $folder 'rexplorer-setup.exe') -Wait

    Test-Step 'L''installeur est allé au bout' { Ask 'L''installeur a-t-il affiché « Rexplorer est installé » ?' }
    if (-not (Test-Path $backup)) {
        Write-Line '[ECHEC] Rien n''a été installé : essai arrêté.'
        Complete-Test
    }
    Copy-Item $backup $saved -Force
    Test-Step 'Les programmes sont copiés' {
        $missing = $files | Where-Object { -not (Test-Path (Join-Path $bin $_)) }
        if ($missing) { Write-Line "         Manque : $($missing -join ', ')" }
        -not $missing
    }
    Test-Step 'Le service tourne et démarrera avec Windows' {
        $found = Get-Service $service
        ($found.Status -eq 'Running') -and ($found.StartType -eq 'Automatic')
    }
    Test-Step 'Fenêtres et écrans de connexion sont activés' { ([regex]::Matches((Get-Status), 'enabled: true')).Count -eq 3 }
    Write-Host 'Recherche des fonctions de ce Windows chez Microsoft (Internet nécessaire)...' -ForegroundColor Yellow
    Test-Step 'Les fenêtres ont changé d''aspect' { Wait-Status '(?m)^dwm enabled: true processes: \[\d' 120 }
    Test-Step 'dwm.exe n''a pas redémarré' { (Get-DwmIds) -eq $before }
    Test-Step 'Rexplorer sera le bureau à la prochaine connexion' { "$((Get-ItemProperty $winlogon).Shell)" -match 'rexplorer-shell\.exe" --session' }
    Register-Next 'Verifier'
    Restart-Vm
}

if ($Etape -eq 'Verifier') {
    Write-Line ''
    Write-Line 'Après le premier redémarrage :'
    $start = Get-Date
    try {
        Test-Step 'Rexplorer s''est ouvert, avec explorer.exe derrière' { Wait-For { ([Win]::Desktop() -eq 'explorer') -and (Get-Process rexplorer-shell -ErrorAction SilentlyContinue) } 60 }
        Test-Step 'L''écran de bienvenue s''est ouvert' { Ask 'As-tu vu l''écran de bienvenue de Rexplorer ?' }
        Test-Step 'Le service a démarré avec Windows' { Wait-For { (Get-Service $service).Status -eq 'Running' } 30 }
        Test-Step 'Les fenêtres ont leur nouvel aspect' { Wait-Status '(?m)^dwm enabled: true processes: \[\d' 120 }
        Test-Step 'L''écran de connexion avait son nouvel aspect' { Ask 'En te connectant à l''instant, l''écran était-il celui de Rexplorer, et utilisable ?' }
        Write-Host 'Verrouille maintenant la VM (menu tout à gauche de la barre, « Verrouiller »), puis reconnecte-toi.' -ForegroundColor Yellow
        Read-Host 'Appuie sur Entrée ici une fois reconnecté'
        Test-Step 'L''écran de verrouillage avait son nouvel aspect' { Ask 'L''écran avec l''horloge et celui du mot de passe étaient-ils ceux de Rexplorer ?' }
        Test-Step 'Le service n''a rien bloqué' {
            $status = Get-Status
            $ok = ([regex]::Matches($status, 'enabled: true.*blocked: None')).Count -eq 3
            if (-not $ok) { Write-Status }
            $ok
        }

        Write-Host ''
        Write-Host 'Je provoque maintenant des problèmes. Ne touche à rien ; l''écran peut devenir noir quelques secondes.' -ForegroundColor Yellow

        # Une version de Windows dont les fonctions ne sont pas là où on les attend.
        $before = Get-DwmIds
        $symbols = Read-State 'dwm-symbols'
        Test-Step 'Fonction introuvable : les fenêtres sont rendues à Windows, sans plantage' {
            Stop-Service $service -Force
            $wrong = $symbols | ConvertFrom-Json
            $wrong.offsets[0] = 1
            Set-ItemProperty $state 'dwm-symbols' ($wrong | ConvertTo-Json -Compress)
            Start-Service $service
            (Wait-Status '(?m)^dwm .*blocked: Some\(UnsupportedWindows\)' 30) -and -not (Test-DwmDll) -and ((Get-DwmIds) -eq $before)
        }
        Stop-Service $service -Force
        Set-ItemProperty $state 'dwm-symbols' $symbols
        Start-Service $service
        Test-Step 'Les fenêtres peuvent être réactivées ensuite' { Enable-Dwm }

        # Un essai que le PC n'a jamais pu finir, comme après un écran bleu.
        Test-Step 'Essai interrompu : il n''est pas retenté au démarrage suivant' {
            $trial = Read-State 'dwm'
            if (-not ($trial | ConvertFrom-Json).trial) { throw 'Aucun essai en cours : contrôle impossible.' }
            Stop-Service $service -Force
            Set-ItemProperty $state 'dwm' $trial
            Start-Service $service
            (Wait-Status '(?m)^dwm .*blocked: Some\(Interrupted\)' 30) -and -not (Test-DwmDll)
        }
        Test-Step 'Les fenêtres peuvent être réactivées après l''essai interrompu' { Enable-Dwm }

        Test-Step 'Plantage de dwm.exe : il repart sans Rexplorer' {
            $id = [int](Get-DwmIds).Split(',')[0]
            if (-not [Win]::Crash($id)) { throw 'dwm.exe n''a pas pu être arrêté.' }
            (Wait-Status '(?m)^dwm .*blocked: Some\(Crashed\)' 30) -and (Wait-For { Get-Process dwm -ErrorAction SilentlyContinue } 15) -and -not (Test-DwmDll)
        }
        Start-Sleep 5
        Test-Step 'Le bureau est resté utilisable' { Ask 'Vois-tu toujours la barre, le dock et tes fenêtres, avec l''aspect normal de Windows ?' }
        Test-Step 'Les fenêtres peuvent être réactivées après le plantage' { Enable-Dwm }
    } catch {
        Write-Line "[ECHEC] Essai interrompu : $_"
    }

    Write-Line ''
    Write-Line 'Retour à Windows (--restore) :'
    Test-Step 'L''annulation s''est terminée sans erreur' {
        $process = Start-Process $setup '--restore' -PassThru -NoNewWindow
        $null = $process.Handle
        if (-not $process.WaitForExit(120000)) { throw 'Toujours en cours après deux minutes.' }
        Write-Line "         Code $($process.ExitCode)"
        $process.ExitCode -eq 0
    }
    Test-Step 'Le service est désinscrit' { Wait-For { -not (Get-Service $service -ErrorAction SilentlyContinue) } 15 }
    Test-Step 'Les fenêtres sont rendues à Windows' { -not (Test-DwmDll) }
    # Celui de l'essai provoqué n'en fait pas partie : il ne laisse aucune trace dans ce journal.
    Test-Step 'Aucun plantage imprévu' {
        $crashes = Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Id = 1000; StartTime = $start } -ErrorAction SilentlyContinue |
            Where-Object { $_.Message -match 'dwm\.exe|LogonUI\.exe|LockApp\.exe|rexplorer|explorer\.exe' }
        $crashes | ForEach-Object { Write-Line "         $($_.Message.Split("`n")[0])" }
        -not $crashes
    }
    Register-Next 'Controler'
    Restart-Vm
}

Write-Line ''
Write-Line 'Après le second redémarrage :'
Test-Step 'Le bureau de Windows est revenu' { Wait-For { ([Win]::Desktop() -eq 'explorer') -and [Win]::HasTaskBar() } 60 }
Test-Step 'Rien de Rexplorer ne tourne' { -not (Get-Process 'rexplorer*' -ErrorAction SilentlyContinue) -and -not (Get-Service $service -ErrorAction SilentlyContinue) }
Test-Step 'Ses programmes ont disparu' {
    $left = if (Test-Path $bin) { Get-ChildItem $bin | ForEach-Object Name }
    if ($left) { Write-Line "         Reste : $($left -join ', ')" }
    -not $left
}
Test-Step 'Aucune DLL dans dwm.exe' { -not (Test-DwmDll) }
Test-Step 'Tous les réglages notés avant l''installation sont revenus' {
    $changed = (Get-Content $saved -Raw -Encoding UTF8 | ConvertFrom-Json).entries | Where-Object { -not (Test-Entry $_) }
    $changed | ForEach-Object { Write-Line "         Différent : $($_.hive)\$($_.subkey)\$($_.value_name)" }
    -not $changed
}
Test-Step 'Les programmes de Windows sont intacts' {
    $old = Get-Content $hashes -Raw -Encoding UTF8 | ConvertFrom-Json
    $new = Get-SystemHashes
    -not ($new.Keys | Where-Object { $old.$_ -ne $new[$_] })
}
Test-Step 'L''écran de connexion est celui de Windows' { Ask 'En te connectant, l''écran était-il celui de Windows ?' }
Test-Step 'Tout est revenu à l''œil' { Ask 'Barre des tâches, fenêtres, menu du clic droit : tout est-il comme avant ?' }
Complete-Test
