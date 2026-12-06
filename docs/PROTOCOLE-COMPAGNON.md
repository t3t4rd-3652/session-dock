# Protocole Session Dock ↔ compagnon VS Code (version 1)

Ce fichier est la seule référence du protocole. Un changement passe par lui, avec un nouveau numéro de version si le format change.

## Rôles

- **Compagnon** (`compagnon/`, extension VS Code en TypeScript) : une instance par fenêtre VS Code. Elle publie l'état de repos de sa fenêtre et **ferme elle-même sa fenêtre** quand Session Dock le demande, après une dernière vérification faite à l'intérieur de VS Code.
- **Session Dock** (`src/`, Rust + egui) : il lit les états publiés, croise avec les sessions de Claude (`~/.claude/sessions/<pid>.json`, champ `status`), et demande une fermeture seulement si tout dit « repos ». Il n'envoie **jamais** `WM_CLOSE` ni aucun message Win32 à une fenêtre VS Code. Sans compagnon joignable, la fenêtre est « inconnue » : mode observation, pas de fermeture.

## Identité d'une fenêtre

La clé est le **PID de l'hôte d'extensions** de la fenêtre (`process.pid` dans le compagnon). Session Dock relie déjà ce PID à la fenêtre (`window<N>\exthost\exthost.log`) et aux `claude.exe` de la fenêtre, dont il est le processus parent.

Le compagnon déclare `"extensionKind": ["ui"]` : il tourne toujours côté Windows, y compris pour un projet WSL ouvert en UNC (v1). Remote-WSL est hors v1.

## Dossier d'échange

