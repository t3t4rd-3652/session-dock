import * as assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { Compagnon, Etat, Reponse } from '../../src/noyau';
import { Releve } from '../../src/verdict';
import { dossierTemporaire, supprimerDossier } from './outils';

const PID = 777;

function releveRepos(): Releve {
  return {
    documents_modifies: 0,
    sans_titre_non_vides: 0,
    terminaux: { total: 0, commande_en_cours: 0, sans_integration_shell: 0, anterieurs_activation: 0 },
    terminaux_en_grace: 0,
    taches: 0,
    debogage: false,
  };
}

const attendre = (ms: number) => new Promise((r) => setTimeout(r, ms));

describe('Compagnon (cœur)', () => {
  let racine: string;
  let echange: string;
  let sessions: string;
  let releve: Releve | null;
  let fermetures: number;
  let reponseAuMomentDeFermer: Reponse | undefined;
  let compagnon: Compagnon;
  let lectures: number;

  function nouveau(): Compagnon {
    return new Compagnon({
      pid: PID,
      versionVscode: '1.143.1',
      versionCompagnon: '0.1.0',
      dossierEchange: echange,
      dossierSessions: sessions,
      relever: () => {
        lectures += 1;
        if (releve === null) throw new Error('panne');
        return releve;
      },
      dossiers: () => ['D:\\x'],
      focalisee: () => false,
      fermerFenetre: async () => {
        fermetures += 1;
        reponseAuMomentDeFermer = JSON.parse(fs.readFileSync(path.join(echange, `reponse-${PID}.json`), 'utf8'));
      },
      journal: () => undefined,
    });
  }

  function demande(extra: Record<string, unknown> = {}): Record<string, unknown> {
    return {
      version: 1,
      action: 'fermer',
      jeton: randomUUID(),
      demande_le: new Date().toISOString(),
      pid_hote: PID,
      sessions_claude: [{ pid: 501, session_id: 's-idle' }],
      ...extra,
    };
  }

  const lireReponse = (): Reponse => JSON.parse(fs.readFileSync(path.join(echange, `reponse-${PID}.json`), 'utf8'));
  const lireEtat = (): Etat => JSON.parse(fs.readFileSync(path.join(echange, `etat-${PID}.json`), 'utf8'));
  const cheminDemande = () => path.join(echange, `demande-${PID}.json`);

  beforeEach(() => {
    racine = dossierTemporaire('noyau');
    echange = path.join(racine, 'echange');
    sessions = path.join(racine, 'sessions');
    fs.mkdirSync(sessions, { recursive: true });
    fs.writeFileSync(path.join(sessions, '501.json'), JSON.stringify({ sessionId: 's-idle', status: 'idle' }));
    fs.writeFileSync(path.join(sessions, '502.json'), JSON.stringify({ sessionId: 's-busy', status: 'busy' }));
    fs.writeFileSync(path.join(sessions, '503.json'), JSON.stringify({ sessionId: 's-wait', status: 'waiting' }));
    releve = releveRepos();
    fermetures = 0;
    lectures = 0;
    reponseAuMomentDeFermer = undefined;
    compagnon = nouveau();
  });
  afterEach(() => {
    compagnon.arreter();
    supprimerDossier(racine);
  });

  it('publie un état conforme au protocole', async () => {
    fs.mkdirSync(echange, { recursive: true });
    await compagnon.publier();
    const e = lireEtat();
    assert.deepEqual(Object.keys(e).sort(), [
      'causes', 'compagnon', 'debogage', 'documents_modifies', 'dossiers', 'ecrit_le', 'focalisee', 'pid_hote',
      'sans_titre_non_vides', 'sequence', 'taches', 'terminaux', 'verdict', 'version', 'vscode',
    ]);
    assert.equal(e.version, 1);
    assert.equal(e.pid_hote, PID);
    assert.equal(e.verdict, 'repos');
    assert.match(e.ecrit_le, /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$/);
    assert.deepEqual(Object.keys(e.terminaux).sort(), ['anterieurs_activation', 'commande_en_cours', 'sans_integration_shell', 'total']);
  });

  it('la séquence croît à chaque écriture', async () => {
    fs.mkdirSync(echange, { recursive: true });
    await compagnon.publier();
    const s1 = lireEtat().sequence;
    await compagnon.publier();
    assert.equal(lireEtat().sequence, s1 + 1);
  });

  it('relevé en panne → état publié inconnu', async () => {
    fs.mkdirSync(echange, { recursive: true });
    releve = null;
    await compagnon.publier();
    assert.equal(lireEtat().verdict, 'inconnu');
  });

  it('rafraîchissement regroupé : 20 signaux d\'un coup → un seul calcul, après ≈250 ms', async () => {
    compagnon.demarrer();
    await attendre(100);
    const avant = lectures;
    const t0 = Date.now();
    for (let i = 0; i < 20; i++) compagnon.signaler();
    await attendre(100);
    // Garde-fou si la machine est très lente : la mesure n'a de sens que si 250 ms ne sont pas passées.
    if (Date.now() - t0 < 240) assert.equal(lectures, avant, 'aucun calcul avant 250 ms');
    await attendre(400);
    assert.equal(lectures, avant + 1);
  });

  it('fenêtre propre, session idle → réponse fermeture écrite AVANT la fermeture, demande supprimée', async () => {
    fs.mkdirSync(echange, { recursive: true });
    const d = demande();
    const r = await compagnon.traiterDemande(d);
    assert.equal(r?.resultat, 'fermeture');
    assert.equal(fermetures, 1);
    assert.equal(reponseAuMomentDeFermer?.resultat, 'fermeture');
    assert.equal(reponseAuMomentDeFermer?.jeton, d.jeton);
    assert.equal(lireReponse().version, 1);
  });

  for (const [nom, modifier] of [
    ['document modifié', (r: Releve) => (r.documents_modifies = 1)],
    ['sans-titre non vide', (r: Releve) => (r.sans_titre_non_vides = 1)],
    ['commande en cours', (r: Releve) => (r.terminaux.commande_en_cours = 1)],
    ['terminal sans intégration', (r: Releve) => (r.terminaux.sans_integration_shell = 1)],
    ['terminal antérieur à l\'activation', (r: Releve) => (r.terminaux.anterieurs_activation = 1)],
    ['terminal en grâce', (r: Releve) => (r.terminaux_en_grace = 1)],
    ['tâche', (r: Releve) => (r.taches = 1)],
    ['débogage', (r: Releve) => (r.debogage = true)],
  ] as const) {
    it(`${nom} → refus, rien fermé`, async () => {
      fs.mkdirSync(echange, { recursive: true });
      modifier(releve!);
      const r = await compagnon.traiterDemande(demande());
      assert.equal(r?.resultat, 'refus');
      assert.ok(r!.causes.length > 0);
      assert.equal(fermetures, 0);
      assert.equal(lireReponse().resultat, 'refus');
    });
  }

  it('relevé en panne → refus', async () => {
    fs.mkdirSync(echange, { recursive: true });
    releve = null;
    const r = await compagnon.traiterDemande(demande());
    assert.equal(r?.resultat, 'refus');
    assert.deepEqual(r?.causes, ['état non calculé']);
    assert.equal(fermetures, 0);
  });

  for (const pid of [502, 503, 599]) {
    it(`session ${pid} (busy, waiting, absente) → refus`, async () => {
      fs.mkdirSync(echange, { recursive: true });
      const r = await compagnon.traiterDemande(demande({ sessions_claude: [{ pid: 501, session_id: 's-idle' }, { pid, session_id: null }] }));
      assert.equal(r?.resultat, 'refus');
      assert.equal(r?.causes.length, 1);
      assert.equal(fermetures, 0);
    });
  }

  it('jeton repris → ignoré, aucune seconde réponse, aucune fermeture', async () => {
    fs.mkdirSync(echange, { recursive: true });
    releve!.taches = 1;
    const d = demande();
    assert.equal((await compagnon.traiterDemande(d))?.resultat, 'refus');
    fs.rmSync(path.join(echange, `reponse-${PID}.json`));
    releve = releveRepos();
    const r2 = await compagnon.traiterDemande({ ...d, demande_le: new Date().toISOString() });
    assert.equal(r2, undefined);
    assert.equal(fs.existsSync(path.join(echange, `reponse-${PID}.json`)), false);
    assert.equal(fermetures, 0);
  });

  it('périmée, mauvais PID → ignorée et supprimée, sans réponse', async () => {
    fs.mkdirSync(echange, { recursive: true });
    for (const d of [demande({ demande_le: new Date(Date.now() - 11_000).toISOString() }), demande({ pid_hote: PID + 1 })]) {
      fs.writeFileSync(cheminDemande(), JSON.stringify(d));
      await compagnon.examinerDemande();
      assert.equal(fs.existsSync(cheminDemande()), false);
      assert.equal(fs.existsSync(path.join(echange, `reponse-${PID}.json`)), false);
    }
    assert.equal(fermetures, 0);
  });

  it('action inconnue → refus « action inconnue »', async () => {
    fs.mkdirSync(echange, { recursive: true });
    const r = await compagnon.traiterDemande(demande({ action: 'executer' }));
    assert.deepEqual(r?.causes, ['action inconnue']);
    assert.equal(fermetures, 0);
  });

  it('demande lue sur le disque par la surveillance (fs.watch ou sondage) → réponse en moins de 2 s', async () => {
    compagnon.demarrer();
    releve!.documents_modifies = 1;
    const d = demande();
    fs.writeFileSync(cheminDemande(), JSON.stringify(d));
    const t0 = Date.now();
    while (!fs.existsSync(path.join(echange, `reponse-${PID}.json`)) && Date.now() - t0 < 2000) await attendre(20);
    assert.equal(lireReponse().jeton, d.jeton);
    assert.equal(lireReponse().resultat, 'refus');
    assert.equal(fs.existsSync(cheminDemande()), false);
  });

  it('lecture discrète : JSON incomplet laissé en place, puis traité une fois complet', async () => {
    fs.mkdirSync(echange, { recursive: true });
    fs.writeFileSync(cheminDemande(), '{"version": 1, "action": "fer');
    await compagnon.examinerDemande();
    assert.equal(fs.existsSync(cheminDemande()), true);
    fs.writeFileSync(cheminDemande(), JSON.stringify(demande()));
    await compagnon.examinerDemande();
    assert.equal(fs.existsSync(cheminDemande()), false);
    assert.equal(fermetures, 1);
  });

  it('lecture discrète : .tmp voisin récent → lecture remise à plus tard', async () => {
    fs.mkdirSync(echange, { recursive: true });
    fs.writeFileSync(cheminDemande(), JSON.stringify(demande()));
    const tmp = path.join(echange, `demande-${PID}.json.abc123.tmp`);
    fs.writeFileSync(tmp, '');
    await compagnon.examinerDemande();
    assert.equal(fs.existsSync(cheminDemande()), true);
    assert.equal(fermetures, 0);
    fs.rmSync(tmp);
    await compagnon.examinerDemande();
    assert.equal(fermetures, 1);
  });

  it('arrêt : supprime etat et demande, garde reponse', async () => {
    fs.mkdirSync(echange, { recursive: true });
    await compagnon.publier();
    await compagnon.traiterDemande(demande({ action: 'x' }));
    fs.writeFileSync(cheminDemande(), '{}');
    compagnon.arreter();
    assert.equal(fs.existsSync(path.join(echange, `etat-${PID}.json`)), false);
    assert.equal(fs.existsSync(cheminDemande()), false);
    assert.equal(fs.existsSync(path.join(echange, `reponse-${PID}.json`)), true);
  });

  it('battement : un état réécrit toutes les 10 s (minuteur)', async function () {
    this.timeout(15000);
    compagnon.demarrer();
    await attendre(200);
    const s1 = lireEtat().sequence;
    await attendre(10_300);
    assert.ok(lireEtat().sequence > s1);
  });
});
