<#
.SYNOPSIS
  Installe, met à jour ou désinstalle Session Dock et son compagnon VS Code, au niveau de
  l'utilisateur (aucune élévation). Simulation par défaut.

.DESCRIPTION
  - Exe : %LOCALAPPDATA%\Programs\session-dock\session-dock.exe
  - Raccourcis : menu Démarrer de l'utilisateur et Bureau, « Session Dock.lnk »
  - Compagnon : extension t3t4rd.session-dock-companion, par « code --install-extension <vsix> »
  - Manifeste : %LOCALAPPDATA%\Programs\session-dock\installation.json (empreintes et sources)

  Sources, au choix :
  - par défaut, les artefacts du dernier run vert de la branche -Branche (main) :
    « session-dock-exe » (workflow session-dock.yml) et « session-dock-companion-vsix » (workflow companion.yml),
    téléchargés par « gh run download » dans <dépôt>\dist\<artefact>-<run>\ (hors git) ;
  - -RunExe / -RunCompagnon : un run précis ;
  - -Exe / -Vsix : des fichiers locaux (l'un, l'autre ou les deux).

  Idempotent : un exe identique (même SHA-256) n'est pas recopié, un compagnon déjà installé depuis le
  même .vsix n'est pas réinstallé. Si Session Dock est ouvert, il n'est jamais arrêté : l'installation est refusée.
  Ni les données de Session Dock (catalogue, journal) ni le dossier d'échange du compagnon ne sont touchés,
  même à la désinstallation.

  Compatible Windows PowerShell 5.1 et PowerShell 7.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\installer.ps1
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\installer.ps1 -Executer
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\installer.ps1 -Exe dist\session-dock.exe -Vsix dist\session-dock-companion-0.1.0.vsix -Executer
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\installer.ps1 -Desinstaller -Executer

  Codes de sortie : 0 réussi (ou simulation) ; 1 échec ; 2 refus (élévation, Session Dock ouvert, source absente).
#>
param(
  [switch]$Executer,
  [switch]$Desinstaller,
  [string]$Exe,
  [string]$Vsix,
  [string]$Branche = 'main',
  [long]$RunExe = 0,
  [long]$RunCompagnon = 0,
  [string]$Depot = 't3t4rd-3652/session-dock',
  [string]$Dist,
  [string]$Code,
  [string]$Destination
)
# Commandes natives (gh, code) : jamais 'Stop' autour d'elles sous 5.1 ; codes de retour lus à la main.
$ErrorActionPreference = 'Continue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

$ID_EXTENSION = 't3t4rd.session-dock-companion'
$ART_EXE = 'session-dock-exe'
$ART_VSIX = 'session-dock-companion-vsix'
$racineDepot = Split-Path -Parent $PSScriptRoot
if (-not $Dist) { $Dist = Join-Path $racineDepot 'dist' }
if (-not $Destination) { $Destination = Join-Path $env:LOCALAPPDATA 'Programs\session-dock' }
$exeCible = Join-Path $Destination 'session-dock.exe'
$manifeste = Join-Path $Destination 'installation.json'
$raccourci = Join-Path ([Environment]::GetFolderPath('Programs')) 'Session Dock.lnk'
$raccourciBureau = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Session Dock.lnk'
$mode = if ($Executer) { 'EXÉCUTION' } else { 'SIMULATION (rien ne change ; -Executer pour agir)' }
$etapes = New-Object System.Collections.Generic.List[string]

# Write-Host et non Write-Output : appelées dans des fonctions dont le résultat est affecté, leur texte ne
# doit ni se mêler au résultat ni se perdre avant « exit ».
function Write-Etape([string]$m) { Write-Host "  $m"; $etapes.Add($m) | Out-Null }
function Stop-Script([int]$code, [string]$m) { Write-Host "ARRÊT ($code) : $m"; exit $code }
function Get-Sha([string]$f) { if ($f -and (Test-Path -LiteralPath $f)) { (Get-FileHash -Algorithm SHA256 -LiteralPath $f).Hash.ToLower() } else { $null } }

function Find-Code {
  if ($Code) { return $Code }
  $c = Get-Command code.cmd -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($c) { return $c.Source }
  $d = Join-Path $env:LOCALAPPDATA 'Programs\Microsoft VS Code\bin\code.cmd'
  if (Test-Path -LiteralPath $d) { return $d }
  return $null
}

