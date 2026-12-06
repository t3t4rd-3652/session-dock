// Outils communs aux tests unitaires : dossiers temporaires créés et supprimés par chemin exact.

import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

/** Racine des fichiers de test ; surcharge : `COMPAGNON_TEST_TMP`. */
export function racineTests(): string {
  const r = process.env.COMPAGNON_TEST_TMP && process.env.COMPAGNON_TEST_TMP.trim() !== '' ? process.env.COMPAGNON_TEST_TMP : os.tmpdir();
  fs.mkdirSync(r, { recursive: true });
  return r;
}

export function dossierTemporaire(prefixe: string): string {
  return fs.mkdtempSync(path.join(racineTests(), `compagnon-${prefixe}-`));
}

export function supprimerDossier(d: string): void {
  fs.rmSync(d, { recursive: true, force: true });
}
