# Audit de sécurité de GlassDrop

Audit réalisé le 22 décembre 2026 sur l'app Windows (Rust), l'app Android (Kotlin), le protocole et le workflow GitHub.

Chaque faille corrigée a été vérifiée de trois façons : des tests unitaires (`cargo test`), des requêtes d'attaque envoyées à une vraie instance Windows et à l'app Android sur émulateur, et un transfert normal pour s'assurer que rien d'autre n'a cassé.

## Failles trouvées et corrigées

| # | Gravité | Faille | Correction |
|---|---|---|---|
| 1 | Critique | **Remplacement du Wi-Fi de la maison.** De PC à PC, une demande acceptée pouvait imposer n'importe quel SSID. Le PC écrasait alors le profil Wi-Fi du même nom (par exemple `Livebox-1234`) avec un faux mot de passe, puis le supprimait. | Seuls les réseaux `DIRECT-GD-…` sont acceptés (caractères contrôlés, 32 octets au plus). Une demande qui en propose un autre est refusée avant même d'afficher l'invite. |
| 2 | Haute | **Disque rempli et fichiers non annoncés.** Une fois le transfert accepté, l'expéditeur pouvait envoyer n'importe quelle taille, n'importe quel nom et autant de fichiers qu'il voulait avec le même jeton. Le jeton restait aussi valable indéfiniment dans le cas où l'on va chercher les fichiers. | N'est écrit que le fichier suivant de la liste acceptée, à la taille exacte annoncée et sous le nom annoncé. Un seul envoi à la fois. Le jeton expire après 10 minutes ou dès le dernier fichier, et n'est créé que si l'on attend vraiment des envois. |
| 3 | Haute | **Mot de passe du réseau temporaire lisible par n'importe qui.** Sur Windows comme sur Android, la réponse Bluetooth (avec le mot de passe Wi-Fi et le jeton) était partagée : tout appareil proche pouvait la lire, rejoindre le réseau et déposer ses propres fichiers. | Les réponses sont rangées par appareil : seul celui qui a écrit la demande lit la sienne. |
| 4 | Haute | **Mot de passe Wi-Fi permanent et faible.** Il était enregistré sur le disque, réutilisé à chaque transfert, et ne faisait que 64 bits, tirés d'un hachage non cryptographique. | Mot de passe neuf à chaque transfert, 128 bits, tirés de `BCryptGenRandom`. L'ancien mot de passe est effacé de `identite.txt` au démarrage. Les jetons viennent aussi du générateur du système. |
| 5 | Haute | **Accès depuis Internet ou un VPN.** Le serveur répondait à toutes les interfaces, y compris Hamachi (25.x.x.x, adresses publiques). | Seuls les pairs en réseau privé (10/8, 172.16/12, 192.168/16) ou en lien local sont servis. Côté Android, la boucle locale n'est acceptée que dans la version de debug. La découverte UDP applique la même règle. |
| 6 | Moyenne | **Épuisement de la mémoire.** Les lignes et les en-têtes HTTP avaient une taille illimitée, tout comme les demandes Bluetooth reçues par morceaux et les réponses lues par le client. | Lignes de 8 Ko au plus, 100 en-têtes, demande de 64 Ko, 24 connexions simultanées, 16 demandes Bluetooth en cours. |
| 7 | Moyenne | **Noms de fichiers dangereux.** `..`, les noms réservés de Windows (`CON`, `NUL`, `COM1`…), le caractère d'inversion Unicode (`photo‮gpj.exe`) et les noms illimités étaient acceptés. Sur Android, `..` restait possible. | Nettoyage complet, avec un test unitaire pour chaque cas. Les fichiers partiels prennent un nom aléatoire caché. |
| 8 | Moyenne | **Demandes simultanées.** Deux demandes arrivées en même temps pouvaient s'afficher l'une sur l'autre, et le clic « Accepter » valider la mauvaise. | Verrou atomique : une seule demande à la fois. |
| 9 | Moyenne | **Porte dérobée de test.** La variable `GLASSDROP_AUTO_ACCEPT` acceptait tout, même dans la version distribuée. | Elle n'est active que dans les versions de debug (`cfg(debug_assertions)`). |
| 10 | Moyenne | **Connexion à des adresses imposées.** La demande pouvait faire tester par le destinataire n'importe quelle IP et n'importe quel port (scan du réseau). | Adresses locales seulement, port 53317 seulement, 8 adresses au plus. |
| 11 | Faible | **Partage de fichiers privés.** Une autre app pouvait partager un `file://` désignant les fichiers privés de GlassDrop, que l'utilisateur aurait ensuite envoyés. | Seuls les `content://` sont acceptés. |
| 12 | Faible | **Code mort exposé.** Android exposait `/pull` alors qu'il ne s'en sert pas. Windows pouvait envoyer à une adresse proposée par le destinataire sans l'avoir vérifiée. | `/pull` est supprimé d'Android. Côté Windows, une réponse qui propose un réseau est refusée. |
| 13 | Faible | **Textes affichés.** Les noms d'appareils pouvaient contenir des caractères de contrôle ou d'inversion, et être très longs. | Nettoyés et limités à 40 caractères. |
| 14 | Faible | **Workflow GitHub.** Il avait le droit d'écrire partout et conservait les identifiants dans le dépôt cloné. Le wrapper Gradle n'était pas vérifié. | Droits en lecture seule par défaut (écriture réservée à la publication), `persist-credentials: false`, vérification du wrapper Gradle, `--locked`, tests lancés à la compilation, empreintes SHA-256 jointes aux versions. |

## Risques restants (connus, non corrigés)

- **Pas de chiffrement de bout en bout ni d'appairage.** La demande Bluetooth circule en clair. Un renifleur Bluetooth spécialisé, à portée au bon moment, peut lire le mot de passe du réseau temporaire et le jeton. Le réseau temporaire est en WPA2 et les transferts HTTP ne sont pas chiffrés au-delà. Correction prévue : échange de clés (X25519) et contenu chiffré (AES-GCM), avec un code de vérification affiché la première fois.
- **Usurpation du nom.** N'importe qui peut s'annoncer « PC d'Antoine ». L'invite Accepter/Refuser reste la seule protection. L'appairage ci-dessus réglerait aussi ce point.
- **Invites indésirables.** Une personne sur le même Wi-Fi (un café, par exemple) peut faire apparaître des demandes, une à la fois, qui expirent après 60 s.
- **Réseau Wi-Fi Direct du PC.** L'appareil qui le rejoint peut atteindre les autres services du PC exposés sur ce réseau, selon le pare-feu Windows (profil « Public » par défaut).
- **APK de debug.** Les versions publiées par le workflow sont signées avec la clé de debug. Il faudra une clé de publication, stockée dans les secrets GitHub, avant toute diffusion large.
- **Identifiant Bluetooth `0xFFFF`.** Réservé aux tests par le Bluetooth SIG.
