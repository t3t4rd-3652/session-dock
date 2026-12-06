import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { verifierSessions } from '../../src/sessions';
import { dossierTemporaire, supprimerDossier } from './outils';

// Fichiers sessions/<pid>.json synthétiques : jamais le vrai ~/.claude/sessions.
describe('verifierSessions', () => {
  let d: string;
  before(() => {
    d = dossierTemporaire('sessions');
    const ecrire = (pid: number, contenu: unknown) => fs.writeFileSync(path.join(d, `${pid}.json`), typeof contenu === 'string' ? contenu : JSON.stringify(contenu));
    ecrire(101, { pid: 101, sessionId: 'aaaa', status: 'idle' });
    ecrire(102, { pid: 102, sessionId: 'bbbb', status: 'busy' });
    ecrire(103, { pid: 103, sessionId: 'cccc', status: 'waiting' });
    ecrire(104, '{"pid": 104, "status": "id');
    ecrire(105, { pid: 105, sessionId: 'eeee' });
    ecrire(106, { pid: 106, sessionId: 'ffff', status: 'compacting' });
    fs.writeFileSync(path.join(d, '107.json'), '﻿' + JSON.stringify({ status: 'idle' }));
  });
  after(() => supprimerDossier(d));

  it('session idle → aucune cause', async () => {
    assert.deepEqual(await verifierSessions(d, [{ pid: 101, session_id: 'aaaa' }]), []);
    assert.deepEqual(await verifierSessions(d, [{ pid: 101, session_id: null }]), []);
    assert.deepEqual(await verifierSessions(d, []), []);
  });

  it('busy → refus', async () => {
    assert.deepEqual(await verifierSessions(d, [{ pid: 102, session_id: 'bbbb' }]), ['session 102 : statut busy']);
  });

  it('waiting → refus', async () => {
    assert.deepEqual(await verifierSessions(d, [{ pid: 103, session_id: 'cccc' }]), ['session 103 : statut waiting']);
  });

  it('fichier absent → refus', async () => {
    assert.deepEqual(await verifierSessions(d, [{ pid: 999, session_id: null }]), ['session 999 : fichier absent ou illisible']);
  });

  it('JSON partiel → refus', async () => {
    assert.deepEqual(await verifierSessions(d, [{ pid: 104, session_id: null }]), ['session 104 : fichier illisible']);
  });

  it('status absent ou autre valeur → refus', async () => {
    assert.deepEqual(await verifierSessions(d, [{ pid: 105, session_id: null }]), ['session 105 : statut absent']);
    assert.deepEqual(await verifierSessions(d, [{ pid: 106, session_id: null }]), ['session 106 : statut autre valeur']);
  });

  it('autre conversation sous le même PID → refus', async () => {
    const c = await verifierSessions(d, [{ pid: 101, session_id: 'zzzz' }]);
    assert.equal(c.length, 1);
    assert.match(c[0], /autre conversation/);
    // sessionId absent du fichier alors qu'un session_id est demandé → refus aussi.
    const c2 = await verifierSessions(d, [{ pid: 107, session_id: 'aaaa' }]);
    assert.equal(c2.length, 1);
    assert.match(c2[0], /autre conversation/);
  });

  it('BOM UTF-8 toléré', async () => {
    assert.deepEqual(await verifierSessions(d, [{ pid: 107, session_id: null }]), []);
  });

  it('une seule session non idle suffit à refuser', async () => {
    const c = await verifierSessions(d, [
      { pid: 101, session_id: 'aaaa' },
      { pid: 103, session_id: 'cccc' },
    ]);
    assert.deepEqual(c, ['session 103 : statut waiting']);
  });

  it('PID non entier : aucun fichier lu', async () => {
    const lus: string[] = [];
    const c = await verifierSessions(d, [{ pid: -3, session_id: null }, { pid: 1.5, session_id: null }], async (p) => {
      lus.push(p);
      return '{}';
    });
    assert.deepEqual(lus, []);
    assert.deepEqual(c, ['session invalide', 'session invalide']);
  });
});
