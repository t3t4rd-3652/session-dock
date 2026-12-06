// Relecture du champ `status` des sessions de Claude listées dans une demande (protocole v1, étape 2).
// Seul `<dossier>/<pid entier>.json` est lu : aucun autre fichier de `~/.claude`.

import * as fs from 'node:fs';
import * as path from 'node:path';
import type { SessionDemandee } from './demande';

export type LireFichier = (chemin: string) => Promise<string>;

const lireReel: LireFichier = (chemin) => fs.promises.readFile(chemin, 'utf8');

/** Rend les causes de refus (vide : toutes les sessions sont `idle`). */
export async function verifierSessions(
  dossier: string,
  sessions: readonly SessionDemandee[],
  lire: LireFichier = lireReel,
): Promise<string[]> {
  const causes: string[] = [];
  for (const s of sessions) {
    if (!Number.isSafeInteger(s.pid) || s.pid <= 0) {
      causes.push('session invalide');
      continue;
    }
    let texte: string;
    try {
      texte = await lire(path.join(dossier, `${s.pid}.json`));
    } catch {
      causes.push(`session ${s.pid} : fichier absent ou illisible`);
      continue;
    }
    let obj: unknown;
    try {
      obj = JSON.parse(texte.replace(/^﻿/, ''));
    } catch {
      causes.push(`session ${s.pid} : fichier illisible`);
      continue;
    }
    if (typeof obj !== 'object' || obj === null) {
      causes.push(`session ${s.pid} : fichier illisible`);
      continue;
    }
    const o = obj as Record<string, unknown>;
    // Protocole : un `sessionId` qui diffère du `session_id` demandé (absent compris) vaut refus.
    if (s.session_id !== null && o.sessionId !== s.session_id) {
      causes.push(`session ${s.pid} : autre conversation que celle vue par Session Dock`);
      continue;
    }
    const status = typeof o.status === 'string' ? o.status : '';
    if (status !== 'idle') {
      const vu = ['busy', 'waiting'].includes(status) ? status : status === '' ? 'absent' : 'autre valeur';
      causes.push(`session ${s.pid} : statut ${vu}`);
    }
  }
  return causes;
}
