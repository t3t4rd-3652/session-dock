// Calcul du verdict de repos d'une fenêtre : fonction pure, sans VS Code (protocole v1, § etat-<pid>.json).

export type Verdict = 'repos' | 'occupe' | 'inconnu';

/** Compteurs relevés dans la fenêtre. `null` : le relevé a échoué. */
export interface Releve {
  documents_modifies: number;
  sans_titre_non_vides: number;
  terminaux: {
    total: number;
    commande_en_cours: number;
    sans_integration_shell: number;
    /** Terminaux existant à l'activation, sans début ni fin d'exécution observés depuis. */
    anterieurs_activation: number;
  };
  /** Terminaux vivants sans intégration shell, encore dans leur délai de grâce de 5 s (hors protocole : non publié). */
  terminaux_en_grace: number;
  taches: number;
  debogage: boolean;
}

export interface Decision {
  verdict: Verdict;
  causes: string[];
}

function pluriel(n: number, un: string, plusieurs: string): string {
  return `${n} ${n > 1 ? plusieurs : un}`;
}

/**
 * Règle (choix documenté dans README.md, § Interprétations) :
 * - `occupe` dès qu'un état actif connu existe, même s'il y a aussi de l'inconnu ;
 * - sinon `inconnu` si un terminal est sans intégration shell, encore dans son délai de grâce,
 *   antérieur à l'activation sans exécution observée, ou si le relevé a échoué ;
 * - sinon `repos`.
 * Les causes listent tout ce qui empêche le repos, inconnu compris.
 */
export function calculerVerdict(releve: Releve | null): Decision {
  if (releve === null) {
    return { verdict: 'inconnu', causes: ['état non calculé'] };
  }
  const causes: string[] = [];
  let occupe = false;
  let inconnu = false;

  if (releve.documents_modifies > 0) {
    occupe = true;
    causes.push(pluriel(releve.documents_modifies, 'document modifié', 'documents modifiés'));
  }
  if (releve.sans_titre_non_vides > 0) {
    occupe = true;
    causes.push(pluriel(releve.sans_titre_non_vides, 'onglet sans titre non vide', 'onglets sans titre non vides'));
  }
  if (releve.terminaux.commande_en_cours > 0) {
    occupe = true;
    causes.push(pluriel(releve.terminaux.commande_en_cours, 'terminal avec une commande en cours', 'terminaux avec une commande en cours'));
  }
  if (releve.taches > 0) {
    occupe = true;
    causes.push(pluriel(releve.taches, 'tâche en cours', 'tâches en cours'));
  }
  if (releve.debogage) {
    occupe = true;
    causes.push('débogage en cours');
  }
  if (releve.terminaux.sans_integration_shell > 0) {
    inconnu = true;
    causes.push(
      pluriel(
        releve.terminaux.sans_integration_shell,
        'terminal sans intégration shell (activité inconnue)',
        'terminaux sans intégration shell (activité inconnue)',
      ),
    );
  }
  if (releve.terminaux.anterieurs_activation > 0) {
    inconnu = true;
    causes.push(
      pluriel(
        releve.terminaux.anterieurs_activation,
        'terminal ouvert avant le compagnon (activité inconnue)',
        'terminaux ouverts avant le compagnon (activité inconnue)',
      ),
    );
  }
  if (releve.terminaux_en_grace > 0) {
    inconnu = true;
    causes.push(
      pluriel(
        releve.terminaux_en_grace,
        "terminal en cours d'ouverture (activité inconnue)",
        "terminaux en cours d'ouverture (activité inconnue)",
      ),
    );
  }

  const valeurs = [
    releve.documents_modifies,
    releve.sans_titre_non_vides,
    releve.terminaux.commande_en_cours,
    releve.terminaux.sans_integration_shell,
    releve.terminaux.anterieurs_activation,
    releve.terminaux_en_grace,
    releve.taches,
  ];
  if (valeurs.some((v) => !Number.isInteger(v) || v < 0)) {
    return { verdict: 'inconnu', causes: ['état non calculé'] };
  }

  const verdict: Verdict = occupe ? 'occupe' : inconnu ? 'inconnu' : 'repos';
  return { verdict, causes };
}
