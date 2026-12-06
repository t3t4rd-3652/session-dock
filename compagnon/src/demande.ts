// Validation d'une demande de Session Dock (protocole v1, § demande-<pid>.json) : fonction pure.

export const AGE_MAX_MS = 10_000;
/** Tolérance d'horloge pour une demande datée dans le futur. */
export const AVANCE_MAX_MS = 2_000;

const UUID_V4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

export interface SessionDemandee {
  pid: number;
  session_id: string | null;
}

export interface DemandeFermer {
  version: 1;
  action: 'fermer';
  jeton: string;
  demande_le: string;
  pid_hote: number;
  sessions_claude: SessionDemandee[];
}

/**
 * - `ignorer` : la demande est supprimée sans réponse (pas pour nous, périmée, jeton absent, mal formé ou repris) ;
 * - `refus` : une réponse `refus` est écrite avec ces causes, rien n'est fermé ;
 * - `traiter` : la demande est valide ; il reste le recalcul de l'état et la relecture des sessions.
 */
export type Validation =
  | { type: 'ignorer'; raison: string }
  | { type: 'refus'; jeton: string; causes: string[] }
  | { type: 'traiter'; demande: DemandeFermer };

function estEntierPositif(v: unknown): v is number {
  return typeof v === 'number' && Number.isSafeInteger(v) && v > 0;
}

/**
 * Ordre des contrôles (choix documenté dans README.md, § Interprétations) :
 * 1. objet JSON ; 2. `pid_hote` égal au nôtre ; 3. âge de `demande_le` (10 s au plus, 2 s d'avance au plus) ;
 * 4. `jeton` UUID v4 et jamais vu ; 5. `version` = 1 ; 6. `action` = `fermer` ; 7. `sessions_claude`.
 * Les cas 2 à 4 ignorent (sans réponse) ; les cas 5 à 7 répondent `refus`.
 */
export function validerDemande(
  brut: unknown,
  pidHote: number,
  maintenantMs: number,
  jetonsVus: ReadonlySet<string>,
): Validation {
  if (typeof brut !== 'object' || brut === null || Array.isArray(brut)) {
    return { type: 'ignorer', raison: 'demande non lisible' };
  }
  const d = brut as Record<string, unknown>;

  if (d.pid_hote !== pidHote) {
    return { type: 'ignorer', raison: 'pid_hote différent' };
  }

  if (typeof d.demande_le !== 'string') {
    return { type: 'ignorer', raison: 'demande_le absent' };
  }
  const t = Date.parse(d.demande_le);
  if (Number.isNaN(t)) {
    return { type: 'ignorer', raison: 'demande_le illisible' };
  }
  if (maintenantMs - t > AGE_MAX_MS) {
    return { type: 'ignorer', raison: 'demande périmée' };
  }
  if (t - maintenantMs > AVANCE_MAX_MS) {
    return { type: 'ignorer', raison: 'demande datée dans le futur' };
  }

  if (typeof d.jeton !== 'string' || !UUID_V4.test(d.jeton)) {
    return { type: 'ignorer', raison: 'jeton absent ou mal formé' };
  }
  const jeton = d.jeton.toLowerCase();
  if (jetonsVus.has(jeton)) {
    return { type: 'ignorer', raison: 'jeton repris' };
  }

  if (d.version !== 1) {
    return { type: 'refus', jeton: d.jeton, causes: ['version de protocole inconnue'] };
  }
  if (d.action !== 'fermer') {
    return { type: 'refus', jeton: d.jeton, causes: ['action inconnue'] };
  }

  if (!Array.isArray(d.sessions_claude)) {
    return { type: 'refus', jeton: d.jeton, causes: ['liste des sessions invalide'] };
  }
  const sessions: SessionDemandee[] = [];
  for (const s of d.sessions_claude) {
    if (typeof s !== 'object' || s === null || !estEntierPositif((s as Record<string, unknown>).pid)) {
      return { type: 'refus', jeton: d.jeton, causes: ['liste des sessions invalide'] };
    }
    const sid = (s as Record<string, unknown>).session_id;
    sessions.push({ pid: (s as { pid: number }).pid, session_id: typeof sid === 'string' ? sid : null });
  }

  return {
    type: 'traiter',
    demande: {
      version: 1,
      action: 'fermer',
      jeton: d.jeton,
      demande_le: d.demande_le,
      pid_hote: pidHote,
      sessions_claude: sessions,
    },
  };
}
