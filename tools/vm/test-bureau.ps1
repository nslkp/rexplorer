# Met Rexplorer à la place du bureau de Windows pour une connexion, vérifie ce qui marche, puis remet Windows.
# Sans -Etape, prépare l'essai et ferme la session. La suite s'ouvre seule à la connexion suivante.
# Refuse de tourner ailleurs que dans une machine virtuelle.
param([ValidateSet('Preparer', 'Verifier', 'Retirer')][string]$Etape = 'Preparer')

$ErrorActionPreference = 'Stop'

$machine = Get-CimInstance Win32_ComputerSystem
$bios = Get-CimInstance Win32_BIOS
$signature = "$($machine.Manufacturer) $($machine.Model) $($bios.Manufacturer) $($bios.SerialNumber)"
if ($signature -notmatch 'VMware|VirtualBox|innotek|QEMU|Virtual Machine') {
    Write-Host "Ce PC n'est pas une machine virtuelle. Rien n'a été fait." -ForegroundColor Red
    exit 1
}

$folder = Join-Path $env:LOCALAPPDATA 'Rexplorer-essai'
$files = 'rexplorer-shell.exe', 'rexplorer-files.exe', 'rexplorer-settings.exe'
$exe = Join-Path $folder 'rexplorer-shell.exe'
$winlogon = 'HKCU:\Software\Microsoft\Windows NT\CurrentVersion\Winlogon'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$task = 'RexplorerEssai'
$saved = Join-Path $folder 'avant.txt'
$marker = Join-Path $folder 'demarrage.txt'
$logs = Join-Path $env:LOCALAPPDATA 'Rexplorer\logs'
$report = Join-Path ([Environment]::GetFolderPath('Desktop')) 'rapport-bureau.txt'
$script:failed = 0

function Write-Line($text) {
    Write-Host $text
    Add-Content $report $text -Encoding UTF8
}

function Test-Step($name, [scriptblock]$check) {
    try { $ok = [bool](& $check) } catch { $ok = $false; Write-Line "         $_" }
    if (-not $ok) { $script:failed++ }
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

function Get-Shell { (Get-ItemProperty $winlogon -ErrorAction SilentlyContinue).Shell }

# Rôle de chaque processus : session (gardien) ou interface.
function Get-Part($part) {
    Get-CimInstance Win32_Process -Filter "Name='rexplorer-shell.exe'" | Where-Object {
        $role = if ($_.CommandLine -match '--session') { 'session' } else { 'interface' }
        $role -eq $part
    }
}

function Restore-Shell {
    $previous = if (Test-Path $saved) { (Get-Content $saved -Raw -Encoding UTF8).Trim() }
    if ($previous) { Set-ItemProperty $winlogon Shell $previous }
    else { Remove-ItemProperty $winlogon Shell -ErrorAction SilentlyContinue }
    Remove-ItemProperty $run RexplorerEssai -ErrorAction SilentlyContinue
}

# Le bureau de Windows, avec sa barre des tâches bien visible.
function Test-Explorer { ([Win]::Desktop() -eq 'explorer') -and [Win]::HasTaskBar() }

function Remove-Everything {
    Restore-Shell
    # Le gardien d'abord, sinon il relancerait les autres. Ils s'arrêtent avec lui.
    Get-Part 'session' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep 1
    Get-Process rexplorer-shell -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force -ErrorAction SilentlyContinue
    # Remet la barre des tâches et les notifications de Windows si le gardien ne l'a pas fait.
    if (Test-Path $exe) { Start-Process $exe '--give-back' -Wait }
    if (-not (Wait-For { [Win]::Desktop() } 5)) { Start-Process "$env:SystemRoot\explorer.exe" }
}

Add-Type @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class Win {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string type, string title);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    static string Name(IntPtr window) {
        uint id;
        if (window == IntPtr.Zero || GetWindowThreadProcessId(window, out id) == 0) return "";
        try { return Process.GetProcessById((int)id).ProcessName; } catch { return ""; }
    }
    // Rexplorer a une fenêtre du même type, invisible, qui reçoit les icônes.
    public static bool HasTaskBar() {
        IntPtr window = IntPtr.Zero;
        while ((window = FindWindowEx(IntPtr.Zero, window, "Shell_TrayWnd", null)) != IntPtr.Zero)
            if (IsWindowVisible(window) && Name(window) == "explorer") return true;
        return false;
    }
    public static string Desktop() { return Name(GetShellWindow()); }
}
'@

