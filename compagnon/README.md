# Session Dock Companion (extension VS Code)

Extension `t3t4rd.session-dock-companion`, version 0.1.0. Une instance tourne dans chaque fenêtre VS Code.

- Elle publie l'état de repos de sa fenêtre pour Session Dock.
- Elle **ferme elle-même sa fenêtre** quand Session Dock le demande, après une dernière vérification.

Le contrat est `../docs/PROTOCOLE-COMPAGNON.md` (version 1). Ce document décrit seulement la mise en œuvre et les choix laissés ouverts par le contrat.

## Garanties

- `"extensionKind": ["ui"]` : le compagnon tourne toujours côté Windows. Il s'active sur `onStartupFinished`.
- Aucun accès réseau, aucune télémétrie, aucune dépendance à l'exécution (seulement `node:fs`, `node:path`, `node:os`, `node:crypto`).
- La seule commande exécutée est `workbench.action.closeWindow`, et seulement après une demande valide. Il faut alors un état `repos` recalculé et toutes les sessions listées en `idle`.
- Fichiers lus hors du dossier d'échange : `<dossier des sessions>/<pid>.json` seulement, avec `pid` entier positif. Jamais `.credentials.json` ni `ide/*.lock`.
- Aucun nom de fichier ni contenu de document ou de terminal n'est écrit dans les fichiers d'échange. Les causes sont des phrases génériques.

## Variables d'environnement

Elles servent aux tests. Elles sont lues par l'hôte d'extensions, donc héritées du processus `Code.exe`.

| Variable | Défaut | Rôle |
| --- | --- | --- |
| `SESSION_DOCK_COMPAGNON_ECHANGE` | `%LOCALAPPDATA%\session-dock\compagnon` | dossier d'échange (`etat-`, `demande-`, `reponse-<pid>.json`) |
| `SESSION_DOCK_COMPAGNON_SESSIONS` | `~\.claude\sessions` | dossier des `<pid>.json` des sessions de Claude |
| `COMPAGNON_TEST_TMP` | dossier temporaire du système | racine des fichiers des tests unitaires et d'intégration |
| `COMPAGNON_VSCODE_VERSION` | `1.143.1` | version de VS Code téléchargée pour l'intégration |

## Structure

| Fichier | Rôle |
| --- | --- |
| `src/verdict.ts` | calcul du verdict : fonction pure |
| `src/demande.ts` | validation d'une demande : fonction pure |
| `src/ecriture.ts` | écriture atomique : temporaire unique, puis 15 renommages au plus (10 ms, ×1,5, plafond 500 ms) |
| `src/sessions.ts` | relecture de `status` des sessions listées |
| `src/noyau.ts` | publication regroupée sur 250 ms, battement de 10 s, surveillance de la demande, traitement |
| `src/releve.ts` | relevé par les API stables de VS Code (documents, terminaux, intégration shell, tâches, débogage) |
| `src/extension.ts` | activation et désactivation |

### Détection d'une demande

Deux mécanismes se complètent :
- `fs.watch` sur le dossier d'échange ;
- un sondage toutes les 500 ms, car `fs.watch` peut rater des événements sous Windows.

Une seule demande est traitée à la fois.

### Désactivation

À la désactivation, le compagnon supprime `etat-<pid>.json` et `demande-<pid>.json`, de façon synchrone.

Il **garde** `reponse-<pid>.json` : Session Dock lit la réponse `fermeture` après la disparition de la fenêtre, puis la supprime.

## Choix de mise en œuvre

Ces choix sont écrits dans le protocole (voir son « Historique »).

0. **Terminaux antérieurs à l'activation** (`terminaux.anterieurs_activation`). Un terminal présent à l'activation compte comme inconnu, avec la cause « N terminal(aux) ouvert(s) avant le compagnon (activité inconnue) ». Il sort du compte au premier début ou à la première fin d'exécution shell qui y est observé. Chaque terminal vivant compte dans une seule catégorie, dans cet ordre :
   1. commande en cours ;
   2. antérieur à l'activation ;
   3. sans intégration shell, ou encore dans sa grâce.
