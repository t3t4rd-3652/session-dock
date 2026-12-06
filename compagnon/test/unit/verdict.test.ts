import * as assert from 'node:assert/strict';
import { calculerVerdict, Releve } from '../../src/verdict';

function repos(): Releve {
  return {
    documents_modifies: 0,
    sans_titre_non_vides: 0,
    terminaux: { total: 0, commande_en_cours: 0, sans_integration_shell: 0, anterieurs_activation: 0 },
    terminaux_en_grace: 0,
    taches: 0,
    debogage: false,
  };
}

describe('calculerVerdict', () => {
  it('fenêtre propre → repos, sans cause', () => {
    assert.deepEqual(calculerVerdict(repos()), { verdict: 'repos', causes: [] });
  });

  it('terminaux au repos avec intégration shell → repos', () => {
    const r = repos();
    r.terminaux.total = 3;
    assert.equal(calculerVerdict(r).verdict, 'repos');
  });

  it('document modifié → occupe', () => {
    const r = repos();
    r.documents_modifies = 2;
    assert.deepEqual(calculerVerdict(r), { verdict: 'occupe', causes: ['2 documents modifiés'] });
  });

  it('sans-titre non vide → occupe', () => {
    const r = repos();
    r.sans_titre_non_vides = 1;
    assert.deepEqual(calculerVerdict(r), { verdict: 'occupe', causes: ['1 onglet sans titre non vide'] });
  });

  it('terminal avec commande en cours → occupe', () => {
    const r = repos();
    r.terminaux = { total: 1, commande_en_cours: 1, sans_integration_shell: 0, anterieurs_activation: 0 };
    assert.deepEqual(calculerVerdict(r), { verdict: 'occupe', causes: ['1 terminal avec une commande en cours'] });
  });

  it('tâche → occupe', () => {
    const r = repos();
    r.taches = 1;
    assert.deepEqual(calculerVerdict(r), { verdict: 'occupe', causes: ['1 tâche en cours'] });
  });

  it('débogage → occupe', () => {
    const r = repos();
    r.debogage = true;
    assert.deepEqual(calculerVerdict(r), { verdict: 'occupe', causes: ['débogage en cours'] });
  });

  it('terminal sans intégration shell après la grâce (cmd.exe) → inconnu', () => {
    const r = repos();
    r.terminaux = { total: 1, commande_en_cours: 0, sans_integration_shell: 1, anterieurs_activation: 0 };
    assert.deepEqual(calculerVerdict(r), {
      verdict: 'inconnu',
      causes: ['1 terminal sans intégration shell (activité inconnue)'],
    });
  });

  it('terminal encore dans sa grâce de 5 s → inconnu (jamais repos)', () => {
    const r = repos();
    r.terminaux.total = 1;
    r.terminaux_en_grace = 1;
    const d = calculerVerdict(r);
    assert.equal(d.verdict, 'inconnu');
    assert.match(d.causes[0], /en cours d'ouverture/);
  });

  it('terminal ouvert avant l\'activation → inconnu, cause en français', () => {
    const r = repos();
    r.terminaux = { total: 2, commande_en_cours: 0, sans_integration_shell: 0, anterieurs_activation: 2 };
    assert.deepEqual(calculerVerdict(r), {
      verdict: 'inconnu',
      causes: ['2 terminaux ouverts avant le compagnon (activité inconnue)'],
    });
    r.terminaux.anterieurs_activation = 1;
    assert.deepEqual(calculerVerdict(r).causes, ['1 terminal ouvert avant le compagnon (activité inconnue)']);
  });

  it('occupe et inconnu ensemble → occupe, toutes les causes listées', () => {
    const r = repos();
    r.taches = 1;
    r.terminaux = { total: 1, commande_en_cours: 0, sans_integration_shell: 1, anterieurs_activation: 0 };
    const d = calculerVerdict(r);
    assert.equal(d.verdict, 'occupe');
    assert.equal(d.causes.length, 2);
  });

  it('relevé impossible → inconnu « état non calculé »', () => {
    assert.deepEqual(calculerVerdict(null), { verdict: 'inconnu', causes: ['état non calculé'] });
  });

  it('compteur incohérent → inconnu', () => {
    const r = repos();
    r.taches = -1;
    assert.equal(calculerVerdict(r).verdict, 'inconnu');
    const r2 = repos();
    r2.documents_modifies = Number.NaN;
    assert.equal(calculerVerdict(r2).verdict, 'inconnu');
  });

  it('toutes les causes à la fois, sans nom de fichier', () => {
    const r: Releve = {
      documents_modifies: 1,
      sans_titre_non_vides: 2,
      terminaux: { total: 5, commande_en_cours: 1, sans_integration_shell: 2, anterieurs_activation: 1 },
      terminaux_en_grace: 1,
      taches: 2,
      debogage: true,
    };
    const d = calculerVerdict(r);
    assert.equal(d.verdict, 'occupe');
    assert.equal(d.causes.length, 8);
    for (const c of d.causes) assert.doesNotMatch(c, /[\\/]|\.\w{1,4}\b/);
  });
});