if ($Etape -eq 'Retirer') {
    Remove-Everything
    exit
}

if ($Etape -eq 'Preparer') {
    Write-Host 'Prends d''abord un instantané de la VM.' -ForegroundColor Yellow
    if (-not (Ask 'C''est fait, et tes fichiers sont enregistrés')) { exit }
    # Copie locale : un dossier partagé peut manquer à la connexion.
    New-Item -ItemType Directory -Force $folder | Out-Null
    foreach ($file in $files + 'test-bureau.ps1', 'mesure.exe') { Copy-Item (Join-Path $PSScriptRoot $file) $folder -Force }
    # Un programme qui ne démarre pas laisserait un écran noir : on le vérifie avant de toucher à Windows.
    $process = Start-Process $exe '--version' -PassThru
    $null = $process.Handle
    if (-not $process.WaitForExit(15000) -or $process.ExitCode) {
        Write-Host 'Rexplorer ne démarre pas sur ce Windows. Rien n''a été changé.' -ForegroundColor Red
        exit 1
    }
    Remove-Item $marker -Force -ErrorAction SilentlyContinue
    # Un second lancement ne doit pas prendre notre propre valeur pour celle d'origine.
    $current = Get-Shell
    if ("$current" -notmatch 'rexplorer') { Set-Content $saved "$current" -Encoding UTF8 }

    # La suite ne dépend pas du bureau : si l'écran reste noir, elle remet Windows quand même.
    $script = Join-Path $folder 'test-bureau.ps1'
    $arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$script`" -Etape Verifier"
    $register = "`$u='$env:USERDOMAIN\$env:USERNAME';" +
        "Register-ScheduledTask -Force -TaskName '$task' -Action (New-ScheduledTaskAction -Execute powershell.exe -Argument '$arguments')" +
        " -Trigger (New-ScheduledTaskTrigger -AtLogOn -User `$u)" +
        " -Principal (New-ScheduledTaskPrincipal -UserId `$u -LogonType Interactive)" +
        " -Settings (New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries) -ErrorAction Stop | Out-Null"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($register))
    $process = Start-Process powershell -Verb RunAs -Wait -PassThru -ArgumentList "-NoProfile -EncodedCommand $encoded"
    if ($process.ExitCode -or -not (Get-ScheduledTask $task -ErrorAction SilentlyContinue)) {
        Write-Host 'La suite de l''essai n''a pas pu être programmée. Rien n''a été changé.' -ForegroundColor Red
        exit 1
    }

    New-Item $winlogon -Force:$false -ErrorAction SilentlyContinue | Out-Null
    if (-not (Test-Path $run)) { New-Item $run | Out-Null }
    Set-ItemProperty $run RexplorerEssai "cmd.exe /c echo ok> `"$marker`""
    Set-ItemProperty $winlogon Shell "`"$exe`" --session"
    Write-Host ''
    Write-Host 'La session va se fermer. Reconnecte-toi : la suite s''ouvre toute seule.' -ForegroundColor Yellow
    Write-Host 'Si l''écran reste noir, ne touche à rien pendant une minute : Windows revient seul.' -ForegroundColor Yellow
    Read-Host 'Appuie sur Entrée pour fermer la session'
    shutdown.exe /l
    exit
}

