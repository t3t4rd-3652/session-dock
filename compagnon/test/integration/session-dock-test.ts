// Script des tests d'intégration : instance VS Code ISOLÉE (exécutable téléchargé, --user-data-dir et
// --extensions-dir jetables), scénarios de suite.ts, puis fermeture demandée de l'extérieur comme le ferait
// Session Dock, et disparition du PID de l'hôte d'extensions vérifiée en 30 s au plus.
//
// Variables :
//   COMPAGNON_TEST_TMP      racine des fichiers de test (défaut : dossier temporaire du système)
//   COMPAGNON_VSCODE_VERSION version de VS Code téléchargée (défaut : 1.143.1)
//
// Jamais `code` ni `code.cmd`, jamais le VS Code installé ; arrêt de secours par PID exact
// du seul processus lancé ici.

import { ChildProcess, spawn, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { downloadAndUnzipVSCode } from '@vscode/test-electron';
import { ecrireAtomique } from '../../src/ecriture';

const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));
const VERSION = process.env.COMPAGNON_VSCODE_VERSION || '1.143.1';
const RACINE = process.env.COMPAGNON_TEST_TMP && process.env.COMPAGNON_TEST_TMP.trim() !== '' ? process.env.COMPAGNON_TEST_TMP : os.tmpdir();
const COMPAGNON = path.resolve(__dirname, '..', '..', '..');
const SUITE = path.join(__dirname, 'suite.js');

function vivant(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return (e as NodeJS.ErrnoException).code === 'EPERM';
  }
}

function envIsole(extra: Record<string, string>): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const [k, v] of Object.entries(process.env)) {
    // Hérité de la session (VS Code, Claude Code) : ferait parler l'instance de test à l'instance réelle,
    // ou tourner Code.exe en simple Node.
    if (/^(VSCODE_|ELECTRON_|CLAUDE|ANTHROPIC_)/i.test(k)) continue;
    env[k] = v;
  }
  return { ...env, ...extra };
}

function ecrireJson(f: string, o: unknown): void {
  fs.mkdirSync(path.dirname(f), { recursive: true });
  fs.writeFileSync(f, JSON.stringify(o, null, 2), 'utf8');
}

