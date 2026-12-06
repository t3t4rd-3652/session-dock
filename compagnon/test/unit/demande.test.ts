import * as assert from 'node:assert/strict';
import { validerDemande } from '../../src/demande';

const PID = 4242;
const MAINTENANT = Date.parse('2026-11-29T10:00:10.000Z');
const JETON = '5f0c2d1e-7a3b-4c9e-9d2a-1b6e8f4a2c71';

function demande(extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    version: 1,
    action: 'fermer',
    jeton: JETON,
    demande_le: '2026-11-29T10:00:05.000Z',
    pid_hote: PID,
    sessions_claude: [{ pid: 23456, session_id: '1104bd32-9575-4723-a257-ace5e130eca1' }],
    ...extra,
  };
}

describe('validerDemande', () => {
  it('demande valide → traiter', () => {
    const v = validerDemande(demande(), PID, MAINTENANT, new Set());
    assert.equal(v.type, 'traiter');
    if (v.type === 'traiter') {
      assert.equal(v.demande.jeton, JETON);
      assert.deepEqual(v.demande.sessions_claude, [{ pid: 23456, session_id: '1104bd32-9575-4723-a257-ace5e130eca1' }]);
    }
  });

  it('liste de sessions vide → traiter', () => {
    assert.equal(validerDemande(demande({ sessions_claude: [] }), PID, MAINTENANT, new Set()).type, 'traiter');
  });

  it('périmée (plus de 10 s) → ignorer', () => {
    const v = validerDemande(demande({ demande_le: '2026-11-29T09:59:59.999Z' }), PID, MAINTENANT, new Set());
    assert.deepEqual(v, { type: 'ignorer', raison: 'demande périmée' });
  });

  it('âge de 10 s pile → traiter', () => {
    const v = validerDemande(demande({ demande_le: '2026-11-29T10:00:00.000Z' }), PID, MAINTENANT, new Set());
    assert.equal(v.type, 'traiter');
  });

  it('datée dans le futur (plus de 2 s) → ignorer', () => {
    const v = validerDemande(demande({ demande_le: '2026-11-29T10:00:13.000Z' }), PID, MAINTENANT, new Set());
    assert.deepEqual(v, { type: 'ignorer', raison: 'demande datée dans le futur' });
  });

  it('tolérance de 2 s pile sur une date future → traiter ; 2,001 s → ignorer', () => {
    assert.equal(validerDemande(demande({ demande_le: '2026-11-29T10:00:12.000Z' }), PID, MAINTENANT, new Set()).type, 'traiter');
    assert.equal(validerDemande(demande({ demande_le: '2026-11-29T10:00:12.001Z' }), PID, MAINTENANT, new Set()).type, 'ignorer');
  });

  it('date illisible ou absente → ignorer', () => {
    assert.equal(validerDemande(demande({ demande_le: 'hier' }), PID, MAINTENANT, new Set()).type, 'ignorer');
    assert.equal(validerDemande(demande({ demande_le: undefined }), PID, MAINTENANT, new Set()).type, 'ignorer');
  });

  it('mauvais PID → ignorer', () => {
    const v = validerDemande(demande({ pid_hote: PID + 1 }), PID, MAINTENANT, new Set());
    assert.deepEqual(v, { type: 'ignorer', raison: 'pid_hote différent' });
    assert.equal(validerDemande(demande({ pid_hote: String(PID) }), PID, MAINTENANT, new Set()).type, 'ignorer');
  });

  it('action inconnue → refus « action inconnue »', () => {
    const v = validerDemande(demande({ action: 'redemarrer' }), PID, MAINTENANT, new Set());
    assert.deepEqual(v, { type: 'refus', jeton: JETON, causes: ['action inconnue'] });
  });

  it('jeton repris → ignorer, quelle que soit la casse', () => {
    const v = validerDemande(demande({ jeton: JETON.toUpperCase() }), PID, MAINTENANT, new Set([JETON]));
    assert.deepEqual(v, { type: 'ignorer', raison: 'jeton repris' });
  });

  it('jeton absent ou non UUID v4 → ignorer', () => {
    assert.equal(validerDemande(demande({ jeton: undefined }), PID, MAINTENANT, new Set()).type, 'ignorer');
    assert.equal(validerDemande(demande({ jeton: 'abc' }), PID, MAINTENANT, new Set()).type, 'ignorer');
    // UUID v1 : refusé
    assert.equal(
      validerDemande(demande({ jeton: '5f0c2d1e-7a3b-1c9e-9d2a-1b6e8f4a2c71' }), PID, MAINTENANT, new Set()).type,
      'ignorer',
    );
  });

  it('version différente de 1 → refus', () => {
    const v = validerDemande(demande({ version: 2 }), PID, MAINTENANT, new Set());
    assert.deepEqual(v, { type: 'refus', jeton: JETON, causes: ['version de protocole inconnue'] });
  });

  it('sessions mal formées → refus', () => {
    for (const s of [undefined, 'x', [{ pid: -1 }], [{ pid: 1.5 }], [{ pid: '12' }], [null]]) {
      const v = validerDemande(demande({ sessions_claude: s }), PID, MAINTENANT, new Set());
      assert.equal(v.type, 'refus', JSON.stringify(s));
    }
  });

  it('non objet → ignorer', () => {
    for (const b of [null, 3, 'x', [demande()]]) {
      assert.equal(validerDemande(b, PID, MAINTENANT, new Set()).type, 'ignorer');
    }
  });

  it('mauvais PID et périmée : jamais de refus écrit pour une autre fenêtre', () => {
    const v = validerDemande(demande({ pid_hote: 1, action: 'x' }), PID, MAINTENANT, new Set());
    assert.equal(v.type, 'ignorer');
  });
});