function Invoke-Code([string[]]$a) {
  # Hérité d'un hôte d'extensions, ELECTRON_RUN_AS_NODE ferait tourner Code.exe en simple Node.
  $ancien = $env:ELECTRON_RUN_AS_NODE
  Remove-Item Env:ELECTRON_RUN_AS_NODE -ErrorAction SilentlyContinue
  try {
    $o = & $script:codeCmd @a 2>&1 | ForEach-Object { "$_" }
    $c = $LASTEXITCODE
  } finally { if ($null -ne $ancien) { $env:ELECTRON_RUN_AS_NODE = $ancien } }
  return [pscustomobject]@{ code = $c; sortie = @($o) }
}

function Get-ExtensionInstallee {
  $r = Invoke-Code @('--list-extensions', '--show-versions')
  if ($r.code -ne 0) { return $null }
  $l = $r.sortie | Where-Object { $_ -like "$ID_EXTENSION@*" } | Select-Object -First 1
  if ($l) { return $l.Substring($ID_EXTENSION.Length + 1) } else { return '' }
}

function Read-Manifeste {
  if (-not (Test-Path -LiteralPath $manifeste)) { return $null }
  try { return (Get-Content -LiteralPath $manifeste -Raw -Encoding UTF8 | ConvertFrom-Json) } catch { return $null }
}

# Dernier run vert de <workflow> sur <branche> qui porte l'artefact <nom> (ou le run <id> donné).
function Find-Run([string]$workflow, [string]$nom, [long]$id) {
  if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { Stop-Script 2 'gh introuvable : donner -Exe et -Vsix, ou installer gh (winget install GitHub.cli) et « gh auth login »' }
  if ($id -gt 0) {
    $j = & gh run view $id -R $Depot --json databaseId,headSha,conclusion,headBranch,createdAt 2>&1
    if ($LASTEXITCODE -ne 0) { Stop-Script 2 "run $id illisible : $j" }
    $runs = @((($j -join "`n") | ConvertFrom-Json) | ForEach-Object { $_ })  # 5.1 : tableau énuméré
  } else {
    $j = & gh run list -R $Depot --workflow $workflow --branch $Branche --status success --limit 15 --json databaseId,headSha,conclusion,headBranch,createdAt 2>&1
    if ($LASTEXITCODE -ne 0) { Stop-Script 2 "gh run list ($workflow) : $j" }
    $runs = @((($j -join "`n") | ConvertFrom-Json) | ForEach-Object { $_ })  # 5.1 : tableau énuméré
  }
  foreach ($r in $runs) {
    if ($r.conclusion -ne 'success') { continue }
    $a = & gh api "repos/$Depot/actions/runs/$($r.databaseId)/artifacts" --jq '.artifacts[] | select(.expired == false) | .name' 2>&1
    if ($LASTEXITCODE -eq 0 -and (@($a) -contains $nom)) { return $r }
  }
  Stop-Script 2 "aucun run vert de $workflow sur « $Branche » ne porte l'artefact $nom (donner -RunExe/-RunCompagnon, -Branche ou un chemin local)"
}

function Resolve-Source([string]$local, [string]$workflow, [string]$nom, [long]$id, [string]$fichier) {
  if ($local) {
    $p = (Resolve-Path -LiteralPath $local -ErrorAction SilentlyContinue)
    if (-not $p) { Stop-Script 2 "fichier local introuvable : $local" }
    return [pscustomobject]@{ chemin = $p.Path; origine = "local $($p.Path)"; run = $null; sha_commit = $null }
  }
  $r = Find-Run $workflow $nom $id
  $dir = Join-Path $Dist "$nom-$($r.databaseId)"
  $f = Join-Path $dir $fichier
  $origine = "run $($r.databaseId) ($workflow, $($r.headBranch), commit $($r.headSha.Substring(0, 7)), $($r.createdAt))"
  if (-not (Test-Path -LiteralPath $f)) {
    if ($Executer) {
      New-Item -ItemType Directory -Force -Path $dir | Out-Null
      $o = & gh run download $r.databaseId -R $Depot -n $nom -D $dir 2>&1
      if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $f)) { Stop-Script 1 "téléchargement de $nom (run $($r.databaseId)) : $o" }
      Write-Etape "téléchargé : $nom du $origine -> $f"
    } else {
      Write-Etape "à télécharger : $nom du $origine -> $f"
    }
  }
  return [pscustomobject]@{ chemin = $f; origine = $origine; run = $r.databaseId; sha_commit = $r.headSha }
}

# ---------------------------------------------------------------------------------------------------------
Write-Output "Installateur de Session Dock : $mode"
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if ($admin) { Stop-Script 2 'console élevée : relancer sans élévation (installation au niveau de l''utilisateur seulement)' }
$script:codeCmd = Find-Code
if (-not $script:codeCmd) { Stop-Script 2 'code.cmd introuvable (VS Code installé pour l''utilisateur ?) : donner -Code <chemin de code.cmd>' }
Write-Output "  VS Code (CLI) : $script:codeCmd"
Write-Output "  destination   : $Destination"
Write-Output "  raccourci     : $raccourci"
Write-Output "  Bureau        : $raccourciBureau"

