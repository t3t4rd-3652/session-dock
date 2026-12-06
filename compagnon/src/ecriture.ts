// Écriture atomique (protocole v1, § Dossier d'échange) : temporaire unique dans le même dossier,
// puis renommage par-dessus la cible, repris jusqu'à 15 fois (10 ms, ×1,5, plafond 500 ms).

import { randomBytes } from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';

export const TENTATIVES_MAX = 15;
export const ATTENTE_INITIALE_MS = 10;
export const FACTEUR = 1.5;
export const ATTENTE_MAX_MS = 500;

const CODES_REPRIS = new Set(['EPERM', 'EBUSY', 'EACCES']);

export interface Dependances {
  ecrireFichier: (chemin: string, contenu: string) => Promise<void>;
  renommer: (de: string, vers: string) => Promise<void>;
  supprimer: (chemin: string) => Promise<void>;
  attendre: (ms: number) => Promise<void>;
}

export const dependancesReelles: Dependances = {
  ecrireFichier: (chemin, contenu) => fs.promises.writeFile(chemin, contenu, { encoding: 'utf8', flag: 'wx' }),
  renommer: (de, vers) => fs.promises.rename(de, vers),
  supprimer: (chemin) => fs.promises.rm(chemin, { force: true }),
  attendre: (ms) => new Promise((r) => setTimeout(r, ms)),
};

/** Attentes entre deux tentatives : 14 valeurs pour 15 tentatives. */
export function attentes(): number[] {
  const res: number[] = [];
  let a = ATTENTE_INITIALE_MS;
  for (let i = 1; i < TENTATIVES_MAX; i++) {
    res.push(Math.min(Math.round(a), ATTENTE_MAX_MS));
    a *= FACTEUR;
  }
  return res;
}

export function cheminTemporaire(cible: string): string {
  return path.join(path.dirname(cible), `${path.basename(cible)}.${randomBytes(6).toString('hex')}.tmp`);
}

/** Écrit `contenu` dans `cible` de façon atomique ; rend le nombre de tentatives de renommage. */
export async function ecrireAtomique(cible: string, contenu: string, dep: Dependances = dependancesReelles): Promise<number> {
  const tmp = cheminTemporaire(cible);
  await dep.ecrireFichier(tmp, contenu);
  const pauses = attentes();
  for (let essai = 1; ; essai++) {
    try {
      await dep.renommer(tmp, cible);
      return essai;
    } catch (e) {
      const code = (e as NodeJS.ErrnoException).code ?? '';
      if (!CODES_REPRIS.has(code) || essai >= TENTATIVES_MAX) {
        await dep.supprimer(tmp).catch(() => undefined);
        throw e;
      }
      await dep.attendre(pauses[essai - 1]);
    }
  }
}

/** Version synchrone, pour `deactivate` (suppression seulement) : jamais d'exception. */
export function supprimerSilencieux(chemin: string): void {
  try {
    fs.rmSync(chemin, { force: true });
  } catch {
    /* rien */
  }
}
