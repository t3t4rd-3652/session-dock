// Scénarios d'intégration, exécutés DANS l'instance VS Code isolée par une extension pilote de test
// (créée par session-dock-test.ts, jamais empaquetée). Pas de --extensionTestsPath : en mode test, un rechargement
// de fenêtre arrête l'instance, alors que la phase 2 a besoin d'un rechargement réel.
// Le script de test (session-dock-test.ts) prépare les dossiers et vérifie la fermeture finale de l'extérieur.
// Les demandes passent par les vrais fichiers du dossier d'échange, comme le ferait Session Dock.

import { randomUUID } from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';
import { ecrireAtomique } from '../../src/ecriture';

interface Etat {
  pid_hote: number;
  sequence: number;
  verdict: string;
  causes: string[];
  documents_modifies: number;
  sans_titre_non_vides: number;
  terminaux: { total: number; commande_en_cours: number; sans_integration_shell: number; anterieurs_activation: number };
  taches: number;
  debogage: boolean;
}
interface Reponse {
  version: number;
  jeton: string;
  resultat: string;
  causes: string[];
}

const ECHANGE = process.env.SESSION_DOCK_COMPAGNON_ECHANGE ?? '';
const JOURNAL = process.env.COMPAGNON_IT_JOURNAL ?? '';
const SIGNAUX = process.env.COMPAGNON_IT_SIGNAUX ?? '';
const ESPACE = process.env.COMPAGNON_IT_ESPACE ?? '';
const PID = process.pid;
const S_IDLE = { pid: 11111, session_id: 'it-idle' };
const S_BUSY = { pid: 22222, session_id: 'it-busy' };
const S_WAITING = { pid: 33333, session_id: 'it-waiting' };
const S_ABSENTE = { pid: 44444, session_id: 'it-absente' };

const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));
let echecs = 0;

function noter(entree: Record<string, unknown>): void {
  const ligne = JSON.stringify({ t: new Date().toISOString(), ...entree });
  fs.appendFileSync(JOURNAL, ligne + '\n', 'utf8');
  console.log(`[it] ${ligne}`);
}

function lireEtat(): Etat | undefined {
  try {
    return JSON.parse(fs.readFileSync(path.join(ECHANGE, `etat-${PID}.json`), 'utf8')) as Etat;
  } catch {
    return undefined;
  }
}

async function attendreEtat(pred: (e: Etat) => boolean, delaiMs: number): Promise<Etat | undefined> {
  const t0 = Date.now();
  let e: Etat | undefined;
  while (Date.now() - t0 < delaiMs) {
    e = lireEtat();
    if (e && pred(e)) return e;
    await pause(100);
  }
  return undefined;
}

const resumeEtat = (e: Etat | undefined) =>
  e && {
    sequence: e.sequence,
    verdict: e.verdict,
    causes: e.causes,
    documents_modifies: e.documents_modifies,
    sans_titre_non_vides: e.sans_titre_non_vides,
    terminaux: e.terminaux,
    taches: e.taches,
    debogage: e.debogage,
  };

/** Écrit une demande comme Session Dock, attend la réponse (5 s au plus) et la supprime après lecture. */
async function demander(
  sessions: { pid: number; session_id: string }[],
  modif: Record<string, unknown> = {},
  delaiMs = 5000,
): Promise<{ reponse: Reponse | undefined; jeton: string; demandeRestante: boolean }> {
  const jeton = (modif.jeton as string | undefined) ?? randomUUID();
  const demande = {
    version: 1,
    action: 'fermer',
    jeton,
    demande_le: new Date().toISOString(),
    pid_hote: PID,
    sessions_claude: sessions,
    ...modif,
  };
  const fr = path.join(ECHANGE, `reponse-${PID}.json`);
  const fd = path.join(ECHANGE, `demande-${PID}.json`);
  fs.rmSync(fr, { force: true });
  await ecrireAtomique(fd, JSON.stringify(demande));
  const t0 = Date.now();
  let reponse: Reponse | undefined;
  while (Date.now() - t0 < delaiMs) {
    try {
      const r = JSON.parse(fs.readFileSync(fr, 'utf8')) as Reponse;
      if (r.jeton === jeton) {
        reponse = r;
        break;
      }
    } catch {
      /* pas encore */
    }
    await pause(50);
  }
  await pause(100);
  const demandeRestante = fs.existsSync(fd);
  fs.rmSync(fr, { force: true });
  return { reponse, jeton, demandeRestante };
}

function verifier(scenario: string, ok: boolean, details: Record<string, unknown>): void {
  if (!ok) echecs += 1;
  noter({ scenario, ok, ...details });
}

