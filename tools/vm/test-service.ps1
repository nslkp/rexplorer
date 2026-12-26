# Installe la refonte des fenêtres, laisse le temps de la regarder, puis retire tout.
# Avec -Connexion, fait la même chose pour les écrans de verrouillage et de connexion à la place des fenêtres.
# Refuse de tourner ailleurs que dans une machine virtuelle.
param([switch]$Connexion)

$ErrorActionPreference = 'Stop'

$machine = Get-CimInstance Win32_ComputerSystem
$bios = Get-CimInstance Win32_BIOS
$signature = "$($machine.Manufacturer) $($machine.Model) $($bios.Manufacturer) $($bios.SerialNumber)"
if ($signature -notmatch 'VMware|VirtualBox|innotek|QEMU|Virtual Machine') {
    Write-Host "Ce PC n'est pas une machine virtuelle. Rien n'a été fait." -ForegroundColor Red
    exit 1
}

$identity = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $identity.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    # Copie locale : un dossier partagé n'est pas visible depuis la session administrateur.
    $local = Join-Path $env:TEMP 'rexplorer-vm'
    if ($PSScriptRoot -ne $local) {
        New-Item -ItemType Directory -Force $local | Out-Null
        Copy-Item (Join-Path $PSScriptRoot '*') $local -Recurse -Force
    }
    $arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$local\test-service.ps1`""
    if ($Connexion) { $arguments += ' -Connexion' }
    Start-Process powershell -Verb RunAs -Wait -ArgumentList $arguments
    exit
}

$service = 'rexplorer-svc'
$files = 'rexplorer-svc.exe', 'rexplorer_dwm.dll', 'rexplorer_logon.dll'
$bin = Join-Path $env:ProgramFiles 'Rexplorer'
$exe = Join-Path $bin 'rexplorer-svc.exe'
$key = 'HKLM:\SOFTWARE\Rexplorer'
# Sa présence demande à la DLL d'y écrire le type et le nom des éléments de la page, jamais leur contenu.
$page = Join-Path $bin 'logon-page.txt'
$lock = Join-Path $bin 'lock-page.txt'
$log = "$env:SystemRoot\System32\config\systemprofile\AppData\Local\Rexplorer\logs\rexplorer-svc.log"
$report = Join-Path ([Environment]::GetFolderPath('Desktop')) 'rapport-rexplorer.txt'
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

function Get-Status {
    # Passe par cmd : PowerShell traiterait un message d'erreur comme un arrêt du script.
    $lines = cmd /c "`"$exe`" status 2>&1"
    $lines | ForEach-Object { Write-Line "         $_" }
    $lines -join "`n"
}

function Get-DwmIds { (Get-Process dwm | Sort-Object Id | ForEach-Object Id) -join ',' }

function Remove-Everything {
    if (Get-Service $service -ErrorAction SilentlyContinue) {
        Stop-Service $service -Force -ErrorAction SilentlyContinue
        sc.exe delete $service | Out-Null
        Start-Sleep 1
    }
    # Il garde la DLL ouverte tant qu'il tourne ; Windows en relance un au prochain verrouillage.
    Get-Process LockApp -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500
    foreach ($file in $files + 'logon-page.txt', 'lock-page.txt') { Remove-Item (Join-Path $bin $file) -Force -ErrorAction SilentlyContinue }
    if ((Test-Path $bin) -and -not (Get-ChildItem $bin)) { Remove-Item $bin }
    Remove-Item "$key\Service" -Recurse -Force -ErrorAction SilentlyContinue
}

Set-Content $report "Rapport Rexplorer - $(Get-Date -Format 'yyyy-MM-dd HH:mm')" -Encoding UTF8
$windows = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
Write-Line "Windows $($windows.DisplayVersion), build $($windows.CurrentBuild).$($windows.UBR)"
foreach ($name in 'dwm.exe', 'udwm.dll', 'dwmcore.dll', 'LogonUI.exe', 'LogonController.dll', 'Windows.UI.Logon.dll') {
    $path = "$env:SystemRoot\System32\$name"
    if (Test-Path $path) {
        $hash = (Get-FileHash $path).Hash.Substring(0, 16)
        Write-Line "  $name $((Get-Item $path).VersionInfo.FileVersionRaw) $hash"
    }
}
Write-Line ''

