# L'aide de la mise à jour de Kiln sous Windows, écrite par l'application à côté de sa copie privée de l'installeur.
# Elle attend que Kiln se ferme, revérifie le SHA-256, rejoue l'installeur sans questions et relance.
param([int]$KilnPid, [string]$Installer, [string]$App, [string]$Sha256, [string]$Version)
function Note($text) { Write-Output "$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') $text" }
function Relancer { Start-Process -FilePath (Join-Path $App 'rsdev.exe') }

try { Wait-Process -Id $KilnPid -Timeout 120 -ErrorAction Stop }
catch {
    if (Get-Process -Id $KilnPid -ErrorAction SilentlyContinue) {
        Note "Kiln ne s'est pas fermé : rien n'est installé"
        exit 1
    }
}
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $Installer).Hash -ne $Sha256) {
    Note "l'installeur ne correspond pas à celui qui a été vérifié : rien n'est installé"
    Relancer
    exit 1
}
# Installation pour l'utilisateur courant : une barre de progression, aucune question.
$run = Start-Process -FilePath msiexec.exe -Wait -PassThru -ArgumentList '/i', "`"$Installer`"", '/passive', '/norestart'
# 3010 : posée, un redémarrage terminera.
if ($run.ExitCode -in 0, 3010) { Note "version $Version posée" }
else { Note "l'installeur a échoué (code $($run.ExitCode))" }
Relancer
exit $run.ExitCode
