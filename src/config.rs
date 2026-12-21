//! Emplacements utilisés par Session Dock. Tous sont réglables (options de la ligne de commande ou variables
//! d'environnement), pour les tests et les essais dans une instance VS Code ou Zed isolée ; les valeurs réelles ne
//! servent que si rien n'est donné.

use crate::vscode::CommandeCode;
use crate::zed::CommandeZed;
use std::path::PathBuf;

/// Dossier de l'application sous `%LOCALAPPDATA%` (données et dossier d'échange du compagnon).
pub const DOSSIER_APPLI: &str = "session-dock";

#[derive(Debug, Clone)]
pub struct Sources {
    /// `~/.claude` (lecture seule).
    pub racine_claude: PathBuf,
    /// Dossier d'échange du compagnon (`%LOCALAPPDATA%\session-dock\compagnon`).
    pub dossier_compagnon: PathBuf,
    /// Base des journaux VS Code (`%APPDATA%\Code\logs`, ou `<user-data-dir>\logs`).
    pub logs_vscode: Option<PathBuf>,
    /// Catalogue et journal des actions.
    pub donnees: PathBuf,
    pub code: Option<CommandeCode>,
    /// CLI de Zed (`bin\zed.exe`), `None` si Zed n'est pas installé.
    pub zed: Option<CommandeZed>,
    /// Données de Zed (`%LOCALAPPDATA%\Zed`, ou `--user-data-dir` des arguments de Zed) : sa base
    /// `db\0-stable\db.sqlite`, que la synchro des fils modifie (`zed_synchro`).
    pub zed_donnees: PathBuf,
    /// États des espaces de travail de VS Code (`%APPDATA%\Code\User\workspaceStorage`, ou
    /// `<user-data-dir>\User\workspaceStorage`), lus pour les onglets Claude (`onglets_vscode`).
    pub stockage_vscode: PathBuf,
}

/// Valeur de `--user-data-dir` dans des arguments d'éditeur (`--user-data-dir D` ou `--user-data-dir=D`).
pub fn user_data_dir(args: &[String]) -> Option<PathBuf> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--user-data-dir" {
            return it.next().map(PathBuf::from);
        }
        if let Some(v) = a.strip_prefix("--user-data-dir=") {
            return Some(PathBuf::from(v));
        }
    }
    None
}

fn env_chemin(v: &str) -> Option<PathBuf> {
    std::env::var_os(v)
        .filter(|x| !x.is_empty())
        .map(PathBuf::from)
}