try {
    Remove-Everything
    $before = Get-DwmIds
    $start = Get-Date

    Test-Step 'Installation du service' {
        New-Item -ItemType Directory -Force $bin | Out-Null
        foreach ($file in $files) { Copy-Item (Join-Path $PSScriptRoot $file) $bin -Force }
        New-Service $service -BinaryPathName "`"$exe`"" -DisplayName 'Rexplorer System Service' | Out-Null
        Start-Service $service
        (Get-Service $service).Status -eq 'Running'
    }
    Start-Sleep 2
    Test-Step 'Le service répond, et rien n''est activé' {
        $status = Get-Status
        ([regex]::Matches($status, 'enabled: false')).Count -eq 3
    }

    if ($Connexion) {
        New-Item -ItemType File -Force $page, $lock | Out-Null
        # L'écran de verrouillage est une application isolée : sans ce droit, elle ne peut rien y écrire.
        icacls $lock /grant '*S-1-15-2-1:(M)' | Out-Null
        Test-Step 'Activation des écrans de verrouillage et de connexion' {
            & $exe enable logon | Out-Null
            $first = $LASTEXITCODE
            & $exe enable lock | Out-Null
            ($first -eq 0) -and ($LASTEXITCODE -eq 0)
        }
        Write-Host ''
        Write-Host '1. Verrouille la VM : menu Démarrer, ton profil, Verrouiller.' -ForegroundColor Yellow
        Write-Host '2. Sur l''image avec l''horloge, attends trois secondes et fais une capture depuis ton PC.' -ForegroundColor Yellow
        Write-Host '3. Affiche le champ du mot de passe et fais une capture. Tape un faux mot de passe pour voir le bouton OK.' -ForegroundColor Yellow
        Write-Host '4. Connecte-toi normalement.' -ForegroundColor Yellow
        Write-Host 'Si la page est inutilisable, reviens à ton instantané.' -ForegroundColor Yellow
        Read-Host 'Appuie sur Entrée ici une fois reconnecté'
        Test-Step 'La page de connexion a été reconnue' { @((Get-Content $page) -notmatch '^#').Count -gt 20 }
        Test-Step 'L''écran de verrouillage a été reconnu' { @((Get-Content $lock) -notmatch '^#').Count -gt 20 }
        Test-Step 'Aucun élément n''a refusé son nouvel aspect' { -not (Select-String -Path $page, $lock -Pattern 'REFUSED' -Quiet) }
        Test-Step 'Le service n''a rien bloqué' {
            $status = Get-Status
            ($status -match 'logon enabled: true.*blocked: none') -and ($status -match 'lock enabled: true.*blocked: none')
        }
        Test-Step 'Désactivation des écrans de verrouillage et de connexion' {
            & $exe disable lock | Out-Null
            $first = $LASTEXITCODE
            & $exe disable logon | Out-Null
            ($first -eq 0) -and ($LASTEXITCODE -eq 0)
        }
    } else {
        Test-Step 'Activation de la refonte des fenêtres' {
            & $exe enable dwm | Out-Null
            $LASTEXITCODE -eq 0
        }
        Write-Host 'Recherche des fonctions de ce Windows chez Microsoft (Internet nécessaire)...' -ForegroundColor Yellow
        $limit = (Get-Date).AddSeconds(100)
        do { Start-Sleep 2; $lines = cmd /c "`"$exe`" status 2>&1" } while (($lines -match '^dwm .*searching: true') -and (Get-Date) -lt $limit)
        Test-Step 'La refonte est en place dans dwm.exe' { (Get-Status) -match 'dwm enabled: true processes: \[\d' }
        Test-Step 'dwm.exe n''a pas redémarré' { (Get-DwmIds) -eq $before }

        Start-Process notepad
        Start-Process explorer 'C:\'
        Start-Process regedit
        Write-Host ''
        Write-Host 'Regarde les fenêtres : coins bien ronds, ombre profonde, liseré clair.' -ForegroundColor Yellow
        Write-Host 'Les boutons de couleur se voient sur l''Éditeur du Registre et sur cette fenêtre.' -ForegroundColor Yellow
        Write-Host 'Déplace-les, agrandis-les, ouvre des menus. Les fenêtres déjà ouvertes, comme celle-ci, doivent avoir changé aussi.' -ForegroundColor Yellow
        Write-Host 'Fais une capture si quelque chose est moche.' -ForegroundColor Yellow
        Read-Host 'Appuie sur Entrée ici quand tu as fini, pour tout retirer'

        Test-Step 'dwm.exe a tenu pendant l''essai' { (Get-DwmIds) -eq $before }
        Test-Step 'La refonte est toujours en place' { (Get-Status) -match 'dwm enabled: true processes: \[\d' }
        Test-Step 'Retrait de la refonte' {
            & $exe disable dwm | Out-Null
            ($LASTEXITCODE -eq 0) -and -not ((tasklist /m rexplorer_dwm.dll) -match 'dwm\.exe')
        }
        Write-Host 'Regarde encore : toutes les fenêtres ouvertes doivent avoir retrouvé leur aspect normal.' -ForegroundColor Yellow
        Start-Sleep 3
        Test-Step 'dwm.exe tourne encore après le retrait' { (Get-DwmIds) -eq $before }
    }
    Test-Step 'Aucun plantage de dwm.exe, LogonUI.exe ou LockApp.exe' {
        $crashes = Get-WinEvent -FilterHashtable @{ LogName = 'Application'; Id = 1000; StartTime = $start } -ErrorAction SilentlyContinue |
            Where-Object { $_.Message -match 'dwm\.exe|LogonUI\.exe|LockApp\.exe|rexplorer' }
        $crashes | ForEach-Object { Write-Line "         $($_.Message.Split("`n")[0])" }
        -not $crashes
    }
} catch {
    $script:failed++
    Write-Line "[ECHEC] Test interrompu : $_"
} finally {
    $elements = if (Test-Path $page) { Get-Content $page -Encoding UTF8 }
    $lockElements = if (Test-Path $lock) { Get-Content $lock -Encoding UTF8 }
    $journal = if (Test-Path $log) { Get-Content $log -Encoding UTF8 | Select-Object -Last 60 } else { 'Aucun journal' }
    Remove-Everything
    Test-Step 'Tout a été retiré' {
        -not (Get-Service $service -ErrorAction SilentlyContinue) -and -not (Test-Path $exe) -and -not (Test-Path "$key\Service")
    }
    Write-Line ''
    Write-Line 'Journal du service :'
    if ($Connexion) {
        $journal | Where-Object { $_ -match 'logon|lock|WARN|ERROR' } | Select-Object -Last 15 | ForEach-Object { Write-Host "  $_" }
        Write-Host ''
        foreach ($part in @(@('LogonUI', $elements), @('LockApp', $lockElements))) {
            Write-Host "Étapes dans $($part[0]) :"
            $steps = @($part[1]) -match '^#'
            if ($steps) { $steps | Select-Object -First 20 | ForEach-Object { Write-Host "  $_" } } else { Write-Host '  aucune' }
        }
    }
    $journal | ForEach-Object { Add-Content $report $_ -Encoding UTF8 }
    if ($elements) {
        Add-Content $report "`r`nÉléments de la page de connexion :" -Encoding UTF8
        # Les morceaux de verre sont nombreux et n'apprennent rien.
        Add-Content $report ($elements -notmatch 'Windows\.UI\.Composition\.') -Encoding UTF8
    }
    if ($lockElements) {
        Add-Content $report "`r`nÉléments de l'écran de verrouillage :" -Encoding UTF8
        Add-Content $report $lockElements -Encoding UTF8
    }
}

Write-Host ''
if ($script:failed) {
    Write-Host "$($script:failed) étape(s) en échec." -ForegroundColor Red
} else {
    Write-Host 'Tout est bon.' -ForegroundColor Green
}
Write-Host "Rapport : $report"
Read-Host 'Appuie sur Entrée pour fermer'