`%LOCALAPPDATA%\session-dock\compagnon\`, créé par le premier qui en a besoin, ACL héritées du profil de l'utilisateur. Aucun port réseau, aucun canal nommé.

| Fichier | Écrit par | Lu par |
| --- | --- | --- |
| `etat-<pid>.json` | compagnon | Session Dock |
| `demande-<pid>.json` | Session Dock | compagnon |
| `reponse-<pid>.json` | compagnon | Session Dock |

**Écriture atomique** (règle commune) : fichier temporaire unique dans le même dossier (`<nom>.<aléa>.tmp`), puis renommage par-dessus la cible, repris jusqu'à 15 fois avec une attente progressive (10 ms, puis ×1,5, plafond 500 ms) si la cible est verrouillée par un lecteur. **Lecture discrète** : ignorer un fichier dont un `.tmp` voisin a moins de 2 s ; relire si le contenu n'est pas un JSON complet ; jamais de verrou exclusif tenu pendant la lecture.

## `etat-<pid>.json`

```json
{
  "version": 1,
  "pid_hote": 12345,
  "sequence": 42,
  "ecrit_le": "2026-11-29T00:00:00.000Z",
  "vscode": "1.143.1",
  "compagnon": "0.1.0",
  "dossiers": ["C:\\Projets\\exemple", "\\\\wsl.localhost\\Debian\\home\\dev\\projet"],
  "focalisee": false,
  "documents_modifies": 0,
  "sans_titre_non_vides": 0,
  "terminaux": { "total": 2, "commande_en_cours": 0, "sans_integration_shell": 0, "anterieurs_activation": 0 },
  "taches": 0,
  "debogage": false,
  "verdict": "repos",
  "causes": []
}
```

- `sequence` croît à chaque écriture ; `ecrit_le` en UTC ISO 8601 avec millisecondes.
- `dossiers` : `workspaceFolders[].uri.fsPath`, dans l'ordre ; tableau vide pour une fenêtre sans dossier.
- `documents_modifies` : documents texte et notebooks `isDirty`, hors sans-titre.
- `sans_titre_non_vides` : documents `untitled` dont le texte n'est pas vide.
- `terminaux.commande_en_cours` : terminaux avec intégration shell dont une exécution a commencé sans être finie (`onDidStartTerminalShellExecution` / `onDidEndTerminalShellExecution`).
- `terminaux.sans_integration_shell` : terminaux vivants (sans `exitStatus`) dont `shellIntegration` est absente au moment du calcul (après un délai de grâce de 5 s depuis leur ouverture) : leur activité est **inconnue**.
- `terminaux.anterieurs_activation` (ajout du 2026-11-29, rétrocompatible) : terminaux qui existaient déjà quand le compagnon s'est activé (rechargement de fenêtre, terminaux persistants rétablis, installation à chaud) et sur lesquels aucun début ni aucune fin d'exécution shell n'a encore été observé : une commande lancée avant l'activation serait invisible, leur activité est donc **inconnue**. Un terminal sort de ce compte dès qu'un début ou une fin d'exécution y est observé.
- `taches` : `tasks.taskExecutions.length`.
- `debogage` : une session de débogage est active.
- **`verdict`** :
  - `repos` : tous les compteurs à 0 et `debogage` faux ;
  - `occupe` : au moins un document modifié, un sans-titre non vide, une commande en cours, une tâche ou un débogage ;
  - `inconnu` : dès qu'un terminal est sans intégration shell (y compris pendant le délai de grâce de 5 s depuis son ouverture) ou antérieur à l'activation, ou que l'état n'a pas pu être calculé ;
  - **priorité** : une fenêtre à la fois occupée et inconnue est classée `occupe` ; les causes listent les deux. Les deux verdicts mènent au refus.
- Un lecteur ignore les champs qu'il ne connaît pas.
- `causes` : phrases courtes en français, sans nom de fichier ni contenu (« 2 documents modifiés », « 1 terminal sans intégration shell (activité inconnue) »).
- **Rafraîchissement** : à chaque événement utile (modification ou enregistrement de document, ouverture ou fermeture de document, de terminal, début ou fin d'exécution shell, début ou fin de tâche ou de débogage, focus), regroupé sur 250 ms ; plus un **battement** toutes les 10 s.
- **Fraîcheur, côté Session Dock** : un état dont `ecrit_le` a plus de 30 s, dont `pid_hote` n'est plus vivant, ou dont `version` n'est pas 1, vaut `inconnu`.
- À la désactivation de l'extension (fermeture de la fenêtre), le compagnon supprime son `etat-<pid>.json` et son `demande-<pid>.json` éventuel ; Session Dock supprime à la lecture un état dont le PID est mort.

## `demande-<pid>.json`

```json
{
  "version": 1,
  "action": "fermer",
  "jeton": "5f0c2d1e-7a3b-4c9e-9d2a-1b6e8f4a2c71",
  "demande_le": "2026-11-29T00:00:05.000Z",
  "pid_hote": 12345,
  "sessions_claude": [{ "pid": 23456, "session_id": "1104bd32-9575-4723-a257-ace5e130eca1" }]
}
```

- `action` : seule valeur admise en v1, `fermer`. Toute autre valeur → refus `action inconnue`.
- `jeton` : UUID v4 propre à la demande ; repris dans la réponse.
- Le compagnon ignore et supprime une demande dont `pid_hote` n'est pas le sien, dont `demande_le` a plus de 10 s, ou dont `demande_le` est dans le futur de plus de 2 s (horloge incohérente).
- Une demande dont `version` n'est pas 1 reçoit un refus (`version de protocole inconnue`).
- Pour chaque session listée, un `sessions/<pid>.json` dont le `sessionId` diffère du `session_id` demandé vaut refus (la session a changé depuis la lecture de Session Dock).
- `sessions_claude` : les sessions de Claude que Session Dock a vues au repos dans cette fenêtre.

**Traitement par le compagnon**, dans cet ordre, sans attente entre les étapes :
1. recalculer l'état complet de la fenêtre ;
2. relire `~/.claude/sessions/<pid>.json` de chaque session listée : `status` doit valoir `idle` ; fichier absent, illisible ou autre valeur → refus ;
3. si le verdict est `repos` et toutes les sessions sont `idle` : écrire la réponse `fermeture`, puis exécuter la commande `workbench.action.closeWindow` ;
4. sinon : écrire la réponse `refus` avec les causes, et ne rien fermer.

## `reponse-<pid>.json`

```json
{
  "version": 1,
  "jeton": "5f0c2d1e-7a3b-4c9e-9d2a-1b6e8f4a2c71",
  "repondu_le": "2026-11-29T00:00:05.120Z",
  "resultat": "fermeture",
  "causes": []
}
```

- `resultat` : `fermeture` (la commande de fermeture va être exécutée) ou `refus`.
- **Vérification, côté Session Dock** : après `fermeture`, le PID de l'hôte d'extensions doit avoir disparu en 30 s au plus, et les autres fenêtres doivent être intactes (mêmes PID d'hôtes). Sinon : « fermeture non confirmée », affichée et journalisée. Pas de réponse en 5 s → « compagnon muet », rien n'est retenté automatiquement.
- Session Dock supprime `reponse-<pid>.json` après l'avoir lue.

## Sécurité

- Aucun secret, aucun nom de fichier ouvert, aucun contenu de document ni de terminal dans ces fichiers.
- Le compagnon n'exécute aucune autre commande que `workbench.action.closeWindow`, et seulement pour une demande valide.
- Session Dock ne lit jamais `~/.claude/.credentials.json`, `~/.claude/ide/*.lock` ni `auth.json`.

## Activation de la fermeture automatique

Deux niveaux, réglage `fermeture_automatique` de Session Dock :
- `false` (**défaut**) : Session Dock affiche le verdict et ses causes ; le bouton « Fermer » n'existe que sur une fenêtre au verdict `repos` dont toutes les sessions sont `idle`, une fenêtre à la fois, sur clic de l'utilisateur, et passe par ce protocole (le compagnon revérifie) ;
- `true` : en plus, l'action groupée « Fermer les fenêtres au repos » envoie les demandes une par une et attend chaque vérification avant la suivante.

## Historique

- 2026-11-29 — version 1.
- 2026-11-29 — compléments rétrocompatibles : `terminaux.anterieurs_activation` (commande lancée avant l'activation invisible → inconnu), priorité `occupe` sur `inconnu`, délai de grâce compté inconnu, demande à version inconnue → refus, demande datée du futur → ignorée, `sessionId` changé → refus.
