//! Folders of an archive, to walk through without extracting anything.

use std::collections::{BTreeMap, HashSet};

use super::Contents;

#[derive(Debug, Clone, Default)]
struct Node {
    is_dir: bool,
    /// Of everything inside, for a folder.
    size: u64,
    children: BTreeMap<String, Node>,
}

impl Node {
    fn measure(&mut self) -> u64 {
        if self.is_dir {
            self.size = self.children.values_mut().map(Self::measure).sum();
        }
        self.size
    }
}

/// Line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Path of a folder, that identifies it.
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub is_open: bool,
    pub size: u64,
    pub depth: u16,
}

#[derive(Debug, Clone, Default)]
pub struct Tree {
    root: Node,
    open: HashSet<String>,
    /// What shows, from top to bottom.
    pub lines: Vec<Line>,
    pub files: usize,
    pub size: u64,
}

impl Tree {
    pub fn new(contents: Contents) -> Self {
        let mut tree = Self::default();
        tree.root.is_dir = true;
        for item in contents.items {
            let mut node = &mut tree.root;
            for part in item.path.split('/').filter(|part| !part.is_empty()) {
                // The folders themselves are often left out of the list.
                node.is_dir = true;
                node = node.children.entry(part.to_owned()).or_default();
            }
            node.is_dir |= item.is_dir;
            if !item.is_dir {
                node.size = item.size;
                tree.files += 1;
            }
        }
        tree.size = tree.root.measure();
        // A folder alone hides everything.
        let mut path = String::new();
        let mut node = &tree.root;
        while let (Some((name, only)), 1) = (node.children.first_key_value(), node.children.len()) {
            if !only.is_dir {
                break;
            }
            path = join(&path, name);
            tree.open.insert(path.clone());
            node = only;
        }
        tree.refresh();
        tree
    }

    /// Opens or closes the folder at `path`.
    pub fn toggle(&mut self, path: &str) {
        if !self.open.remove(path) {
            self.open.insert(path.to_owned());
        }
        self.refresh();
    }

    fn refresh(&mut self) {
        let mut lines = Vec::new();
        list(&self.root, "", 0, &self.open, &mut lines);
        self.lines = lines;
    }
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

fn list(node: &Node, folder: &str, depth: u16, open: &HashSet<String>, lines: &mut Vec<Line>) {
    let mut children: Vec<_> = node.children.iter().collect();
    children.sort_by_cached_key(|(name, node)| (!node.is_dir, name.to_lowercase()));
    for (name, child) in children {
        let path = join(folder, name);
        let is_open = child.is_dir && open.contains(&path);
        lines.push(Line {
            path: path.clone(),
            name: name.clone(),
            is_dir: child.is_dir,
            is_open,
            size: child.size,
            depth,
        });
        if is_open {
            list(child, &path, depth.saturating_add(1), open, lines);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Item;

    #[test]
    fn folders_open_and_close() {
        let item = |path: &str, size| Item {
            path: path.to_owned(),
            is_dir: false,
            size,
            date: None,
        };
        let mut tree = Tree::new(Contents {
            items: vec![
                item("projet/z.txt", 5),
                item("projet/src/b.rs", 10),
                item("projet/src/A.rs", 1),
            ],
            more: false,
        });
        let names = |tree: &Tree| -> Vec<String> {
            tree.lines.iter().map(|line| line.name.clone()).collect()
        };
        assert_eq!((tree.files, tree.size), (3, 16));
        assert_eq!(names(&tree), ["projet", "src", "z.txt"]);
        assert_eq!(tree.lines[1].size, 11);
        tree.toggle("projet/src");
        assert_eq!(names(&tree), ["projet", "src", "A.rs", "b.rs", "z.txt"]);
        assert_eq!(tree.lines[2].depth, 2);
        tree.toggle("projet");
        assert_eq!(names(&tree), ["projet"]);
    }
}