$ouvert = @(Get-Process -Name 'session-dock' -ErrorAction SilentlyContinue | Where-Object { $_.Path -and ($_.Path -ieq $exeCible) })
$avant = Read-Manifeste
$extAvant = Get-ExtensionInstallee
if ($null -eq $extAvant) { Stop-Script 1 'code --list-extensions a échoué' }
Write-Output ("  état actuel   : exe {0} ; raccourci {1} ; compagnon {2}" -f $(if (Test-Path -LiteralPath $exeCible) { 'présent ' + (Get-Sha $exeCible).Substring(0, 16) } else { 'absent' }), $(if (Test-Path -LiteralPath $raccourci) { 'présent' } else { 'absent' }), $(if ($extAvant) { $extAvant } else { 'absent' }))

if ($Desinstaller) {
  Write-Output 'Désinstallation :'
  if ($ouvert.Count -gt 0) { Stop-Script 2 "Session Dock est ouvert (PID $($ouvert.Id -join ', ')) : le quitter d'abord (clic droit sur son icône près de l'horloge, Quitter)" }
  if ($extAvant) {
    if ($Executer) {
      $r = Invoke-Code @('--uninstall-extension', $ID_EXTENSION)
      if ($r.code -ne 0) { Stop-Script 1 ("code --uninstall-extension : " + ($r.sortie -join ' | ')) }
      Write-Etape "compagnon désinstallé ($ID_EXTENSION@$extAvant) ; les fenêtres déjà ouvertes le gardent jusqu'à leur rechargement"
    } else { Write-Etape "désinstallerait le compagnon $ID_EXTENSION@$extAvant" }
  } else { Write-Etape 'compagnon : déjà absent' }
  foreach ($f in @($raccourci, $raccourciBureau, $exeCible, $manifeste)) {
    if (Test-Path -LiteralPath $f) {
      if ($Executer) { Remove-Item -LiteralPath $f -Force; Write-Etape "supprimé : $f" } else { Write-Etape "supprimerait : $f" }
    } else { Write-Etape "déjà absent : $f" }
  }
  # démarrage avec Windows (réglage de Session Dock) : retiré seulement s'il lance cet exe-ci
  $cleRun = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
  $cleApprob = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
  $run = (Get-ItemProperty -Path $cleRun -Name 'Session Dock' -ErrorAction SilentlyContinue).'Session Dock'
  if ($run -and $run.StartsWith('"' + $exeCible + '"', [StringComparison]::OrdinalIgnoreCase)) {
    if ($Executer) {
      Remove-ItemProperty -Path $cleRun -Name 'Session Dock'
      Remove-ItemProperty -Path $cleApprob -Name 'Session Dock' -ErrorAction SilentlyContinue
      Write-Etape 'démarrage avec Windows retiré'
    } else { Write-Etape 'retirerait le démarrage avec Windows' }
  } elseif ($run) { Write-Etape "démarrage avec Windows laissé : il lance un autre exe ($run)" }
  else { Write-Etape 'démarrage avec Windows : déjà absent' }
  if ($Executer -and (Test-Path -LiteralPath $Destination) -and -not (Get-ChildItem -LiteralPath $Destination -Force | Select-Object -First 1)) {
    Remove-Item -LiteralPath $Destination; Write-Etape "dossier vide retiré : $Destination"
  }
  Write-Output '  conservés : données de Session Dock (catalogue, journal) et dossier d''échange du compagnon'
  Write-Output "FIN ($mode) : désinstallation"
  exit 0
}

Write-Output 'Sources :'
$srcExe = Resolve-Source $Exe 'session-dock.yml' $ART_EXE $RunExe 'session-dock.exe'
$srcVsix = Resolve-Source $Vsix 'companion.yml' $ART_VSIX $RunCompagnon 'session-dock-companion-0.1.0.vsix'
$shaExe = Get-Sha $srcExe.chemin
$shaVsix = Get-Sha $srcVsix.chemin
Write-Output ("  exe  : {0}`n         SHA-256 {1}" -f $srcExe.origine, $(if ($shaExe) { $shaExe } else { '(pas encore téléchargé)' }))
Write-Output ("  vsix : {0}`n         SHA-256 {1}" -f $srcVsix.origine, $(if ($shaVsix) { $shaVsix } else { '(pas encore téléchargé)' }))