async function scenarioRefus(
  scenario: string,
  verdictAttendu: string,
  pred: (e: Etat) => boolean,
  sessions = [S_IDLE],
): Promise<void> {
  const e = await attendreEtat((x) => x.verdict === verdictAttendu && pred(x), 15000);
  const { reponse } = await demander(sessions);
  verifier(scenario, e !== undefined && reponse?.resultat === 'refus' && (reponse?.causes.length ?? 0) > 0, {
    attendu: `${verdictAttendu} et refus`,
    etat: resumeEtat(e ?? lireEtat()),
    reponse,
  });
}

async function revenirAuRepos(scenario: string): Promise<void> {
  const e = await attendreEtat((x) => x.verdict === 'repos', 20000);
  if (!e) {
    noter({ scenario: `${scenario} : retour au repos`, ok: false, etat: resumeEtat(lireEtat()) });
    throw new Error(`pas de retour au repos après ${scenario}`);
  }
}

async function fermerTerminaux(): Promise<void> {
  for (const t of [...vscode.window.terminals]) t.dispose();
  const t0 = Date.now();
  while (vscode.window.terminals.length > 0 && Date.now() - t0 < 10000) await pause(100);
}

async function terminalAvecIntegration(nom: string, shellPath: string, delaiMs: number): Promise<vscode.Terminal | undefined> {
  const t = vscode.window.createTerminal({ name: nom, shellPath });
  t.show();
  const t0 = Date.now();
  while (t.shellIntegration === undefined && Date.now() - t0 < delaiMs) await pause(100);
  if (t.shellIntegration) return t;
  t.dispose();
  return undefined;
}

/** Phase 2, après rechargement : terminal antérieur à l'activation, puis fermeture demandée de l'extérieur. */
async function phase2(p: { pid_hote_phase1: number; echecs: number; lance_le: number; pid_shell?: number }): Promise<void> {
  echecs = p.echecs;
  const ext = vscode.extensions.getExtension('t3t4rd.session-dock-companion');
  const t0 = Date.now();
  while (ext && !ext.isActive && Date.now() - t0 < 30000) await pause(100);
  verifier('rechargement : ancien état supprimé à la désactivation, nouvel hôte actif', !!ext?.isActive && PID !== p.pid_hote_phase1 && !fs.existsSync(path.join(ECHANGE, `etat-${p.pid_hote_phase1}.json`)), {
    ancien_pid: p.pid_hote_phase1,
    nouveau_pid: PID,
    terminaux_a_l_activation: vscode.window.terminals.length,
  });

  // Le terminal rétabli existait avant le compagnon : sa commande (Start-Sleep) est invisible → inconnu et refus.
  await scenarioRefus(
    'terminal ouvert avant le compagnon (Start-Sleep -Seconds 30 lancé avant le rechargement) → inconnu et refus',
    'inconnu',
    (x) => x.terminaux.anterieurs_activation >= 1,
  );

  // Le même processus shell doit avoir survécu au rechargement (sinon la commande n'existe plus).
  const tp = vscode.window.terminals[0];
  const pidShell = tp ? await tp.processId : undefined;
  verifier('même shell avant et après le rechargement (Start-Sleep toujours en cours)', pidShell !== undefined && pidShell === p.pid_shell, {
    pid_shell_phase1: p.pid_shell,
    pid_shell_phase2: pidShell,
  });
  if (!tp) {
    verifier('terminal antérieur redevenu normal après une commande observée', false, { erreur: 'terminal non rétabli' });
  } else {
    // a) Sans rien envoyer : la fin du Start-Sleep, si elle est observée, fait sortir le terminal du compte.
    const reste = Math.max(0, 30000 - (Date.now() - p.lance_le));
    const ea = await attendreEtat((x) => x.terminaux.anterieurs_activation === 0, reste + 8000);
    const ecoule = Date.now() - p.lance_le;
    noter({
      scenario: 'observation : fin du Start-Sleep lancé avant le rechargement',
      ok: true,
      vue: ea !== undefined,
      ms_depuis_lancement: ecoule,
      etat: resumeEtat(ea ?? lireEtat()),
    });
    // b) Sinon, une commande observée (début puis fin) sur ce terminal le fait sortir du compte.
    if (!ea) {
      if (tp.shellIntegration) tp.shellIntegration.executeCommand('Write-Output fin-compagnon');
      else tp.sendText('Write-Output fin-compagnon');
    }
    const en = await attendreEtat((x) => x.terminaux.anterieurs_activation === 0 && x.verdict === 'repos', 20000);
    verifier('terminal antérieur redevenu normal après une commande observée → repos', en !== undefined && en.terminaux.total >= 1 && ecoule >= 28000, {
      integration: !!tp.shellIntegration,
      ms_depuis_lancement: Date.now() - p.lance_le,
      etat: resumeEtat(en ?? lireEtat()),
    });
  }
  await fermerTerminaux();

  // Fenêtre propre : la fermeture est demandée de l'extérieur par le script de test.
  const ef = await attendreEtat((x) => x.verdict === 'repos', 10000);
  noter({ scenario: 'prêt pour la fermeture', ok: ef !== undefined, echecs, etat: resumeEtat(ef) });
  fs.writeFileSync(path.join(SIGNAUX, echecs === 0 && ef ? 'pret-fermeture.json' : 'echec.json'), JSON.stringify({ pid_hote: PID, echecs }));
  if (echecs !== 0 || !ef) throw new Error(`${echecs} scénario(s) en échec`);
  // Attente sans fin : seule la fermeture par le compagnon doit terminer cette instance.
  await new Promise<void>(() => undefined);
}

