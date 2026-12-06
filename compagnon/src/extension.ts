// Point d'entrée de l'extension : câblage du relevé VS Code et du cœur.
// Aucun accès réseau, aucune télémétrie ; seule commande exécutée : workbench.action.closeWindow.

import * as vscode from 'vscode';
import { dossierEchange, dossierSessions } from './chemins';
import { Compagnon } from './noyau';
import { Suivi } from './releve';

let compagnon: Compagnon | undefined;

export function activate(context: vscode.ExtensionContext): void {
  const sortie = vscode.window.createOutputChannel('Session Dock Companion', { log: true });
  context.subscriptions.push(sortie);

  let suivi: Suivi | undefined;
  const c = new Compagnon({
    pid: process.pid,
    versionVscode: vscode.version,
    versionCompagnon: String(context.extension.packageJSON.version ?? '0.0.0'),
    dossierEchange: dossierEchange(),
    dossierSessions: dossierSessions(),
    relever: () => {
      if (!suivi) throw new Error('suivi non prêt');
      return suivi.relever();
    },
    dossiers: () => (vscode.workspace.workspaceFolders ?? []).map((f) => f.uri.fsPath),
    focalisee: () => vscode.window.state.focused,
    fermerFenetre: async () => {
      await vscode.commands.executeCommand('workbench.action.closeWindow');
    },
    journal: (m) => sortie.info(m),
  });
  suivi = new Suivi(() => c.signaler());
  compagnon = c;
  context.subscriptions.push(suivi, { dispose: () => c.arreter() });
  c.demarrer();
  sortie.info(`compagnon actif, pid ${process.pid}`);
}

export function deactivate(): void {
  compagnon?.arreter();
  compagnon = undefined;
}
