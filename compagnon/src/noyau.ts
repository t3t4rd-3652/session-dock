// Cœur du compagnon, sans dépendance à VS Code : publication de l'état, traitement des demandes.

import * as fs from 'node:fs';
import * as path from 'node:path';
import { fichierDemande, fichierEtat, fichierReponse } from './chemins';
import { validerDemande } from './demande';
import { ecrireAtomique } from './ecriture';
import { verifierSessions } from './sessions';
import { calculerVerdict, Releve, Verdict } from './verdict';

export const VERSION_PROTOCOLE = 1;
export const DELAI_REGROUPEMENT_MS = 250;
export const BATTEMENT_MS = 10_000;
export const SONDAGE_DEMANDE_MS = 500;
/** Lecture discrète : un `.tmp` voisin plus jeune que ce délai fait remettre la lecture à plus tard. */
export const TMP_RECENT_MS = 2_000;

export interface Environnement {
  pid: number;
  versionVscode: string;
  versionCompagnon: string;
  dossierEchange: string;
  dossierSessions: string;
  /** Relevé des compteurs ; lève ou rend null si le calcul est impossible. */
  relever: () => Releve | null;
  dossiers: () => string[];
  focalisee: () => boolean;
  /** Seule commande que le compagnon exécute : `workbench.action.closeWindow`. */
  fermerFenetre: () => Promise<void>;
  journal: (message: string) => void;
  maintenant?: () => number;
}

export interface Etat {
  version: number;
  pid_hote: number;
  sequence: number;
  ecrit_le: string;
  vscode: string;
  compagnon: string;
  dossiers: string[];
  focalisee: boolean;
  documents_modifies: number;
  sans_titre_non_vides: number;
  terminaux: { total: number; commande_en_cours: number; sans_integration_shell: number; anterieurs_activation: number };
  taches: number;
  debogage: boolean;
  verdict: Verdict;
  causes: string[];
}

export interface Reponse {
  version: number;
  jeton: string;
  repondu_le: string;
  resultat: 'fermeture' | 'refus';
  causes: string[];
}

export class Compagnon {
  private sequence = 0;
  private minuteurRegroupement: NodeJS.Timeout | undefined;
  private battement: NodeJS.Timeout | undefined;
  private sondage: NodeJS.Timeout | undefined;
  private observateur: fs.FSWatcher | undefined;
  private ecritureEnCours: Promise<void> = Promise.resolve();
  private traitementEnCours = false;
  private arrete = false;
  private fermetureLancee = false;
  readonly jetonsVus = new Set<string>();

  constructor(private readonly env: Environnement) {}

  private maintenant(): number {
    return this.env.maintenant ? this.env.maintenant() : Date.now();
  }

  get cheminEtat(): string {
    return fichierEtat(this.env.dossierEchange, this.env.pid);
  }
  get cheminDemande(): string {
    return fichierDemande(this.env.dossierEchange, this.env.pid);
  }
  get cheminReponse(): string {
    return fichierReponse(this.env.dossierEchange, this.env.pid);
  }

  demarrer(): void {
    fs.mkdirSync(this.env.dossierEchange, { recursive: true });
    this.planifier(0);
    this.battement = setInterval(() => this.planifier(0), BATTEMENT_MS);
    try {
      this.observateur = fs.watch(this.env.dossierEchange, (_type, nom) => {
        if (nom === null || String(nom).toLowerCase().startsWith(`demande-${this.env.pid}.json`)) {
          void this.examinerDemande();
        }
      });
      this.observateur.on('error', () => undefined);
    } catch {
      this.observateur = undefined;
    }
    this.sondage = setInterval(() => void this.examinerDemande(), SONDAGE_DEMANDE_MS);
    void this.examinerDemande();
  }

  /** Arrêt synchrone (désactivation) : supprime `etat` et `demande`, jamais `reponse`. */
  arreter(): void {
    this.arrete = true;
    if (this.minuteurRegroupement) clearTimeout(this.minuteurRegroupement);
    if (this.battement) clearInterval(this.battement);
    if (this.sondage) clearInterval(this.sondage);
    try {
      this.observateur?.close();
    } catch {
      /* rien */
    }
    for (const f of [this.cheminEtat, this.cheminDemande]) {
      try {
        fs.rmSync(f, { force: true });
      } catch {
        /* rien */
      }
    }
  }

  /** Rafraîchissement regroupé : plusieurs événements en 250 ms donnent une seule écriture. */
  signaler(): void {
    this.planifier(DELAI_REGROUPEMENT_MS);
  }

  private planifier(delai: number): void {
    if (this.arrete) return;
    if (delai === 0) {
      if (this.minuteurRegroupement) {
        clearTimeout(this.minuteurRegroupement);
        this.minuteurRegroupement = undefined;
      }
      void this.publier();
      return;
    }
    if (this.minuteurRegroupement) return;
    this.minuteurRegroupement = setTimeout(() => {
      this.minuteurRegroupement = undefined;
      void this.publier();
    }, delai);
  }