async function principal(): Promise<number> {
  const horodate = new Date().toISOString().replace(/[:.]/g, '-');
  const travail = path.join(RACINE, `integration-${horodate}`);
  const ud = path.join(travail, 'user-data');
  const ext = path.join(travail, 'extensions');
  const echange = path.join(travail, 'echange');
  const sessions = path.join(travail, 'sessions');
  const signaux = path.join(travail, 'signaux');
  const espace = path.join(travail, 'espace');
  const journal = path.join(travail, 'journal.jsonl');
  for (const d of [ud, ext, echange, sessions, signaux, espace]) fs.mkdirSync(d, { recursive: true });
  console.log(`dossier de l'essai : ${travail}`);

  // Sessions de Claude synthétiques.
  ecrireJson(path.join(sessions, '11111.json'), { pid: 11111, sessionId: 'it-idle', status: 'idle' });
  ecrireJson(path.join(sessions, '22222.json'), { pid: 22222, sessionId: 'it-busy', status: 'busy' });
  ecrireJson(path.join(sessions, '33333.json'), { pid: 33333, sessionId: 'it-waiting', status: 'waiting' });

  // Espace de travail de test.
  fs.writeFileSync(path.join(espace, 'a.txt'), 'contenu initial\n', 'utf8');
  ecrireJson(path.join(espace, '.vscode', 'tasks.json'), {
    version: '2.0.0',
    tasks: [
      {
        label: 'attente-compagnon',
        type: 'process',
        command: 'cmd.exe',
        args: ['/d', '/c', 'ping -n 60 127.0.0.1 > nul'],
        problemMatcher: [],
      },
    ],
  });

  // Profil isolé.
  ecrireJson(path.join(ud, 'User', 'settings.json'), {
    'telemetry.telemetryLevel': 'off',
    'update.mode': 'none',
    'extensions.autoUpdate': false,
    'extensions.autoCheckUpdates': false,
    'security.workspace.trust.enabled': false,
    'workbench.startupEditor': 'none',
    'window.restoreWindows': 'none',
    'terminal.integrated.shellIntegration.enabled': true,
    'terminal.integrated.enablePersistentSessions': true,
    'terminal.integrated.confirmOnExit': 'never',
    'terminal.integrated.confirmOnKill': 'never',
    'files.hotExit': 'off',
    'git.enabled': false,
  });

  // Extension pilote de test : exécute suite.js à chaque activation (avant et après le rechargement).
  const pilote = path.join(travail, 'pilote');
  ecrireJson(path.join(pilote, 'package.json'), {
    name: 'pilote-compagnon',
    publisher: 'test',
    version: '0.0.1',
    engines: { vscode: '^1.93.0' },
    activationEvents: ['*'],
    main: './index.js',
  });
  fs.writeFileSync(
    path.join(pilote, 'index.js'),
    `const s = require(${JSON.stringify(SUITE)});\n` +
      'exports.activate = () => { s.run().catch(() => undefined); };\nexports.deactivate = () => undefined;\n',
    'utf8',
  );

  const cache = path.join(RACINE, 'vscode-test-cache');
  const t0 = Date.now();
  const exe = await downloadAndUnzipVSCode({ version: VERSION, cachePath: cache });
  console.log(`VS Code de test : ${exe} (${VERSION}, prêt en ${Date.now() - t0} ms)`);

  const args = [
    espace,
    '--user-data-dir',
    ud,
    '--extensions-dir',
    ext,
    `--extensionDevelopmentPath=${COMPAGNON}`,
    `--extensionDevelopmentPath=${pilote}`,
    '--new-window',
    '--skip-welcome',
    '--skip-release-notes',
    '--disable-workspace-trust',
    '--disable-telemetry',
  ];
  const sortie = fs.openSync(path.join(travail, 'vscode-sortie.log'), 'a');
  const enfant: ChildProcess = spawn(exe, args, {
    env: envIsole({
      SESSION_DOCK_COMPAGNON_ECHANGE: echange,
      SESSION_DOCK_COMPAGNON_SESSIONS: sessions,
      COMPAGNON_IT_JOURNAL: journal,
      COMPAGNON_IT_SIGNAUX: signaux,
      COMPAGNON_IT_ESPACE: espace,
    }),
    stdio: ['ignore', sortie, sortie],
    windowsHide: false,
  });
  const pidPrincipal = enfant.pid!;
  let codeSortie: number | null = null;
  enfant.on('exit', (c) => (codeSortie = c ?? -1));
  console.log(`PID principal lancé : ${pidPrincipal}`);

  const bilan: string[] = [];
  let ok = true;
  const arretSecours = () => {
    if (vivant(pidPrincipal)) {
      console.log(`arrêt de secours du PID lancé ${pidPrincipal}`);
      spawnSync('taskkill', ['/PID', String(pidPrincipal), '/T', '/F'], { stdio: 'inherit' });
    }
  };

  try {
    // Attente de la fin des scénarios internes (signal pret-fermeture ou echec), 5 min au plus.
    const tSc = Date.now();
    let pret: { pid_hote: number } | undefined;
    while (Date.now() - tSc < 300_000) {
      if (fs.existsSync(path.join(signaux, 'echec.json'))) break;
      if (fs.existsSync(path.join(signaux, 'pret-fermeture.json'))) {
        pret = JSON.parse(fs.readFileSync(path.join(signaux, 'pret-fermeture.json'), 'utf8'));
        break;
      }
      if (codeSortie !== null) break;
      await pause(200);
    }

    if (!pret) {
      ok = false;
      bilan.push('scénarios internes en échec ou interrompus');
    } else {
      const pidHote = pret.pid_hote;
      const fEtat = path.join(echange, `etat-${pidHote}.json`);
      const etat = JSON.parse(fs.readFileSync(fEtat, 'utf8'));
      console.log(`hôte d'extensions ${pidHote} vivant : ${vivant(pidHote)} ; verdict publié : ${etat.verdict}`);

      // Fermeture demandée de l'extérieur, exactement comme Session Dock.
      const jeton = randomUUID();
      await ecrireAtomique(
        path.join(echange, `demande-${pidHote}.json`),
        JSON.stringify({
          version: 1,
          action: 'fermer',
          jeton,
          demande_le: new Date().toISOString(),
          pid_hote: pidHote,
          sessions_claude: [{ pid: 11111, session_id: 'it-idle' }],
        }),
      );
      const tD = Date.now();
      let reponse: { jeton: string; resultat: string; causes: string[] } | undefined;
      while (Date.now() - tD < 5000) {
        try {
          const r = JSON.parse(fs.readFileSync(path.join(echange, `reponse-${pidHote}.json`), 'utf8'));
          if (r.jeton === jeton) {
            reponse = r;
            break;
          }
        } catch {
          /* pas encore */
        }
        await pause(50);
      }
      const delaiReponse = Date.now() - tD;
      console.log(`réponse en ${delaiReponse} ms : ${JSON.stringify(reponse)}`);
      if (reponse?.resultat !== 'fermeture') {
        ok = false;
        bilan.push('fenêtre propre et session idle : pas de réponse fermeture');
      } else {
        const tF = Date.now();
        while (vivant(pidHote) && Date.now() - tF < 30_000) await pause(100);
        const disparu = !vivant(pidHote);
        const duree = Date.now() - tF;
        console.log(`PID de l'hôte d'extensions ${pidHote} disparu : ${disparu} (${duree} ms après la réponse)`);
        if (!disparu) {
          ok = false;
          bilan.push(`hôte d'extensions ${pidHote} encore vivant après 30 s`);
        } else {
          bilan.push(`fenêtre propre et session idle → fermeture, hôte d'extensions disparu en ${duree} ms`);
        }
        console.log(`etat-${pidHote}.json supprimé à la désactivation : ${!fs.existsSync(fEtat)}`);
        console.log(`reponse-${pidHote}.json conservé pour Session Dock : ${fs.existsSync(path.join(echange, `reponse-${pidHote}.json`))}`);
      }
    }

    // Fin du processus principal lancé ici.
    const tP = Date.now();
    while (vivant(pidPrincipal) && Date.now() - tP < 30_000) await pause(200);
    console.log(`processus principal ${pidPrincipal} terminé : ${!vivant(pidPrincipal)} (code ${codeSortie})`);
  } finally {
    arretSecours();
    fs.closeSync(sortie);
  }

  // Journal complet des scénarios internes.
  console.log('\n===== journal des scénarios (instance isolée) =====');
  const lignes = fs.existsSync(journal) ? fs.readFileSync(journal, 'utf8').trim().split('\n').filter(Boolean) : [];
  let internesOk = lignes.length > 0;
  for (const l of lignes) {
    const e = JSON.parse(l);
    if (e.ok === false) internesOk = false;
    console.log(`${e.ok === false ? 'ÉCHEC' : 'ok   '} ${e.scenario}`);
    console.log(`      ${JSON.stringify(Object.fromEntries(Object.entries(e).filter(([k]) => !['scenario', 'ok', 't'].includes(k))))}`);
  }
  if (!internesOk) ok = false;
  console.log('\n===== bilan =====');
  for (const b of bilan) console.log(`- ${b}`);
  console.log(ok ? 'INTÉGRATION : VERT' : 'INTÉGRATION : ROUGE');
  return ok ? 0 : 1;
}

principal().then(
  (c) => process.exit(c),
  (e) => {
    console.error(e);
    process.exit(2);
  },
);
