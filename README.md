# GlassDrop

Un échange de fichiers « façon AirDrop » entre PC Windows et téléphones Android, dans tous les sens : PC ↔ téléphone, PC ↔ PC et téléphone ↔ téléphone. Pas besoin d'être sur le même Wi-Fi : les appareils se trouvent par Bluetooth, puis transfèrent par un réseau Wi-Fi temporaire.

- `windows/` : l'app Windows, en Rust. Une zone en verre (« liquid glass ») attend, cachée au-dessus du bord de l'écran. Quand on approche un fichier, elle sort et affiche les appareils proches : on lâche le fichier sur l'un d'eux. Les demandes entrantes s'affichent dans la même zone, avec Accepter / Refuser.
- `android/` : l'app Android, en Kotlin et Jetpack Compose. Elle affiche la liste des appareils proches, propose d'envoyer via « Partager › GlassDrop » depuis n'importe quelle app, et montre une notification Accepter / Refuser. Les fichiers reçus vont dans `Téléchargements/GlassDrop`.
- `SECURITE.md` : l'audit de sécurité (failles corrigées, risques restants).
- `PROTOCOLE.md` : le protocole utilisé (annonces Bluetooth, demande GATT, réseau temporaire, HTTP).
- `captures/` : des captures des deux apps.

## Télécharger

Chaque envoi sur `main` compile l'`.exe` et l'`.apk` (onglet **Actions** › artefacts). Un tag `v*` publie une version avec les deux fichiers.

## Compiler soi-même

```powershell
cd windows; cargo build --release; .\target\release\glassdrop.exe
```

```powershell
cd android; .\gradlew.bat installDebug
```

Options de l'app Windows :
- `--list` : liste les appareils à proximité ;
- `--send fichier… --to nom` : envoie sans passer par l'interface ;
- `--render near|ask|peek|sending|done sortie.png` : enregistre la capture d'un état.

## Limites (prototype)

- Le Bluetooth doit être allumé sur les deux appareils.
- La première fois, Android demande de confirmer la connexion au réseau temporaire.
- Pas encore de chiffrement de bout en bout ni d'appairage : voir `SECURITE.md`.
- Le transfert à proximité (Bluetooth et Wi-Fi Direct) n'a pas encore été testé avec un vrai téléphone. Le chemin « même Wi-Fi » a été testé.