# Vérifier
Set-Content $report "Rapport du bureau Rexplorer - $(Get-Date -Format 'yyyy-MM-dd HH:mm')" -Encoding UTF8
$windows = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
Write-Line "Windows $($windows.DisplayVersion), build $($windows.CurrentBuild).$($windows.UBR)"
$start = Get-Date
$isRemoved = $false
try {
    # Une seule fois : la connexion d'après doit être normale, quoi qu'il arrive.
    Restore-Shell
    $isUp = Wait-For { ([Win]::Desktop() -eq 'explorer') -and (Get-Part 'interface') } 60
    Test-Step 'Rexplorer s''est ouvert, avec explorer.exe derrière' { $isUp }
    if (-not $isUp) { throw 'Le bureau ne s''est pas ouvert : retour à Windows.' }
    Start-Sleep 3
    $begin = Get-Date
    Test-Step 'La barre des tâches de Windows est cachée' { -not [Win]::HasTaskBar() }

    Test-Step 'Une application du Microsoft Store s''ouvre (Calculatrice)' {
        Start-Process 'calculator:'
        Wait-For { Get-Process CalculatorApp, Calculator -ErrorAction SilentlyContinue } 20
    }
    Test-Step 'Tu vois la Calculatrice, et ses boutons marchent' { Ask 'Vois-tu la Calculatrice, et marche-t-elle ?' }

    Test-Step 'Windows accepte une notification' {
        [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
        [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom, ContentType = WindowsRuntime] | Out-Null
        $xml = New-Object Windows.Data.Xml.Dom.XmlDocument
        $xml.LoadXml('<toast><visual><binding template="ToastGeneric"><text>Rexplorer</text><text>Notification de test</text></binding></visual></toast>')
        $app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
        [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show([Windows.UI.Notifications.ToastNotification]::new($xml))
        $true
    }
    Test-Step 'La notification de Rexplorer s''est affichée' { Ask 'As-tu vu « Notification de test » en verre, en haut à droite ?' }
    Test-Step 'Windows n''a pas affiché la sienne en double' { Ask 'Est-ce la seule, sans la bulle de Windows en bas à droite ?' }

    # Une icône près de l'heure, comme en mettent les applications.
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $icon = New-Object Windows.Forms.NotifyIcon
    $icon.Icon = [Drawing.SystemIcons]::Information
    $icon.Text = 'Essai Rexplorer'
    $icon.Visible = $true
    Start-Sleep 1
    Test-Step 'Les icônes des applications sont dans la barre' { Ask 'Vois-tu un « i » bleu dans la barre du haut, vers la droite ?' }
    $icon.Dispose()

    Write-Host ''
    Write-Host 'Essaie maintenant librement : barre, dock, cloche, Alt+Tab, clic droit, une fenêtre agrandie.' -ForegroundColor Yellow
    Write-Host 'Fais des captures de ce qui est moche ou bizarre.' -ForegroundColor Yellow
    Read-Host 'Appuie sur Entrée ici quand tu as fini'
    Test-Step 'Le fond d''écran est là' { Ask 'Vois-tu ton fond d''écran (et pas du noir) ?' }
    Test-Step 'Une fenêtre agrandie laisse la place à la barre et au dock' { Ask 'Une fenêtre agrandie s''arrête-t-elle sous la barre et au-dessus du dock ?' }
    Test-Step 'Le dock se cache au contact d''une fenêtre' { Ask 'Active « Masquer quand une fenêtre le touche » (Paramètres, onglet Rexplorer, « Bureau et menus ») puis agrandis une fenêtre : le dock se cache-t-il, et revient-il quand tu pousses la souris tout en bas ?' }
    Test-Step 'L''explorateur et les paramètres sont fluides' { Ask 'Ouvre l''explorateur et les paramètres de Rexplorer, déplace-les et fais défiler : est-ce fluide ?' }
    Test-Step 'Le dock suit une souris rapide' { Ask 'Passe la souris très vite d''un bout à l''autre du dock : les icônes suivent-elles sans saccades ?' }
    Test-Step 'La barre du haut est en verre' { Ask 'La barre du haut laisse-t-elle voir le fond d''écran, aussi claire que le dock ?' }
    Test-Step 'Le bureau est fluide' { Ask 'Le dock, les menus et la recherche sont-ils fluides ?' }
    Test-Step 'Le verre est partout dans Rexplorer' {
        $ok = Ask 'Barre, dock, menus, recherche, centre de contrôle, notifications, explorateur, paramètres : tout est-il en verre ?'
        if (-not $ok) { Write-Line ('         Pas en verre : ' + (Read-Host 'Qu''est-ce qui ne l''est pas ?')) }
        $ok
    }
    # Windows attend d'être au calme pour les lancer : contrôlé tard.
    Test-Step 'Les applications de démarrage sont lancées' {
        $ok = Wait-For { Test-Path $marker } 60
        if ($ok) { Write-Line ('         {0:N0} s après le début du test' -f ((Get-Item $marker).LastWriteTime - $begin).TotalSeconds) }
        $ok
    }
    Test-Step 'Rien ne clignote' {
        $ok = Ask 'La barre, le dock et les fenêtres sont-ils restés stables, sans flash ni clignotement ?'
        if (-not $ok) { Write-Line ('         Flash : ' + (Read-Host 'Qu''est-ce qui flashe, et à quel moment ?')) }
        $ok
    }
    Test-Step 'Pas de noir autour du dock et des menus' { Ask 'Fais un clic droit sur le bureau : le menu et le dock sont-ils sans rectangle noir autour ?' }
    Test-Step 'La touche Windows ouvre la recherche de Rexplorer' {
        $ok = Ask 'Appuie sur la touche Windows seule : la recherche de Rexplorer s''ouvre-t-elle, sans le menu Démarrer ?'
        if (-not $ok) { Write-Line ('         Vu : ' + (Read-Host 'Que se passe-t-il ? (rien, menu Démarrer de la VM ou de ton PC, recherche qui se referme...)')) }
        $ok
    }
    Test-Step 'La touche Windows referme la recherche' { Ask 'Rappuie sur la touche Windows : la recherche se ferme-t-elle, sans le menu Démarrer ?' }
    Test-Step 'Alt+Espace ouvre la recherche de Rexplorer' { Ask 'Appuie sur Alt+Espace : la recherche s''ouvre-t-elle ?' }
    Test-Step 'Les icônes du bureau sont toutes visibles' { Ask 'Les icônes du bureau sont-elles toutes entières, ni sous la barre ni sous le dock ?' }
    Test-Step 'Windows+E ouvre l''explorateur de Rexplorer' { Ask 'Appuie sur Windows+E : l''explorateur de Rexplorer s''ouvre-t-il ?' }
    Test-Step 'Le menu de la barre propose d''éteindre' { Ask 'Dans le menu tout à gauche de la barre, choisis « Arrêter ou redémarrer », puis annule : une fenêtre s''est-elle ouverte ?' }
    Test-Step 'La barre des tâches ne s''est jamais montrée' { Ask 'La barre des tâches de Windows est-elle restée cachée tout du long ?' }
    Write-Line ('         La VM a {0} cœurs, Rexplorer a pris {1:N0} s de calcul en {2:N0} s' -f [Environment]::ProcessorCount, (Get-Process rexplorer-shell | Measure-Object CPU -Sum).Sum, ((Get-Date) - $begin).TotalSeconds)
    # La colonne « Mémoire » du gestionnaire des tâches, sans ce que plusieurs programmes partagent.
    $memory = Get-CimInstance Win32_PerfRawData_PerfProc_Process | Group-Object { $_.Name -replace '#.*' } -AsHashTable -AsString
    foreach ($name in 'rexplorer-shell', 'explorer', 'StartMenuExperienceHost', 'SearchHost', 'ShellExperienceHost') {
        if ($memory[$name]) { Write-Line ('         {0} : {1:N0} Mo' -f $name, (($memory[$name] | Measure-Object WorkingSetPrivate -Sum).Sum / 1MB)) }
    }

    Write-Host 'Je provoque maintenant des plantages. L''écran va clignoter.' -ForegroundColor Yellow
    Test-Step 'La barre et le dock reviennent après un plantage' {
        $old = @(Get-Part 'interface')[0].ProcessId
        Stop-Process -Id $old -Force
        Wait-For { $new = @(Get-Part 'interface')[0]; $new -and $new.ProcessId -ne $old } 10
    }
    # Le gardien remet la valeur à zéro lui-même : on la repose pour le vérifier.
    Set-ItemProperty $winlogon Shell "`"$exe`" --session"
    Test-Step 'Après trois plantages, le bureau de Windows revient tout seul' {
        foreach ($index in 1..2) {
            Wait-For { Get-Part 'interface' } 10 | Out-Null
            Get-Part 'interface' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
            Start-Sleep 1
        }
        Wait-For { Test-Explorer } 40
    }
    Test-Step 'La prochaine connexion sera celle de Windows' { "$(Get-Shell)" -notmatch 'rexplorer' }
    Test-Step 'Rexplorer s''est arrêté' { -not (Get-Process rexplorer-shell -ErrorAction SilentlyContinue) }
    Test-Step 'Tu as retrouvé le bureau de Windows' { Ask 'Vois-tu la barre des tâches et le bureau de Windows ?' }
} catch {
    $script:failed++
    Write-Line "[ECHEC] Essai interrompu : $_"
} finally {
    Remove-Everything
    $isRemoved = Wait-For { Test-Explorer } 30
    Test-Step 'Windows est revenu comme avant' { $isRemoved -and "$(Get-Shell)" -notmatch 'rexplorer' }
    $crashes = Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Id = 1000; StartTime = $start.AddMinutes(-2) } -ErrorAction SilentlyContinue
    if ($crashes) {
        Write-Line 'Plantages notés par Windows :'
        $crashes | ForEach-Object { Write-Line "  $(($_.Message -split "`n")[0..3] -join ' ')" }
    }
    Write-Host 'Dernière mesure : la vitesse de dessin de la VM. Ne touche à rien, une minute au plus.' -ForegroundColor Yellow
    try {
        $times = Join-Path $folder 'mesure.txt'
        $process = Start-Process (Join-Path $folder 'mesure.exe') -PassThru -WindowStyle Hidden -RedirectStandardOutput $times
        if (-not $process.WaitForExit(90000)) { $process.Kill(); $process.WaitForExit() }
        Add-Content $report "`r`nVitesse de dessin :" -Encoding UTF8
        Get-Content $times -Encoding UTF8 | Add-Content $report -Encoding UTF8
    } catch { Write-Line "Vitesse de dessin non mesurée : $_" }

    if (Test-Path $logs) {
        $paces = @(Get-ChildItem $logs 'rexplorer-shell*' | ForEach-Object { Get-Content $_.FullName -Encoding UTF8 } |
            Where-Object { $_ -match 'Animation pace' } | Select-Object -Last 12)
        if ($paces) {
            Add-Content $report "`r`nAnimations (images par seconde, plus long arrêt en ms) :" -Encoding UTF8
            $paces | ForEach-Object { if ($_ -match 'per_second=([\d.]+).*longest_ms=([\d.]+)') { '  {0:n0} | {1:n0}' -f [double]$Matches[1], [double]$Matches[2] } } |
                Add-Content $report -Encoding UTF8
        }
    }
    Add-Content $report "`r`nJournal du bureau :" -Encoding UTF8
    if (Test-Path $logs) {
        Get-ChildItem $logs 'rexplorer-shell*' | Sort-Object LastWriteTime | Select-Object -Last 2 |
            ForEach-Object { Get-Content $_.FullName -Encoding UTF8 -Tail 4000 } |
            Where-Object { $_ -notmatch 'Animation pace' -and $_ -match '^\S+Z +(WARN|ERROR|INFO \S+ (rexplorer|iced_wgpu\S+ Selected))|^    (name|backend|device_type):' } | Select-Object -Last 80 | Add-Content $report -Encoding UTF8
    }
    if ($isRemoved) {
        # Supprimer la tâche demande les droits d'administrateur ; sinon elle resterait à chaque connexion.
        try {
            Start-Process powershell -Verb RunAs -Wait -ArgumentList "-NoProfile -Command Unregister-ScheduledTask -TaskName $task -Confirm:`$false"
        } catch { Write-Line "La tâche $task n'a pas été retirée : reviens à ton instantané." }
        foreach ($file in $files) { Remove-Item (Join-Path $folder $file) -Force -ErrorAction SilentlyContinue }
    }
}

Write-Host ''
if ($script:failed) { Write-Host "$($script:failed) étape(s) en échec." -ForegroundColor Red }
else { Write-Host 'Tout est bon.' -ForegroundColor Green }
Write-Host "Rapport : $report"
Read-Host 'Appuie sur Entrée pour fermer'