Write-Output 'Actions :'
if ($ouvert.Count -gt 0) { Stop-Script 2 "Session Dock est ouvert (PID $($ouvert.Id -join ', ')) : le quitter d'abord (clic droit sur son icône près de l'horloge, Quitter ; il n'est jamais arrêté par ce script)" }

# 1. Exe
$shaCible = Get-Sha $exeCible
if ($shaExe -and $shaCible -eq $shaExe) {
  Write-Etape 'exe : déjà à jour (même SHA-256)'
} elseif ($Executer) {
  New-Item -ItemType Directory -Force -Path $Destination | Out-Null
  $tmp = "$exeCible.$([guid]::NewGuid().ToString('N').Substring(0, 8)).tmp"
  Copy-Item -LiteralPath $srcExe.chemin -Destination $tmp -Force
  Move-Item -LiteralPath $tmp -Destination $exeCible -Force
  if ((Get-Sha $exeCible) -ne $shaExe) { Stop-Script 1 'exe copié, mais SHA-256 différent' }
  Write-Etape "exe : $(if ($shaCible) { 'mis à jour' } else { 'installé' }) -> $exeCible"
  # cache d'icônes de l'Explorateur : la nouvelle icône de l'exe apparaît sans redémarrer
  $ie4 = Join-Path $env:WINDIR 'System32\ie4uinit.exe'
  if (Test-Path -LiteralPath $ie4) { & $ie4 -show; Write-Etape 'cache des icônes rafraîchi' }
} else {
  Write-Etape "exe : $(if ($shaCible) { 'serait mis à jour' } else { 'serait installé' }) -> $exeCible"
}

# 2. Raccourcis du menu Démarrer et du Bureau (utilisateur)
foreach ($r in @(@{ chemin = $raccourci; nom = 'menu Démarrer' }, @{ chemin = $raccourciBureau; nom = 'Bureau' })) {
  $ok = $false
  if (Test-Path -LiteralPath $r.chemin) {
    $sh = New-Object -ComObject WScript.Shell
    $existant = $sh.CreateShortcut($r.chemin)
    # cible ET icône : un raccourci posé avant l'icône de l'exe (v0.1) est refait
    $ok = (($existant.TargetPath -ieq $exeCible) -and ($existant.IconLocation -ieq "$exeCible,0"))
  }
  if ($ok) {
    Write-Etape "raccourci ($($r.nom)) : déjà en place"
  } elseif ($Executer) {
    $sh = New-Object -ComObject WScript.Shell
    $l = $sh.CreateShortcut($r.chemin)
    $l.TargetPath = $exeCible
    $l.WorkingDirectory = $Destination
    $l.Description = 'Session Dock : conversations Claude Code dans VS Code'
    $l.IconLocation = "$exeCible,0"
    $l.Save()
    Write-Etape "raccourci ($($r.nom)) : créé -> $($r.chemin)"
  } else {
    Write-Etape "raccourci ($($r.nom)) : serait créé -> $($r.chemin)"
  }
}

# 3. Compagnon VS Code
$memeVsix = ($avant -and $avant.vsix_sha256 -and $shaVsix -and ($avant.vsix_sha256 -eq $shaVsix))
if ($extAvant -and $memeVsix) {
  Write-Etape "compagnon : déjà installé depuis ce .vsix ($ID_EXTENSION@$extAvant)"
} elseif ($Executer) {
  $r = Invoke-Code @('--install-extension', $srcVsix.chemin, '--force')
  if ($r.code -ne 0) { Stop-Script 1 ("code --install-extension : " + ($r.sortie -join ' | ')) }
  $extApres = Get-ExtensionInstallee
  if (-not $extApres) { Stop-Script 1 'compagnon absent de code --list-extensions après installation' }
  Write-Etape "compagnon : installé ($ID_EXTENSION@$extApres) ; actif dans chaque fenêtre au plus tard à son prochain démarrage"
} else {
  Write-Etape "compagnon : $(if ($extAvant) { 'serait réinstallé (autre .vsix)' } else { 'serait installé' }) par code --install-extension"
}

# 4. Manifeste
if ($Executer) {
  [ordered]@{
    installe_le   = (Get-Date).ToString('o')
    exe           = $exeCible
    exe_sha256    = $shaExe
    exe_source    = $srcExe.origine
    vsix_sha256   = $shaVsix
    vsix_source   = $srcVsix.origine
    compagnon     = "$ID_EXTENSION@$(Get-ExtensionInstallee)"
    raccourci     = $raccourci
    bureau        = $raccourciBureau
  } | ConvertTo-Json | Set-Content -LiteralPath $manifeste -Encoding UTF8
  Write-Etape "manifeste écrit : $manifeste"
}
Write-Output "FIN ($mode) : $($etapes.Count) étape(s)"
exit 0
