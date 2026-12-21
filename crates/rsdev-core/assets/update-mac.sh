#!/bin/sh
# L'aide de la mise à jour de Kiln, écrite par l'application à côté de sa copie privée de l'archive. Elle attend que
# Kiln se ferme, revérifie le SHA-256, décompresse, contrôle la nouvelle application (signature, identifiant, numéro,
# et la même équipe Apple que celle en place), l'échange à sa place et la relance. Si elle ne démarre pas, l'ancienne
# revient.
#   update-mac.sh <pid> <archive .zip> <Kiln.app> <sha256> <version> [ouvrir] [secondes]
pid=$1 archive=$2 app=$3 sha=$4 version=$5 ouvrir=${6:-/usr/bin/open} patience=${7:-60}
note() { echo "$(date '+%Y-%m-%d %H:%M:%S') $*"; }
relancer() { "$ouvrir" "$app"; }

attente=0
while kill -0 "$pid" 2>/dev/null; do
  sleep 0.2
  attente=$((attente + 1))
  if [ $attente -gt 600 ]; then note "Kiln ne s'est pas fermé : rien n'est installé"; exit 1; fi
done

dossier=$(dirname "$archive")
calcule=$(/usr/bin/shasum -a 256 "$archive" | cut -d' ' -f1)
if [ "$calcule" != "$sha" ]; then note "l'archive ne correspond pas à celle qui a été vérifiée : rien n'est installé"; relancer; exit 1; fi

rm -rf "$dossier/app"
if ! /usr/bin/ditto -x -k "$archive" "$dossier/app"; then note "l'archive ne se décompresse pas"; relancer; exit 1; fi
nouvelle=$(find "$dossier/app" -maxdepth 1 -name '*.app' | head -n 1)
if [ -z "$nouvelle" ]; then note "l'archive ne contient pas d'application"; relancer; exit 1; fi

refus() { note "la nouvelle application est refusée : $*"; rm -rf "$dossier/app"; relancer; exit 1; }
/usr/bin/codesign --verify --deep --strict "$nouvelle" || refus "signature"
equipe() { /usr/bin/codesign -d --verbose=2 "$1" 2>&1 | sed -n 's/^TeamIdentifier=//p' | grep -v '^not set$'; }
actuelle=$(equipe "$app")
if [ -n "$actuelle" ]; then
  [ "$(equipe "$nouvelle")" = "$actuelle" ] || refus "elle n'est pas signée par la même équipe"
  # Une application acceptée par Gatekeeper n'est remplacée que par une application qui l'est aussi.
  if /usr/sbin/spctl -a -t exec "$app" 2>/dev/null; then
    /usr/sbin/spctl -a -t exec "$nouvelle" || refus "notarisation"
  fi
fi
champ() { /usr/libexec/PlistBuddy -c "Print $2" "$1/Contents/Info.plist" 2>/dev/null; }
[ "$(champ "$nouvelle" CFBundleIdentifier)" = "$(champ "$app" CFBundleIdentifier)" ] || refus "identifiant"
[ "$(champ "$nouvelle" CFBundleShortVersionString)" = "$version" ] || refus "numéro (attendu $version)"

# L'échange, à sa place : l'ancien contenu est gardé jusqu'au démarrage de la nouvelle.
if ! mv "$app/Contents" "$dossier/ancien-Contents"; then note "l'ancienne application ne se déplace pas"; relancer; exit 1; fi
if ! mv "$nouvelle/Contents" "$app/Contents"; then
  mv "$dossier/ancien-Contents" "$app/Contents"
  note "la nouvelle application ne se pose pas : l'ancienne revient"; relancer; exit 1
fi
note "version $version posée"
relancer
attente=0
while [ $attente -lt "$patience" ]; do
  if /usr/bin/pgrep -f "$app/Contents/MacOS/" >/dev/null; then
    # Encore là trois secondes plus tard : une version qui plante à l'ouverture ne compte pas.
    sleep 3
    /usr/bin/pgrep -f "$app/Contents/MacOS/" >/dev/null || break
    note "la nouvelle version a démarré"
    rm -rf "$dossier/ancien-Contents" "$dossier/app" "$archive"
    exit 0
  fi
  sleep 1
  attente=$((attente + 1))
done
note "la nouvelle version n'a pas démarré : l'ancienne revient"
rm -rf "$app/Contents"
mv "$dossier/ancien-Contents" "$app/Contents"
relancer
exit 1