export async function run(): Promise<void> {
  try {
    noter({ scenario: 'début', pid_hote: PID, vscode: vscode.version });
    const fPhase = path.join(SIGNAUX, 'phase2.json');
    if (fs.existsSync(fPhase)) {
      await phase2(JSON.parse(fs.readFileSync(fPhase, 'utf8')));
      return;
    }

    // 0. Activation naturelle (onStartupFinished), sans appel à activate().
    const ext = vscode.extensions.getExtension('t3t4rd.session-dock-companion');
    let t0 = Date.now();
    while (ext && !ext.isActive && Date.now() - t0 < 30000) await pause(100);
    const e0 = await attendreEtat((x) => x.verdict === 'repos', 15000);
    verifier('activation onStartupFinished et état repos publié', !!ext?.isActive && e0 !== undefined && e0.pid_hote === PID, {
      actif: ext?.isActive,
      extensionKind: ext?.extensionKind,
      etat: resumeEtat(e0 ?? lireEtat()),
    });
    if (!e0) throw new Error('compagnon inactif');

    // 1. Document modifié.
    const doc = await vscode.workspace.openTextDocument(path.join(ESPACE, 'a.txt'));
    const ed = await vscode.window.showTextDocument(doc);
    await ed.edit((b) => b.insert(new vscode.Position(0, 0), 'modification '));
    await scenarioRefus('document modifié → occupe et refus', 'occupe', (x) => x.documents_modifies >= 1);
    await vscode.commands.executeCommand('workbench.action.files.revert');
    await vscode.commands.executeCommand('workbench.action.closeAllEditors');
    await revenirAuRepos('document modifié');

    // 2. Onglet sans titre avec du texte.
    const st = await vscode.workspace.openTextDocument({ content: 'du texte non enregistré' });
    await vscode.window.showTextDocument(st);
    await scenarioRefus('sans-titre avec du texte → occupe et refus', 'occupe', (x) => x.sans_titre_non_vides >= 1);
    await vscode.commands.executeCommand('workbench.action.revertAndCloseActiveEditor');
    await vscode.commands.executeCommand('workbench.action.closeAllEditors');
    await revenirAuRepos('sans-titre');

    // 3. Terminal PowerShell avec intégration shell qui exécute Start-Sleep -Seconds 20.
    let shell = 'pwsh.exe';
    let term = await terminalAvecIntegration('it-pwsh', shell, 20000);
    if (!term) {
      noter({ scenario: 'pwsh sans intégration shell : repli sur powershell.exe', ok: true });
      shell = 'powershell.exe';
      term = await terminalAvecIntegration('it-powershell', shell, 20000);
    }
    if (!term) {
      verifier('terminal PowerShell → occupe et refus', false, { erreur: 'aucune intégration shell obtenue' });
    } else {
      term.shellIntegration!.executeCommand('Start-Sleep -Seconds 20');
      await scenarioRefus(`terminal ${shell} « Start-Sleep -Seconds 20 » → occupe et refus`, 'occupe', (x) => x.terminaux.commande_en_cours >= 1);
    }
    await fermerTerminaux();
    await revenirAuRepos('terminal PowerShell');

    // 4. Terminal cmd.exe (sans intégration shell) : refus pendant la grâce, puis inconnu après 5 s.
    const cmd = vscode.window.createTerminal({ name: 'it-cmd', shellPath: 'cmd.exe' });
    cmd.show();
    await pause(500);
    const pendantGrace = await demander([S_IDLE]);
    verifier('cmd.exe dans sa grâce de 5 s → refus', pendantGrace.reponse?.resultat === 'refus', {
      reponse: pendantGrace.reponse,
      etat: resumeEtat(lireEtat()),
    });
    await scenarioRefus('terminal cmd.exe → inconnu et refus', 'inconnu', (x) => x.terminaux.sans_integration_shell >= 1);
    await fermerTerminaux();
    await revenirAuRepos('cmd.exe');

    // 5. Tâche en cours (tasks.json de l'espace de test).
    const taches = await vscode.tasks.fetchTasks();
    const tache = taches.find((x) => x.name === 'attente-compagnon');
    if (!tache) {
      verifier('tâche en cours → occupe et refus', false, { erreur: 'tâche introuvable', taches: taches.map((x) => x.name) });
    } else {
      const exec = await vscode.tasks.executeTask(tache);
      await scenarioRefus('tâche en cours → occupe et refus', 'occupe', (x) => x.taches >= 1);
      const fin = new Promise<void>((r) => {
        const d = vscode.tasks.onDidEndTask((ev) => {
          if (ev.execution === exec) {
            d.dispose();
            r();
          }
        });
      });
      exec.terminate();
      await Promise.race([fin, pause(10000)]);
      await pause(800);
      // Observation : état laissé par le terminal d'une tâche finie, avant de le fermer.
      noter({
        scenario: 'observation : après la fin de la tâche, terminal encore ouvert',
        ok: true,
        terminaux: vscode.window.terminals.map((t) => ({ exitStatus: t.exitStatus?.code ?? null, integration: !!t.shellIntegration })),
        etat: resumeEtat(lireEtat()),
      });
    }
    await fermerTerminaux();
    await revenirAuRepos('tâche');

    // 6. Sessions de Claude synthétiques non idle (fenêtre au repos).
    for (const [nom, s] of [
      ['busy', [S_BUSY]],
      ['waiting', [S_WAITING]],
      ['absente', [S_ABSENTE]],
      ['idle + waiting', [S_IDLE, S_WAITING]],
    ] as const) {
      const { reponse } = await demander([...s]);
      verifier(`session synthétique ${nom} → refus`, reponse?.resultat === 'refus' && (reponse?.causes.length ?? 0) > 0, { reponse });
    }

    // 7. Validation des demandes, fenêtre au repos et session idle : une erreur ici fermerait la fenêtre.
    const perimee = await demander([S_IDLE], { demande_le: new Date(Date.now() - 15000).toISOString() }, 2500);
    verifier('demande périmée (15 s) → ignorée, supprimée, sans réponse', !perimee.reponse && !perimee.demandeRestante, perimee);
    const autrePid = await demander([S_IDLE], { pid_hote: PID + 100000 }, 2500);
    verifier('demande pour un autre PID → ignorée, supprimée, sans réponse', !autrePid.reponse && !autrePid.demandeRestante, autrePid);
    const inconnue = await demander([S_IDLE], { action: 'redemarrer' });
    verifier(
      'action inconnue → refus « action inconnue »',
      inconnue.reponse?.resultat === 'refus' && inconnue.reponse.causes.includes('action inconnue'),
      inconnue,
    );
    const premier = await demander([S_BUSY]);
    const repris = await demander([S_IDLE], { jeton: premier.jeton }, 2500);
    verifier('jeton repris (fenêtre au repos, session idle) → ignoré, aucune fermeture', premier.reponse?.resultat === 'refus' && !repris.reponse && !repris.demandeRestante, {
      premier: premier.reponse,
      repris,
    });

    // 8. Préparation du terminal antérieur à l'activation : commande lancée, puis rechargement de la fenêtre.
    //    Le terminal persistant survit au rechargement ; le nouvel hôte d'extensions reprend en phase 2.
    let tp = await terminalAvecIntegration('it-anterieur', 'pwsh.exe', 20000);
    if (!tp) tp = await terminalAvecIntegration('it-anterieur', 'powershell.exe', 20000);
    if (!tp) throw new Error('aucun terminal PowerShell avec intégration shell pour la phase 2');
    tp.shellIntegration!.executeCommand('Start-Sleep -Seconds 30');
    const ep = await attendreEtat((x) => x.terminaux.commande_en_cours >= 1, 10000);
    noter({ scenario: 'phase 1 finie : Start-Sleep -Seconds 30 lancé, rechargement de la fenêtre', ok: ep !== undefined, etat: resumeEtat(ep) });
    if (!ep) echecs += 1;
    const pidShell = await tp.processId;
    fs.writeFileSync(path.join(SIGNAUX, 'phase2.json'), JSON.stringify({ pid_hote_phase1: PID, echecs, lance_le: Date.now(), pid_shell: pidShell }));
    // La promesse est annulée par le rechargement lui-même : ce n'est pas un échec.
    void vscode.commands.executeCommand('workbench.action.reloadWindow').then(undefined, () => undefined);
    await new Promise<void>(() => undefined);
  } catch (e) {
    noter({ scenario: 'erreur', ok: false, message: (e as Error).message });
    fs.writeFileSync(path.join(SIGNAUX, 'echec.json'), JSON.stringify({ pid_hote: PID, message: (e as Error).message }));
    throw e;
  }
}