  /** Recalcule l'état complet de la fenêtre. */
  calculerEtat(): Etat {
    let releve: Releve | null;
    try {
      releve = this.env.relever();
    } catch (e) {
      this.env.journal(`relevé impossible : ${(e as Error).message}`);
      releve = null;
    }
    const decision = calculerVerdict(releve);
    let dossiers: string[] = [];
    let focalisee = false;
    try {
      dossiers = this.env.dossiers();
      focalisee = this.env.focalisee();
    } catch {
      /* champs informatifs */
    }
    this.sequence += 1;
    return {
      version: VERSION_PROTOCOLE,
      pid_hote: this.env.pid,
      sequence: this.sequence,
      ecrit_le: new Date(this.maintenant()).toISOString(),
      vscode: this.env.versionVscode,
      compagnon: this.env.versionCompagnon,
      dossiers,
      focalisee,
      documents_modifies: releve?.documents_modifies ?? 0,
      sans_titre_non_vides: releve?.sans_titre_non_vides ?? 0,
      terminaux: {
        total: releve?.terminaux.total ?? 0,
        commande_en_cours: releve?.terminaux.commande_en_cours ?? 0,
        sans_integration_shell: releve?.terminaux.sans_integration_shell ?? 0,
        anterieurs_activation: releve?.terminaux.anterieurs_activation ?? 0,
      },
      taches: releve?.taches ?? 0,
      debogage: releve?.debogage ?? false,
      verdict: decision.verdict,
      causes: decision.causes,
    };
  }

  /** Écritures sérialisées : jamais deux renommages concurrents sur la même cible. */
  private ecrireSerie(cible: string, contenu: string): Promise<void> {
    const suite = this.ecritureEnCours.then(async () => {
      await ecrireAtomique(cible, contenu);
    });
    this.ecritureEnCours = suite.catch(() => undefined);
    return suite;
  }

  async publier(): Promise<Etat | undefined> {
    if (this.arrete) return undefined;
    const etat = this.calculerEtat();
    try {
      await this.ecrireSerie(this.cheminEtat, JSON.stringify(etat, null, 2));
    } catch (e) {
      this.env.journal(`écriture de l'état impossible : ${(e as Error).message}`);
    }
    return etat;
  }

  private tmpRecent(): boolean {
    const prefixe = `demande-${this.env.pid}.json.`;
    let noms: string[];
    try {
      noms = fs.readdirSync(this.env.dossierEchange);
    } catch {
      return false;
    }
    const t = this.maintenant();
    for (const n of noms) {
      if (n.startsWith(prefixe) && n.endsWith('.tmp')) {
        try {
          if (t - fs.statSync(path.join(this.env.dossierEchange, n)).mtimeMs < TMP_RECENT_MS) return true;
        } catch {
          /* disparu entre-temps */
        }
      }
    }
    return false;
  }

  /** Lit la demande éventuelle et la traite ; une seule à la fois. */
  async examinerDemande(): Promise<void> {
    if (this.arrete || this.traitementEnCours || this.fermetureLancee) return;
    this.traitementEnCours = true;
    try {
      let texte: string;
      try {
        texte = fs.readFileSync(this.cheminDemande, 'utf8');
      } catch {
        return; // pas de demande
      }
      if (this.tmpRecent()) return; // lecture discrète : Session Dock est en train d'écrire
      let brut: unknown;
      try {
        brut = JSON.parse(texte.replace(/^﻿/, ''));
      } catch {
        return; // JSON incomplet : relu au prochain passage
      }
      await this.traiterDemande(brut);
    } finally {
      this.traitementEnCours = false;
    }
  }

  private supprimerDemande(): void {
    try {
      fs.rmSync(this.cheminDemande, { force: true });
    } catch {
      /* rien */
    }
  }

  private async repondre(jeton: string, resultat: 'fermeture' | 'refus', causes: string[]): Promise<Reponse> {
    const reponse: Reponse = {
      version: VERSION_PROTOCOLE,
      jeton,
      repondu_le: new Date(this.maintenant()).toISOString(),
      resultat,
      causes,
    };
    await this.ecrireSerie(this.cheminReponse, JSON.stringify(reponse, null, 2));
    return reponse;
  }

  /** Traitement d'une demande lue (protocole v1, « Traitement par le compagnon »). */
  async traiterDemande(brut: unknown): Promise<Reponse | undefined> {
    const v = validerDemande(brut, this.env.pid, this.maintenant(), this.jetonsVus);
    if (v.type === 'ignorer') {
      this.env.journal(`demande ignorée : ${v.raison}`);
      this.supprimerDemande();
      return undefined;
    }
    const jeton = v.type === 'refus' ? v.jeton : v.demande.jeton;
    this.jetonsVus.add(jeton.toLowerCase());
    this.supprimerDemande();
    if (v.type === 'refus') {
      this.env.journal(`demande refusée : ${v.causes.join(', ')}`);
      return this.repondre(jeton, 'refus', v.causes);
    }

    // 1. recalcul de l'état complet ; il est aussi publié.
    const etat = this.calculerEtat();
    const causes = [...etat.causes];
    if (etat.verdict !== 'repos' && causes.length === 0) causes.push(`fenêtre ${etat.verdict}`);
    // 2. relecture de `status` de chaque session listée.
    causes.push(...(await verifierSessions(this.env.dossierSessions, v.demande.sessions_claude)));
    try {
      await this.ecrireSerie(this.cheminEtat, JSON.stringify(etat, null, 2));
    } catch {
      /* l'état sera republié au battement */
    }

    if (etat.verdict === 'repos' && causes.length === 0) {
      // 3. réponse `fermeture` écrite d'abord, puis la seule commande autorisée.
      const r = await this.repondre(jeton, 'fermeture', []);
      this.fermetureLancee = true;
      this.env.journal('fermeture de la fenêtre');
      try {
        await this.env.fermerFenetre();
      } catch (e) {
        this.env.journal(`fermeture impossible : ${(e as Error).message}`);
      } finally {
        // Si VS Code a renoncé (dialogue annulé), les demandes suivantes restent traitées.
        this.fermetureLancee = false;
      }
      return r;
    }
    // 4. refus, rien n'est fermé.
    this.env.journal(`fermeture refusée : ${causes.join(', ')}`);
    return this.repondre(jeton, 'refus', causes);
  }
}
