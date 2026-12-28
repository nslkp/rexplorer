//! Drives of the PC.

use std::path::PathBuf;

use sysinfo::{DiskRefreshKind, Disks};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    pub root: PathBuf,
    /// Name given by the user; often empty.
    pub name: String,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
}

impl Drive {
    /// Such as `Windows (C:)`.
    pub fn label(&self, unnamed: &str) -> String {
        let name = if self.name.is_empty() {
            unnamed
        } else {
            &self.name
        };
        let letter = self.root.to_string_lossy();
        format!("{name} ({})", letter.trim_end_matches('\\'))
    }

    #[allow(clippy::cast_precision_loss)] // A gauge does not need every byte.
    pub fn fill(&self) -> f32 {
        1.0 - self.free as f32 / self.total.max(1) as f32
    }
}

/// Lists the drives that can be opened. Blocks while a sleeping drive starts.
pub fn list() -> Vec<Drive> {
    let kind = DiskRefreshKind::nothing().with_storage();
    let disks = match Disks::new_with_refreshed_list_specifics(kind) {
        Ok(disks) => disks,
        Err(err) => {
            tracing::warn!(%err, "Drives not readable");
            return Vec::new();
        }
    };
    let mut drives: Vec<Drive> = disks
        .iter()
        .filter(|disk| disk.total_space() > 0)
        .map(|disk| Drive {
            root: disk.mount_point().to_path_buf(),
            name: disk.name().to_string_lossy().into_owned(),
            total: disk.total_space(),
            free: disk.available_space(),
            removable: disk.is_removable(),
        })
        .collect();
    drives.sort_by(|a, b| a.root.cmp(&b.root));
    drives.dedup_by(|a, b| a.root == b.root);
    drives
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_system_drive() {
        let drives = list();
        let system = std::env::var("SystemDrive").expect("set by Windows") + "\\";
        let drive = drives
            .iter()
            .find(|drive| drive.root == *system)
            .expect("system drive");
        assert!(drive.total > drive.free && (0.0..=1.0).contains(&drive.fill()));
        assert!(drive.label("Disk").ends_with(":)"));
    }
}
