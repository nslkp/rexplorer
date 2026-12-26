//! What can be installed, and the ordered steps a selection turns into.

use std::collections::BTreeSet;

use clap::ValueEnum;
use rexplorer_core::service;

/// One installable option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum Component {
    RestorePoint,
    Debloat,
    Shell,
    ContextMenu,
    TaskManager,
    Service,
    Windows,
    Logon,
}

impl Component {
    pub const ALL: [Self; 8] = [
        Self::RestorePoint,
        Self::Debloat,
        Self::Shell,
        Self::ContextMenu,
        Self::TaskManager,
        Self::Service,
        Self::Windows,
        Self::Logon,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::RestorePoint => "Point de restauration",
            Self::Debloat => "Alléger Windows",
            Self::Shell => "Bureau Rexplorer",
            Self::ContextMenu => "Menu du clic droit",
            Self::TaskManager => "Gestionnaire des tâches",
            Self::Service => "Service Rexplorer",
            Self::Windows => "Style des fenêtres",
            Self::Logon => "Écran de connexion",
        }
    }

    pub const fn detail(self) -> &'static str {
        match self {
            Self::RestorePoint => "Windows garde une copie de ses réglages avant l'installation.",
            Self::Debloat => {
                "Coupe les widgets, les suggestions, Copilot et la recherche web. \
                 Aucune application n'est supprimée."
            }
            Self::Shell => "Barre supérieure et dock à la place de la barre des tâches.",
            Self::ContextMenu => "Un menu en verre, avec le menu Windows à portée de clic.",
            Self::TaskManager => "S'ouvre avec Ctrl+Maj+Échap. Celui de Windows reste intact.",
            Self::Service => "Applique le style des fenêtres et de l'écran de connexion.",
            Self::Windows => "Bordures, ombres et boutons de toutes les applications.",
            Self::Logon => "Nouvelle apparence. Ton mot de passe reste géré par Windows.",
        }
    }

    /// Whether the option can really be installed.
    ///
    /// The other programs are still empty: making one of them the Windows shell or Task Manager
    /// would leave a black screen. Each is added here once it is written and tested in a VM.
    pub const fn is_ready(self) -> bool {
        matches!(self, Self::RestorePoint | Self::Debloat)
    }

    const fn requires(self) -> Option<Self> {
        match self {
            Self::ContextMenu => Some(Self::Shell),
            Self::Windows | Self::Logon => Some(Self::Service),
            _ => None,
        }
    }
}

/// Selected options, kept consistent with their dependencies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection(BTreeSet<Component>);

impl Selection {
    /// Everything usable: all options in a simulation, only the ready ones otherwise.
    pub fn recommended(dry_run: bool) -> Self {
        Self(
            Component::ALL
                .into_iter()
                .filter(|component| dry_run || component.is_ready())
                .collect(),
        )
    }

    pub fn from_components(components: &[Component]) -> Self {
        let mut selection = Self(BTreeSet::new());
        for &component in components {
            selection.set(component, true);
        }
        selection
    }

    pub fn contains(&self, component: Component) -> bool {
        self.0.contains(&component)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Turns an option on with what it needs, or off with what needs it.
    pub fn set(&mut self, component: Component, on: bool) {
        if on {
            self.0.insert(component);
            self.0.extend(component.requires());
        } else {
            self.0.remove(&component);
            self.0.retain(|other| other.requires() != Some(component));
        }
    }

    /// First selected option that cannot be installed yet.
    pub fn first_not_ready(&self) -> Option<Component> {
        self.0
            .iter()
            .copied()
            .find(|component| !component.is_ready())
    }

    /// Comma-separated form accepted by `--apply`.
    pub fn to_arg(&self) -> String {
        self.0
            .iter()
            .filter_map(ValueEnum::to_possible_value)
            .map(|value| value.get_name().to_owned())
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Ordered steps: safety first, the Windows shell last.
    pub fn steps(&self) -> Vec<Step> {
        let mut steps = Vec::new();
        if self.contains(Component::RestorePoint) {
            steps.push(Step::RestorePoint);
        }
        // Not optional: the rollback relies on it.
        steps.push(Step::Backup);
        steps.push(Step::Deploy);
        for (component, step) in [
            (Component::Debloat, Step::Debloat),
            (Component::ContextMenu, Step::ContextMenu),
            (Component::TaskManager, Step::TaskManager),
            (Component::Service, Step::Service),
            (Component::Shell, Step::Shell),
        ] {
            if self.contains(component) {
                steps.push(step);
            }
        }
        steps.push(Step::Welcome);
        steps
    }

    /// Files to copy next to the installed setup program.
    pub fn files(&self) -> Vec<&'static str> {
        let mut files = vec![service::SETUP_EXE_NAME];
        for (component, name) in [
            (Component::TaskManager, service::TASKMGR_EXE_NAME),
            (Component::Service, service::SERVICE_EXE_NAME),
            (Component::Windows, service::DWM_DLL_NAME),
            (Component::Logon, service::LOGON_DLL_NAME),
        ] {
            if self.contains(component) {
                files.push(name);
            }
        }
        files
    }
}

/// One unit of installation work, shown as a line on the progress screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    RestorePoint,
    Backup,
    Deploy,
    Debloat,
    ContextMenu,
    TaskManager,
    Service,
    Shell,
    Welcome,
}

impl Step {
    pub const fn label(self) -> &'static str {
        match self {
            Self::RestorePoint => "Créer le point de restauration",
            Self::Backup => "Sauvegarder les réglages actuels",
            Self::Deploy => "Copier Rexplorer",
            Self::Debloat => "Alléger Windows",
            Self::ContextMenu => "Activer le menu du clic droit",
            Self::TaskManager => "Installer le gestionnaire des tâches",
            Self::Service => "Démarrer le service",
            Self::Shell => "Installer le bureau",
            Self::Welcome => "Préparer l'écran de bienvenue",
        }
    }

    /// `false` for the steps that only save things, before Windows is modified.
    pub const fn modifies_windows(self) -> bool {
        !matches!(self, Self::RestorePoint | Self::Backup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependencies_follow_the_toggles() {
        let mut selection = Selection::from_components(&[Component::Logon]);
        assert!(selection.contains(Component::Service));
        selection.set(Component::Service, false);
        assert!(selection.is_empty());
    }

    #[test]
    fn windows_is_only_modified_after_the_backup() {
        let steps = Selection::recommended(true).steps();
        let backup = steps.iter().position(|&step| step == Step::Backup);
        let first_change = steps.iter().position(|step| step.modifies_windows());
        assert!(backup.is_some() && backup < first_change);
    }

    #[test]
    fn real_installs_never_preselect_unfinished_programs() {
        assert_eq!(Selection::recommended(false).first_not_ready(), None);
        assert!(!Selection::recommended(false).contains(Component::Shell));
    }

    #[test]
    fn selection_survives_the_elevated_relaunch() {
        let selection = Selection::recommended(true);
        let parsed: Vec<_> = selection
            .to_arg()
            .split(',')
            .map(|name| Component::from_str(name, false).expect("known component"))
            .collect();
        assert_eq!(Selection::from_components(&parsed), selection);
    }
}
