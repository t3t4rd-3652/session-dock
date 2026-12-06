"""Jeu de démonstration de Session Dock : projets et conversations FICTIFS, pour des captures publiables
(aucune donnée réelle). Rien n'est écrit hors de <dest>.

  py -I scripts/jeu-demo.py creer <dest>    transcriptions fictives sous <dest>/claude, dossiers sous <dest>/projets
  py -I scripts/jeu-demo.py finir <dest>    après un premier « liste » : épingle deux projets dans
                                            <dest>/donnees/catalogue.json et efface une transcription
                                            (la session passe « effacée »)

Lancer ensuite : session-dock --racine-claude <dest>/claude --donnees <dest>/donnees
  --compagnon <dest>/compagnon --logs-vscode <dest>/logs --code-exe <dest>/absent/Code.exe
"""

import json
import os
import re
import sys
import time
import uuid
from pathlib import Path

JOUR = 86400
# (projet, titre, premier message, dernier message, âge de la dernière activité en s, origine)
SESSIONS = [
    ("session-dock", "Refonte de l'interface en deux volets", "Refais l'interface pour qu'elle soit plus agréable", "Les captures claires et sombres sont prêtes", 7 * 60, "claude-vscode"),
    ("session-dock", "Icône et métadonnées de l'exe", "Ajoute une icône et les informations de version", "La ressource Windows est compilée par build.rs", 3 * 3600, "claude-vscode"),
    ("session-dock", "Protocole compagnon : fermeture au repos", "Vérifie la fermeture sans perte", "Fermeture confirmée en 1,2 s", 2 * JOUR, "claude-vscode"),
    ("api-facturation", "Export CSV des factures du trimestre", "Ajoute un export CSV filtré par trimestre", "18 tests verts, export en 80 ms", 25 * 60, "claude-vscode"),
    ("api-facturation", "Validation TVA intracommunautaire", "Contrôle les numéros de TVA avec VIES", "Cache de 24 h ajouté, tests verts", 26 * 3600, "claude-vscode"),
    ("api-facturation", "Audit des délais des webhooks", "Pourquoi certains webhooks arrivent en retard ?", "Délai ramené à 2 s, file de reprise ajoutée", 361 * JOUR, "cli"),
    ("site-vitrine", "Optimisation des images WebP", "Convertis les photos du portfolio en WebP", "Poids total réduit de 14 Mo à 1,8 Mo", 5 * JOUR, "claude-vscode"),
    ("site-vitrine", "Formulaire de contact accessible", "Rends le formulaire utilisable au clavier", "Contrastes et ordre de tabulation corrigés", 9 * JOUR, "claude-vscode"),
    ("site-vitrine", "Maquette initiale de la grille", "Propose une grille CSS pour la page d'accueil", "Grille validée", 40 * JOUR, "claude-vscode"),
    ("homelab", "Renouvellement des certificats TLS", "Le défi DNS-01 échoue sur le domaine interne", "Zone rechargée, renouvellement automatique validé", 50 * 60, "claude-vscode"),
    ("homelab", "Sauvegardes Borg vers le NAS", "Planifie une sauvegarde chiffrée quotidienne", "Première sauvegarde complète en 12 min", 4 * JOUR, "cli"),
    ("homelab", "Tableau de bord des disques", "Ajoute des alertes sur l'usure des disques", "Deux alertes configurées", 12 * JOUR, "claude-vscode"),
    ("notes-perso", "Plan de révision réseau", "Fais-moi un plan de révision pour l'examen", "Plan sur 3 semaines prêt", 6 * JOUR, "claude-vscode"),
    ("notes-perso", "Résumé du chapitre routage", "Résume le chapitre sur OSPF", "Fiche d'une page terminée", 20 * JOUR, "claude-vscode"),
]
EPINGLES = ["session-dock", "api-facturation"]
A_EFFACER = "Maquette initiale de la grille"


def iso(t):
    return time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(t))


def ligne(o):
    return json.dumps(o, ensure_ascii=False) + "\n"


def creer(dest: Path):
    maintenant = time.time()
    for projet, titre, premier, dernier, age, origine in SESSIONS:
        dossier = dest / "projets" / projet
        dossier.mkdir(parents=True, exist_ok=True)
        cwd = str(dossier)
        encode = re.sub(r"[^A-Za-z0-9]", "-", cwd)
        rep = dest / "claude" / "projects" / encode
        rep.mkdir(parents=True, exist_ok=True)
        sid = str(uuid.uuid5(uuid.NAMESPACE_URL, f"demo/{projet}/{titre}"))
        fin = maintenant - age
        debut = fin - 1800
        base = {"parentUuid": None, "isSidechain": False, "cwd": cwd, "sessionId": sid, "entrypoint": origine}
        contenu = (
            ligne({**base, "type": "user", "message": {"role": "user", "content": premier}, "timestamp": iso(debut)})
            + ligne({**base, "type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "D'accord."}]}, "timestamp": iso(debut + 60)})
            + ligne({**base, "type": "user", "message": {"role": "user", "content": dernier}, "timestamp": iso(fin)})
            + ligne({"type": "ai-title", "aiTitle": titre, "sessionId": sid})
        )
        f = rep / f"{sid}.jsonl"
        f.write_text(contenu, encoding="utf-8")
        os.utime(f, (fin, fin))
    for d in ["donnees", "compagnon", "logs"]:
        (dest / d).mkdir(parents=True, exist_ok=True)
    print(f"{len(SESSIONS)} sessions fictives sous {dest / 'claude'}")


def finir(dest: Path):
    cat = dest / "donnees" / "catalogue.json"
    c = json.loads(cat.read_text(encoding="utf-8"))
    for p in c.get("projets", []):
        if p.get("nom") in EPINGLES:
            p["epingle"] = True
    cat.write_text(json.dumps(c, ensure_ascii=False, indent=2), encoding="utf-8")
    sid = str(uuid.uuid5(uuid.NAMESPACE_URL, f"demo/site-vitrine/{A_EFFACER}"))
    for f in (dest / "claude" / "projects").rglob(f"{sid}.jsonl"):
        f.unlink()
        print(f"transcription effacée : {f.name}")
    print("projets épinglés : " + ", ".join(EPINGLES))


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    if len(sys.argv) != 3 or sys.argv[1] not in ("creer", "finir"):
        print(__doc__)
        sys.exit(2)
    {"creer": creer, "finir": finir}[sys.argv[1]](Path(sys.argv[2]).resolve())
