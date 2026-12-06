// Dossiers utilisés par le compagnon, surchargeables par variables d'environnement (tests).

import * as os from 'node:os';
import * as path from 'node:path';

/** Dossier d'échange avec Session Dock. Surcharge : `SESSION_DOCK_COMPAGNON_ECHANGE`. */
export function dossierEchange(env: NodeJS.ProcessEnv = process.env): string {
  const s = env.SESSION_DOCK_COMPAGNON_ECHANGE;
  if (s && s.trim() !== '') {
    return path.resolve(s);
  }
  const base = env.LOCALAPPDATA && env.LOCALAPPDATA.trim() !== '' ? env.LOCALAPPDATA : path.join(os.homedir(), 'AppData', 'Local');
  return path.join(base, 'session-dock', 'compagnon');
}

/** Dossier des sessions de Claude Code. Surcharge : `SESSION_DOCK_COMPAGNON_SESSIONS`. */
export function dossierSessions(env: NodeJS.ProcessEnv = process.env): string {
  const s = env.SESSION_DOCK_COMPAGNON_SESSIONS;
  if (s && s.trim() !== '') {
    return path.resolve(s);
  }
  return path.join(os.homedir(), '.claude', 'sessions');
}

export function fichierEtat(dossier: string, pid: number): string {
  return path.join(dossier, `etat-${pid}.json`);
}
export function fichierDemande(dossier: string, pid: number): string {
  return path.join(dossier, `demande-${pid}.json`);
}
export function fichierReponse(dossier: string, pid: number): string {
  return path.join(dossier, `reponse-${pid}.json`);
}
