import * as assert from 'node:assert/strict';
import { ChildProcess, spawn } from 'node:child_process';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { attentes, Dependances, dependancesReelles, ecrireAtomique, TENTATIVES_MAX } from '../../src/ecriture';
import { dossierTemporaire, supprimerDossier } from './outils';

function erreur(code: string): NodeJS.ErrnoException {
  const e = new Error(code) as NodeJS.ErrnoException;
  e.code = code;
  return e;
}

/** Dépendances réelles pour les fichiers, renommage qui échoue `echecs` fois, attentes notées sans dormir. */
function simule(echecs: number, code = 'EPERM'): { dep: Dependances; pauses: number[]; essais: () => number } {
  const pauses: number[] = [];
  let n = 0;
  const dep: Dependances = {
    ...dependancesReelles,
    renommer: async (de, vers) => {
      n += 1;
      if (n <= echecs) throw erreur(code);
      await fs.promises.rename(de, vers);
    },
    attendre: async (ms) => {
      pauses.push(ms);
    },
  };
  return { dep, pauses, essais: () => n };
}

function tmpRestants(dossier: string): string[] {
  return fs.readdirSync(dossier).filter((n) => n.endsWith('.tmp'));
}

describe('ecrireAtomique', () => {
  let dossier: string;
  beforeEach(() => {
    dossier = dossierTemporaire('ecriture');
  });
  afterEach(() => supprimerDossier(dossier));

  it('attentes : 10 ms, ×1,5, plafond 500 ms, 14 pauses pour 15 tentatives', () => {
    const a = attentes();
    assert.equal(a.length, TENTATIVES_MAX - 1);
    assert.deepEqual(a.slice(0, 5), [10, 15, 23, 34, 51]);
    assert.equal(Math.max(...a), 500);
    for (let i = 1; i < a.length; i++) assert.ok(a[i] >= a[i - 1]);
  });

  it('écrit la cible sans laisser de temporaire', async () => {
    const cible = path.join(dossier, 'etat-1.json');
    fs.writeFileSync(cible, 'ancien');
    assert.equal(await ecrireAtomique(cible, '{"a":1}'), 1);
    assert.equal(fs.readFileSync(cible, 'utf8'), '{"a":1}');
    assert.deepEqual(tmpRestants(dossier), []);
  });

  it('cible verrouillée 3 fois (EPERM) → réussite à la 4e tentative, attentes 10, 15, 23', async () => {
    const s = simule(3);
    const cible = path.join(dossier, 'etat-2.json');
    assert.equal(await ecrireAtomique(cible, 'x', s.dep), 4);
    assert.deepEqual(s.pauses, [10, 15, 23]);
    assert.equal(fs.readFileSync(cible, 'utf8'), 'x');
    assert.deepEqual(tmpRestants(dossier), []);
  });

  it('EBUSY et EACCES sont repris aussi', async () => {
    for (const code of ['EBUSY', 'EACCES']) {
      const s = simule(2, code);
      assert.equal(await ecrireAtomique(path.join(dossier, `c-${code}.json`), 'x', s.dep), 3);
    }
  });

  it('cible toujours verrouillée → 15 tentatives, erreur, temporaire supprimé', async () => {
    const s = simule(1000);
    const cible = path.join(dossier, 'etat-3.json');
    await assert.rejects(ecrireAtomique(cible, 'x', s.dep), /EPERM/);
    assert.equal(s.essais(), 15);
    assert.deepEqual(s.pauses, attentes());
    assert.deepEqual(tmpRestants(dossier), []);
    assert.equal(fs.existsSync(cible), false);
  });

  it('autre erreur (ENOENT) → pas de reprise', async () => {
    const s = simule(1000, 'ENOENT');
    await assert.rejects(ecrireAtomique(path.join(dossier, 'e.json'), 'x', s.dep), /ENOENT/);
    assert.equal(s.essais(), 1);
    assert.deepEqual(tmpRestants(dossier), []);
  });

  it('deux écritures : deux temporaires distincts', async () => {
    const cible = path.join(dossier, 'p.json');
    await Promise.all([ecrireAtomique(cible, 'a'), ecrireAtomique(path.join(dossier, 'q.json'), 'b')]);
    assert.deepEqual(tmpRestants(dossier), []);
  });

  describe('verrou réel tenu par un autre processus (Windows)', function () {
    if (process.platform !== 'win32') {
      it.skip('Windows seulement');
      return;
    }

    /** Ouvre la cible en partage lecture seule (ni écriture ni suppression), comme un lecteur qui bloque. */
    function verrouiller(cible: string, tenirMs: number): Promise<ChildProcess> {
      const script =
        `$f = [System.IO.File]::Open('${cible.replace(/'/g, "''")}', 'Open', 'Read', 'Read'); ` +
        `[Console]::Out.WriteLine('VERROU'); [Console]::Out.Flush(); Start-Sleep -Milliseconds ${tenirMs}; $f.Close()`;
      const p = spawn('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', script], {
        stdio: ['ignore', 'pipe', 'inherit'],
        windowsHide: true,
      });
      return new Promise((resolve, reject) => {
        let tampon = '';
        p.stdout!.on('data', (b: Buffer) => {
          tampon += b.toString();
          if (tampon.includes('VERROU')) resolve(p);
        });
        p.on('exit', (c) => reject(new Error(`verrou non pris (code ${c})`)));
      });
    }

    function fin(p: ChildProcess): Promise<void> {
      return new Promise((r) => (p.exitCode !== null ? r() : p.on('exit', () => r())));
    }

    it('verrou relâché après 400 ms → réussite après reprises', async function () {
      this.timeout(30000);
      const cible = path.join(dossier, 'verrou-court.json');
      fs.writeFileSync(cible, 'ancien');
      const p = await verrouiller(cible, 400);
      const essais = await ecrireAtomique(cible, 'nouveau');
      await fin(p);
      assert.ok(essais > 1, `essais = ${essais}`);
      assert.equal(fs.readFileSync(cible, 'utf8'), 'nouveau');
      assert.deepEqual(tmpRestants(dossier), []);
    });

    it('verrou tenu au-delà du budget (≈3,1 s) → erreur, temporaire supprimé, cible intacte', async function () {
      this.timeout(30000);
      const cible = path.join(dossier, 'verrou-long.json');
      fs.writeFileSync(cible, 'ancien');
      const p = await verrouiller(cible, 6000);
      const t0 = Date.now();
      await assert.rejects(ecrireAtomique(cible, 'nouveau'), (e: NodeJS.ErrnoException) => ['EPERM', 'EBUSY', 'EACCES'].includes(e.code ?? ''));
      const duree = Date.now() - t0;
      await fin(p);
      assert.ok(duree >= 2500, `durée ${duree} ms`);
      assert.equal(fs.readFileSync(cible, 'utf8'), 'ancien');
      assert.deepEqual(tmpRestants(dossier), []);
    });
  });
});