fn profil() -> PathBuf {
    env_chemin("USERPROFILE")
        .or_else(|| env_chemin("HOME"))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Options brutes (ligne de commande), complétées par l'environnement puis les valeurs par défaut.
#[derive(Debug, Clone, Default)]
pub struct Reglage {
    pub racine_claude: Option<PathBuf>,
    pub dossier_compagnon: Option<PathBuf>,
    pub logs_vscode: Option<PathBuf>,
    pub donnees: Option<PathBuf>,
    pub code_exe: Option<PathBuf>,
    pub code_args: Vec<String>,
    pub zed_exe: Option<PathBuf>,
    pub zed_args: Vec<String>,
    pub zed_donnees: Option<PathBuf>,
    pub stockage_vscode: Option<PathBuf>,
}

impl Reglage {
    pub fn resoudre(self) -> Sources {
        let racine_claude = self
            .racine_claude
            .or_else(|| env_chemin("SESSION_DOCK_RACINE_CLAUDE"))
            .unwrap_or_else(|| profil().join(".claude"));
        let dossier_compagnon = self
            .dossier_compagnon
            .or_else(|| env_chemin("SESSION_DOCK_COMPAGNON"))
            .unwrap_or_else(|| {
                env_chemin("LOCALAPPDATA")
                    .unwrap_or_else(|| profil().join("AppData").join("Local"))
                    .join(DOSSIER_APPLI)
                    .join("compagnon")
            });
        let donnees = self
            .donnees
            .or_else(|| env_chemin("SESSION_DOCK_DONNEES"))
            .unwrap_or_else(|| {
                env_chemin("LOCALAPPDATA")
                    .unwrap_or_else(|| profil().join("AppData").join("Local"))
                    .join(DOSSIER_APPLI)
                    .join("donnees")
            });
        let args = args_ou_env(self.code_args, "SESSION_DOCK_CODE_ARGS");
        let stockage_vscode = self
            .stockage_vscode
            .or_else(|| env_chemin("SESSION_DOCK_STOCKAGE_VSCODE"))
            .unwrap_or_else(|| {
                user_data_dir(&args)
                    .unwrap_or_else(|| {
                        env_chemin("APPDATA")
                            .unwrap_or_else(|| profil().join("AppData").join("Roaming"))
                            .join("Code")
                    })
                    .join("User")
                    .join("workspaceStorage")
            });
        let code = CommandeCode::trouver(
            self.code_exe
                .or_else(|| env_chemin("SESSION_DOCK_CODE_EXE")),
            args,
        );
        let logs_vscode = self
            .logs_vscode
            .or_else(|| env_chemin("SESSION_DOCK_LOGS_VSCODE"))
            .or_else(|| code.as_ref().and_then(CommandeCode::dossier_logs));
        let zed_args = args_ou_env(self.zed_args, "SESSION_DOCK_ZED_ARGS");
        let zed_donnees = self
            .zed_donnees
            .or_else(|| env_chemin("SESSION_DOCK_ZED_DONNEES"))
            .or_else(|| user_data_dir(&zed_args))
            .unwrap_or_else(|| {
                env_chemin("LOCALAPPDATA")
                    .unwrap_or_else(|| profil().join("AppData").join("Local"))
                    .join("Zed")
            });
        let zed = CommandeZed::trouver(
            self.zed_exe.or_else(|| env_chemin("SESSION_DOCK_ZED_EXE")),
            zed_args,
        );
        Sources {
            racine_claude,
            dossier_compagnon,
            logs_vscode,
            donnees,
            code,
            zed,
            zed_donnees,
            stockage_vscode,
        }
    }
}

/// Arguments donnés, sinon ceux de la variable `var` (séparateur « | » : les chemins peuvent contenir
/// des espaces).
fn args_ou_env(args: Vec<String>, var: &str) -> Vec<String> {
    if !args.is_empty() {
        return args;
    }
    std::env::var(var)
        .map(|v| {
            v.split('|')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_explicites_prioritaires() {
        let s = Reglage {
            racine_claude: Some("C:\\T\\claude".into()),
            dossier_compagnon: Some("C:\\T\\comp".into()),
            donnees: Some("C:\\T\\donnees".into()),
            code_exe: Some("C:\\T\\Code.exe".into()),
            code_args: vec!["--user-data-dir".into(), "C:\\T\\ud".into()],
            ..Default::default()
        }
        .resoudre();
        assert_eq!(s.racine_claude, PathBuf::from("C:\\T\\claude"));
        assert_eq!(s.dossier_compagnon, PathBuf::from("C:\\T\\comp"));
        assert_eq!(s.donnees, PathBuf::from("C:\\T\\donnees"));
        // journaux déduits de --user-data-dir (instance isolée)
        assert_eq!(s.logs_vscode, Some(PathBuf::from("C:\\T\\ud").join("logs")));
        // état des espaces de travail aussi
        assert_eq!(
            s.stockage_vscode,
            PathBuf::from("C:\\T\\ud")
                .join("User")
                .join("workspaceStorage")
        );
    }

    #[test]
    fn donnees_de_zed_et_stockage_vscode() {
        // --user-data-dir des arguments de Zed (instance isolée), même sans CLI trouvée
        let s = Reglage {
            zed_exe: Some(PathBuf::from("C:\\T\\absent\\zed.exe")),
            zed_args: vec!["--user-data-dir=C:\\T\\zed".into()],
            ..Default::default()
        }
        .resoudre();
        assert_eq!(s.zed_donnees, PathBuf::from("C:\\T\\zed"));
        // options explicites prioritaires sur les arguments
        let s = Reglage {
            zed_exe: Some(PathBuf::from("C:\\T\\absent\\zed.exe")),
            zed_args: vec!["--user-data-dir".into(), "C:\\T\\zed".into()],
            zed_donnees: Some("C:\\T\\autre".into()),
            stockage_vscode: Some("C:\\T\\ws".into()),
            ..Default::default()
        }
        .resoudre();
        assert_eq!(s.zed_donnees, PathBuf::from("C:\\T\\autre"));
        assert_eq!(s.stockage_vscode, PathBuf::from("C:\\T\\ws"));
        assert_eq!(user_data_dir(&["--x".into()]), None);
    }

    #[test]
    fn zed_impose_absent_ou_present() {
        let t = tempfile::tempdir().unwrap();
        // CLI imposée absente : Zed non installé, même s'il l'est sur le poste
        let s = Reglage {
            zed_exe: Some(t.path().join("absent").join("zed.exe")),
            ..Default::default()
        }
        .resoudre();
        assert_eq!(s.zed, None);
        let cli = t.path().join("zed.exe");
        std::fs::write(&cli, b"").unwrap();
        let s = Reglage {
            zed_exe: Some(cli.clone()),
            zed_args: vec!["--user-data-dir".into(), "C:\\T\\zed".into()],
            ..Default::default()
        }
        .resoudre();
        let z = s.zed.expect("CLI imposée présente");
        assert_eq!(z.exe, cli);
        assert_eq!(z.args, vec!["--user-data-dir", "C:\\T\\zed"]);
    }
}
