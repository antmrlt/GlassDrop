# Protocole GlassDrop v2 : à proximité, sans réseau commun

Le même protocole sert entre toutes les combinaisons : PC → téléphone, téléphone → PC, PC → PC et téléphone → téléphone.

## 1. Se trouver : Bluetooth LE

Chaque appareil annonce en permanence des données fabricant (identifiant d'entreprise `0xFFFF`) :

| octets | contenu |
|---|---|
| 0–1 | `47 44` (« GD ») |
| 2 | version = 2 |
| 3 | type : 1 = PC, 2 = téléphone |
| 4–7 | identifiant de l'appareil (aléatoire, stable) |
| 8… | nom, en UTF-8, 14 octets au plus |

Chaque appareil écoute aussi ces annonces pour construire la liste des appareils à proximité. Sur un même réseau local, la découverte UDP existante (port 53318) complète cette liste :
- requête : `GLASSDROP_DISCOVER` ;
- réponse : `GLASSDROP_HERE|nom|port|id|type`.

## 2. Demander : GATT

Chaque appareil expose un service GATT `6f1d0001-5a1e-4c1a-9d2b-676c61737364`, qui contient :
- `…0002` **DEMANDE**, en écriture. Le message est envoyé en morceaux : un octet d'en-tête (bit 0 = premier morceau, bit 1 = dernier morceau), suivi de la charge utile ;
- `…0003` **RÉPONSE**, en lecture. Elle renvoie la réponse destinée à l'appareil qui lit, et à lui seul. L'expéditeur la relit jusqu'à trouver son jeton.
- `…0004` **INFO**, en lecture : `id|type|nom`. Elle sert à retrouver un PC, dont l'annonce d'identité n'est pas connectable.

Sur un même réseau local, la même demande peut passer par `POST /ask`, qui attend la décision de l'utilisateur. Un téléphone n'expose pas `GET /pull` : il ne sert jamais de fichiers à récupérer.

Exemple de demande :

```json
{"v":2,"token":"9f3c…","id":"a1b2c3d4","name":"PC d'Antoine","kind":"pc",
 "files":[["rapport.pdf",2097152]],
 "host":{"ssid":"DIRECT-GD-a1b2","pass":"…","ip":"192.168.137.1","port":53317},
 "lan":["192.168.1.27"]}
```

Exemple de réponse :

```json
{"token":"9f3c…","ok":true,"host":null,"lan":["192.168.1.40"]}
```

## 3. Transférer : réseau temporaire

**Qui crée le réseau ?** Le PC s'il y en a un dans l'échange. Entre deux PC, c'est l'expéditeur. Entre deux téléphones, c'est le destinataire.
- Un PC crée un réseau Wi-Fi Direct « legacy », qu'on rejoint comme un Wi-Fi normal. Il reste connecté à sa box en même temps.
- Un téléphone crée un point d'accès local (`LocalOnlyHotspot`).

**L'autre appareil** essaie d'abord les adresses `lan` (même réseau, délai d'1 s). Sinon, il rejoint le réseau temporaire, puis :
- s'il est le **destinataire**, il récupère chaque fichier avec `GET /pull?token=…&i=N` ;
- s'il est l'**expéditeur**, il envoie chaque fichier avec `POST /upload`, en ajoutant l'en-tête `X-Token`.

Le réseau temporaire est arrêté à la fin du transfert. Un PC qui en a rejoint un se reconnecte ensuite à son Wi-Fi habituel.

## Règles de sécurité

- Jeton de 16 à 64 caractères hexadécimaux, tiré du générateur cryptographique du système. Il expire après 10 minutes ou dès le dernier fichier.
- Un envoi n'est accepté que s'il correspond au fichier suivant de la liste acceptée, à la taille exacte annoncée. Le nom enregistré est celui annoncé, une fois nettoyé.
- Un réseau temporaire hébergé par un PC s'appelle toujours `DIRECT-GD-…`, avec un mot de passe neuf de 128 bits. Toute autre valeur est refusée.
- Seuls les pairs du réseau local (adresses privées ou de lien local) sont servis, et le port est toujours 53317.
- Voir `SECURITE.md` pour l'audit complet.

## Limites connues (prototype)

- Pas encore de chiffrement de bout en bout. Le réseau temporaire est en WPA2 et le jeton limite l'accès, mais les identifiants voyagent en clair sur le Bluetooth.
- Identifiant d'entreprise Bluetooth `0xFFFF` (réservé aux tests).