1. **Priorité du verdict.** Quand un état actif connu (document, commande, tâche, débogage) côtoie un terminal sans intégration shell, le verdict est `occupe`. Les deux causes sont listées. Les deux verdicts refusent la fermeture de toute façon.
2. **Délai de grâce de 5 s.** Prendre le contrat à la lettre laissait un trou : un `cmd.exe` ouvert depuis 3 s ne comptait nulle part, et la fenêtre paraissait au repos.
   - Pendant sa grâce, un tel terminal n'est pas compté dans `sans_integration_shell`.
   - Il rend pourtant le verdict `inconnu`, avec la cause « terminal en cours d'ouverture », ce qui produit un refus.
   - Un recalcul est planifié à la fin de la grâce.
3. **Validation d'une demande** (`src/demande.ts`). Une demande ignorée est supprimée sans réponse ; une demande refusée reçoit une réponse `refus`.

   | Cas | Suite donnée |
   | --- | --- |
   | `pid_hote` différent du nôtre | ignorée |
   | plus de 10 s d'âge, ou plus de 2 s d'avance d'horloge | ignorée |
   | `demande_le` illisible | ignorée |
   | jeton absent, ou pas au format UUID v4 | ignorée |
   | jeton déjà vu par cette instance (mémoire), quelle que soit la casse | ignorée |
   | `version` ≠ 1 | refus « version de protocole inconnue » |
   | `action` ≠ `fermer` | refus « action inconnue » |
   | `sessions_claude` mal formé | refus |
4. **Sessions.** Une session est refusée dans ces cas : fichier absent, JSON partiel, `status` absent ou autre que `idle`. Elle l'est aussi quand la demande porte un `session_id` et que le `sessionId` du fichier diffère, absence comprise : la session a changé depuis la lecture de Session Dock.
5. **`terminaux.total`** compte tous les terminaux de la fenêtre. Un terminal dont le processus est fini (`exitStatus` posé) ne compte ni comme actif, ni comme inconnu.

## Commandes

```powershell
npm ci
npm test                    # compilation + tests unitaires (mocha)
npm run test:integration    # VS Code 1.143.1 téléchargé et isolé (profil et extensions jetables)
npx vsce package --no-dependencies -o <dossier hors git>\session-dock-companion-0.1.0.vsix
```

### Ce que fait le test d'intégration

`test/integration/session-dock-test.ts` télécharge VS Code dans `COMPAGNON_TEST_TMP`. Il le lance avec `--user-data-dir` et `--extensions-dir` jetables, et un environnement sans les variables `VSCODE_*`, `ELECTRON_*` ni `CLAUDE*`.

Les scénarios de `test/integration/suite.ts` s'exécutent ensuite dans cette instance, et passent par les vrais fichiers d'échange. Ils ne passent pas par `--extensionTestsPath`, car en mode test un rechargement de fenêtre arrête l'instance. Une extension pilote, créée dans le dossier de l'essai et jamais empaquetée, les lance à chaque activation. Scénarios :
- document modifié ;
- onglet sans titre non vide ;
- PowerShell qui exécute `Start-Sleep -Seconds 20` ;
- `cmd.exe`, pendant sa grâce puis après ;
- tâche ;
- sessions `busy`, `waiting` et absente ;
- demandes périmée, pour un autre PID, d'action inconnue, et avec un jeton repris ;
- terminal antérieur à l'activation :
  1. `Start-Sleep -Seconds 30` est lancé, puis la fenêtre est rechargée ;
  2. après le rechargement, le même shell est retrouvé (même PID), avec le verdict `inconnu` et un refus ;
  3. la fin observée de la commande ramène la fenêtre au repos.

À la fin, le script de test joue le rôle de Session Dock :
1. il écrit la demande ;
2. il attend la réponse `fermeture` ;
3. il vérifie que le PID de l'hôte d'extensions disparaît en 30 s au plus.

Il n'utilise jamais `code` ni `code.cmd`, ni le VS Code installé. Un arrêt de secours ne vise que le PID exact qu'il a lancé.

## Installation

`scripts/installer.ps1` (à la racine du dépôt) installe le `.vsix` avec `code --install-extension`, en même temps que Session Dock.
