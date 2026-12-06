// Relevé des états de la fenêtre par les API stables de VS Code.

import * as vscode from 'vscode';
import type { Releve } from './verdict';

export const GRACE_TERMINAL_MS = 5_000;
const SCHEMA_CELLULE = 'vscode-notebook-cell';
/** Documents dont les changements ne disent rien du repos (canaux de sortie, journaux). */
const SCHEMAS_IGNORES = new Set(['output', 'vscode-scm', 'debug']);

export class Suivi implements vscode.Disposable {
  private readonly ouverture = new Map<vscode.Terminal, number>();
  private readonly executions = new Map<vscode.Terminal, Set<vscode.TerminalShellExecution>>();
  /** Terminaux existant à l'activation, sans début ni fin d'exécution observés depuis. */
  private readonly anterieurs = new Set<vscode.Terminal>();
  private readonly debogages = new Set<vscode.DebugSession>();
  private readonly minuteurs = new Set<NodeJS.Timeout>();
  private readonly abonnements: vscode.Disposable[] = [];

  constructor(private readonly signaler: () => void, private readonly maintenant: () => number = Date.now) {
    const t0 = this.maintenant();
    for (const t of vscode.window.terminals) {
      // Terminal présent à l'activation : une commande lancée avant serait invisible (protocole, anterieurs_activation).
      this.anterieurs.add(t);
      this.ouvrir(t, t0);
    }
    if (vscode.debug.activeDebugSession) this.debogages.add(vscode.debug.activeDebugSession);

    const s = this.abonnements;
    const w = vscode.workspace;
    const win = vscode.window;
    s.push(
      w.onDidChangeTextDocument((e) => {
        if (!SCHEMAS_IGNORES.has(e.document.uri.scheme)) this.signaler();
      }),
      w.onDidSaveTextDocument(() => this.signaler()),
      w.onDidOpenTextDocument(() => this.signaler()),
      w.onDidCloseTextDocument(() => this.signaler()),
      w.onDidChangeNotebookDocument(() => this.signaler()),
      w.onDidSaveNotebookDocument(() => this.signaler()),
      w.onDidOpenNotebookDocument(() => this.signaler()),
      w.onDidCloseNotebookDocument(() => this.signaler()),
      w.onDidChangeWorkspaceFolders(() => this.signaler()),
      win.onDidChangeWindowState(() => this.signaler()),
      win.onDidOpenTerminal((t) => {
        this.ouvrir(t, this.maintenant());
        this.signaler();
      }),
      win.onDidCloseTerminal((t) => {
        this.ouverture.delete(t);
        this.executions.delete(t);
        this.anterieurs.delete(t);
        this.signaler();
      }),
      win.onDidChangeTerminalState(() => this.signaler()),
      win.onDidChangeTerminalShellIntegration(() => this.signaler()),
      win.onDidStartTerminalShellExecution((e) => {
        let ens = this.executions.get(e.terminal);
        if (!ens) {
          ens = new Set();
          this.executions.set(e.terminal, ens);
        }
        ens.add(e.execution);
        this.anterieurs.delete(e.terminal);
        this.signaler();
      }),
      win.onDidEndTerminalShellExecution((e) => {
        this.executions.get(e.terminal)?.delete(e.execution);
        this.anterieurs.delete(e.terminal);
        this.signaler();
      }),
      vscode.tasks.onDidStartTask(() => this.signaler()),
      vscode.tasks.onDidEndTask(() => this.signaler()),
      vscode.tasks.onDidStartTaskProcess(() => this.signaler()),
      vscode.tasks.onDidEndTaskProcess(() => this.signaler()),
      vscode.debug.onDidStartDebugSession((d) => {
        this.debogages.add(d);
        this.signaler();
      }),
      vscode.debug.onDidTerminateDebugSession((d) => {
        this.debogages.delete(d);
        this.signaler();
      }),
      vscode.debug.onDidChangeActiveDebugSession(() => this.signaler()),
    );
  }

  private ouvrir(t: vscode.Terminal, quand: number): void {
    if (!this.ouverture.has(t)) this.ouverture.set(t, quand);
    // Recalcul à la fin du délai de grâce : le terminal passe alors « sans intégration shell » s'il en manque.
    const m = setTimeout(() => {
      this.minuteurs.delete(m);
      this.signaler();
    }, GRACE_TERMINAL_MS + 50);
    this.minuteurs.add(m);
  }

  relever(): Releve {
    const maintenant = this.maintenant();
    let documentsModifies = 0;
    let sansTitre = 0;
    for (const d of vscode.workspace.textDocuments) {
      const schema = d.uri.scheme;
      if (schema === SCHEMA_CELLULE || SCHEMAS_IGNORES.has(schema)) continue;
      if (d.isUntitled) {
        if (d.getText().length > 0) sansTitre += 1;
      } else if (d.isDirty) {
        documentsModifies += 1;
      }
    }
    for (const n of vscode.workspace.notebookDocuments) {
      if (n.isUntitled) {
        if (n.getCells().some((c) => c.document.getText().length > 0)) sansTitre += 1;
      } else if (n.isDirty) {
        documentsModifies += 1;
      }
    }

    const terminaux = vscode.window.terminals;
    let enCours = 0;
    let sansIntegration = 0;
    let enGrace = 0;
    let anterieurs = 0;
    // Chaque terminal vivant compte dans une seule catégorie, dans cet ordre.
    for (const t of terminaux) {
      if (t.exitStatus !== undefined) continue; // terminal dont le processus est fini
      if ((this.executions.get(t)?.size ?? 0) > 0) {
        enCours += 1;
        continue;
      }
      if (this.anterieurs.has(t)) {
        anterieurs += 1;
        continue;
      }
      if (t.shellIntegration === undefined) {
        const age = maintenant - (this.ouverture.get(t) ?? maintenant);
        if (age >= GRACE_TERMINAL_MS) sansIntegration += 1;
        else enGrace += 1;
      }
    }

    return {
      documents_modifies: documentsModifies,
      sans_titre_non_vides: sansTitre,
      terminaux: {
        total: terminaux.length,
        commande_en_cours: enCours,
        sans_integration_shell: sansIntegration,
        anterieurs_activation: anterieurs,
      },
      terminaux_en_grace: enGrace,
      taches: vscode.tasks.taskExecutions.length,
      debogage: this.debogages.size > 0 || vscode.debug.activeDebugSession !== undefined,
    };
  }

  dispose(): void {
    for (const m of this.minuteurs) clearTimeout(m);
    this.minuteurs.clear();
    for (const a of this.abonnements) a.dispose();
  }
}
