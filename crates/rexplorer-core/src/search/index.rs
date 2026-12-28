//! Names of every file of one drive, in memory.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::thread;

use memchr::memmem::Finder;

use super::query::{Query, fold};

/// Folders inside folders, at most. Only reached by a damaged index.
const DEEPEST: usize = 512;
/// Space lost to removed names before the index is packed again.
const WASTE: usize = 4 * 1024 * 1024;

/// Items from this number on are other places of a file that has several (hard links).
const LINK: u32 = 1 << 31;

const PRESENT: u8 = 1;
const DIRECTORY: u8 = 2;
const HIDDEN: u8 = 4;

/// One file or folder to put in the index.
#[derive(Debug, Clone, Copy)]
pub struct Node<'a> {
    /// Number of the folder that holds it.
    pub parent: u32,
    pub name: &'a str,
    pub is_dir: bool,
    pub hidden: bool,
}

/// Item found, by number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    /// Lower is better.
    pub rank: u32,
    pub item: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Item {
    parent: u32,
    /// Position in `starts`.
    name: u32,
    flags: u8,
}

/// Every name of a drive, one after the other, so that a search is a single pass over memory.
///
/// Items are designated by a number chosen by the caller: their place in the file table of the
/// drive, for NTFS.
#[derive(Debug, Default)]
pub struct Index {
    root: PathBuf,
    root_item: u32,
    items: Vec<Item>,
    /// Other places of files, numbered from [`LINK`].
    links: Vec<Item>,
    /// Which of `links` belong to a file.
    links_of: HashMap<u32, Vec<u32>>,
    /// Places left in `links` by files that are gone.
    free_links: Vec<u32>,
    /// Names as they are written, and as they are compared, each followed by a zero.
    names: Vec<u8>,
    folded: Vec<u8>,
    /// Where each name begins in `names` and `folded`, and the item it belongs to.
    starts: Vec<(u32, u32, u32)>,
    count: usize,
    wasted: usize,
}

impl Index {
    /// Empty index of the drive `root`, whose top folder is the item `root_item`.
    #[must_use]
    pub fn new(root: PathBuf, root_item: u32) -> Self {
        Self {
            root,
            root_item,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Number of files and folders.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Adds the item `number`, or changes it.
    pub fn set(&mut self, number: u32, node: Node<'_>) {
        if number < LINK {
            self.write(number, node);
        }
    }

    /// Tells every place of a file that has several.
    pub fn set_places(&mut self, number: u32, places: &[Node<'_>]) {
        let Some((first, others)) = places.split_first().filter(|_| number < LINK) else {
            return;
        };
        self.write(number, *first);
        for link in self.links_of.remove(&number).unwrap_or_default() {
            self.erase(link);
            self.free_links.push(link);
        }
        let mut links = Vec::new();
        for place in others {
            let next = u32::try_from(self.links.len()).unwrap_or(LINK) | LINK;
            let link = self.free_links.pop().unwrap_or(next);
            self.write(link, *place);
            links.push(link);
        }
        if !links.is_empty() {
            self.links_of.insert(number, links);
        }
        self.pack_if_needed();
    }

    /// The file is known to have several places.
    #[must_use]
    pub fn has_links(&self, number: u32) -> bool {
        self.links_of.contains_key(&number)
    }

    fn slot(&mut self, number: u32) -> &mut Item {
        let (items, place) = if number < LINK {
            (&mut self.items, number as usize)
        } else {
            (&mut self.links, (number - LINK) as usize)
        };
        if place >= items.len() {
            items.resize(place + 1, Item::default());
        }
        &mut items[place]
    }

    fn write(&mut self, number: u32, node: Node<'_>) {
        // Names never contain a zero; without this check one would shift all the others.
        if number == self.root_item || node.name.is_empty() || node.name.contains('\0') {
            return;
        }
        let mut flags = PRESENT;
        if node.is_dir {
            flags |= DIRECTORY;
        }
        if node.hidden {
            flags |= HIDDEN;
        }
        let former = *self.slot(number);
        if former.flags & PRESENT != 0 {
            if self.name_of(former) == node.name.as_bytes() {
                *self.slot(number) = Item {
                    parent: node.parent,
                    flags,
                    ..former
                };
                return;
            }
            self.wasted += self.name_of(former).len();
        } else {
            self.count += 1;
        }
        let (Ok(name), Ok(start), Ok(folded)) = (
            u32::try_from(self.starts.len()),
            u32::try_from(self.names.len()),
            u32::try_from(self.folded.len()),
        ) else {
            // Four billion bytes of names: no drive has them.
            self.slot(number).flags = 0;
            return;
        };
        self.starts.push((start, folded, number));
        self.names.extend(node.name.bytes());
        self.names.push(0);
        fold(node.name, &mut self.folded);
        self.folded.push(0);
        *self.slot(number) = Item {
            parent: node.parent,
            name,
            flags,
        };
        if number < LINK {
            self.pack_if_needed();
        }
    }

    /// Removes the item `number`. What it contained disappears with it.
    pub fn remove(&mut self, number: u32) {
        for link in self.links_of.remove(&number).unwrap_or_default() {
            self.erase(link);
            self.free_links.push(link);
        }
        self.erase(number);
        self.pack_if_needed();
    }

    fn erase(&mut self, number: u32) {
        if let Some(item) = self.present(number) {
            self.wasted += self.name_of(item).len();
            self.count -= 1;
            self.slot(number).flags = 0;
        }
    }

    /// Writes the names again without the removed ones.
    fn pack_if_needed(&mut self) {
        if self.wasted < WASTE || self.wasted < self.names.len() / 4 {
            return;
        }
        let mut packed = Self::new(std::mem::take(&mut self.root), self.root_item);
        packed.items = vec![Item::default(); self.items.len()];
        packed.links = vec![Item::default(); self.links.len()];
        for (number, item) in (0..).zip(&self.items).chain((LINK..).zip(&self.links)) {
            if item.flags & PRESENT != 0
                && let Ok(name) = std::str::from_utf8(self.name_of(*item))
            {
                packed.write(
                    number,
                    Node {
                        parent: item.parent,
                        name,
                        is_dir: item.flags & DIRECTORY != 0,
                        hidden: item.flags & HIDDEN != 0,
                    },
                );
            }
        }
        packed.links_of = std::mem::take(&mut self.links_of);
        packed.free_links = std::mem::take(&mut self.free_links);
        *self = packed;
    }

    /// Frees the memory set aside for growing, once a drive has been read.
    pub fn shrink(&mut self) {
        self.items.shrink_to_fit();
        self.names.shrink_to_fit();
        self.folded.shrink_to_fit();
        self.starts.shrink_to_fit();
    }

    fn name_of(&self, item: Item) -> &[u8] {
        let index = item.name as usize;
        let start = self.starts[index].0 as usize;
        let end = self
            .starts
            .get(index + 1)
            .map_or(self.names.len(), |next| next.0 as usize);
        // Without the final zero.
        &self.names[start..end - 1]
    }

    fn present(&self, number: u32) -> Option<Item> {
        let item = if number < LINK {
            self.items.get(number as usize)
        } else {
            self.links.get((number - LINK) as usize)
        };
        item.copied().filter(|item| item.flags & PRESENT != 0)
    }

    #[must_use]
    pub fn is_dir(&self, number: u32) -> bool {
        self.present(number)
            .is_some_and(|item| item.flags & DIRECTORY != 0)
    }

    /// `None` when there is no such item.
    #[must_use]
    pub fn is_hidden(&self, number: u32) -> Option<bool> {
        self.present(number).map(|item| item.flags & HIDDEN != 0)
    }

    /// Full path of an item, or `None` if it, or a folder above it, is gone.
    #[must_use]
    pub fn path(&self, number: u32) -> Option<PathBuf> {
        let mut names = Vec::new();
        let mut at = number;
        while at != self.root_item {
            let item = self.present(at)?;
            names.push(std::str::from_utf8(self.name_of(item)).ok()?);
            if names.len() > DEEPEST {
                return None;
            }
            at = item.parent;
        }
        let mut path = self.root.clone();
        path.extend(names.iter().rev());
        Some(path)
    }

    /// Item at `path`, whatever its case.
    #[must_use]
    pub fn locate(&self, path: &Path) -> Option<u32> {
        let same = |a: &Path, b: &Path| {
            a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
        };
        if same(path, &self.root) {
            return Some(self.root_item);
        }
        let Some(Component::Normal(name)) = path.components().next_back() else {
            return None;
        };
        let mut folded = vec![0];
        fold(&name.to_string_lossy(), &mut folded);
        folded.push(0);
        // The very first name has no zero before it.
        let first = self.folded.starts_with(&folded[1..]).then_some(0);
        first
            .into_iter()
            .chain(
                Finder::new(&folded)
                    .find_iter(&self.folded)
                    .map(|at| at + 1),
            )
            .filter_map(|at| self.owner(self.name_at(at)))
            .find(|number| self.path(*number).is_some_and(|found| same(&found, path)))
    }

    /// Everything directly inside one of these folders, with the folder it is in.
    #[must_use]
    pub fn children(&self, folders: &HashSet<u32>) -> Vec<(u32, u32)> {
        (0..)
            .zip(&self.items)
            .filter(|(_, item)| item.flags & PRESENT != 0 && folders.contains(&item.parent))
            .map(|(number, item)| (item.parent, number))
            .collect()
    }

    /// Name of an item.
    #[must_use]
    pub fn name(&self, number: u32) -> Option<&str> {
        std::str::from_utf8(self.name_of(self.present(number)?)).ok()
    }

    /// Name that covers the position `at` of `folded`.
    fn name_at(&self, at: usize) -> usize {
        self.starts
            .partition_point(|(_, start, _)| *start as usize <= at)
            - 1
    }

    /// Item a name belongs to, unless it was renamed or removed since.
    fn owner(&self, name: usize) -> Option<u32> {
        let number = self.starts[name].2;
        self.present(number)
            .filter(|item| item.name as usize == name)
            .map(|_| number)
    }

    /// The `limit` best matches, best first, and how many there are in all. `folder` limits the
    /// search to what is below that item. `limit` may be `usize::MAX`.
    #[must_use]
    pub fn find(
        &self,
        query: &Query,
        folder: Option<u32>,
        hidden: bool,
        limit: usize,
    ) -> (Vec<Match>, usize) {
        /// Names one thread goes through, at least.
        const SHARE: usize = 100_000;
        let threads = thread::available_parallelism().map_or(1, usize::from);
        let share = self.starts.len().div_ceil(threads.min(8)).max(SHARE);
        let folder = folder.unwrap_or(self.root_item);
        let mut found: Vec<Match> = thread::scope(|scope| {
            let searches: Vec<_> = (0..self.starts.len())
                .step_by(share)
                .map(|first| {
                    let names = first..(first + share).min(self.starts.len());
                    scope.spawn(move || self.find_among(names, query, folder, hidden))
                })
                .collect();
            searches
                .into_iter()
                .filter_map(|search| search.join().ok())
                .flatten()
                .collect()
        });
        let count = found.len();
        if limit < count {
            found.select_nth_unstable(limit);
            found.truncate(limit);
        }
        found.sort_unstable();
        (found, count)
    }

    fn find_among(
        &self,
        names: Range<usize>,
        query: &Query,
        folder: u32,
        hidden: bool,
    ) -> Vec<Match> {
        let mut found = Vec::new();
        let mut scope = Scope::new(self, folder, hidden);
        let mut check = |name: usize, folded: &[u8]| {
            if let Some(rank) = query.rank(folded)
                && let Some(item) = self.owner(name)
                && scope.contains(item)
            {
                found.push(Match { rank, item });
            }
        };
        let place = |name: usize| {
            self.starts
                .get(name)
                .map_or(self.folded.len(), |start| start.1 as usize)
        };
        let anchor = query.anchor();
        if anchor.is_empty() {
            for name in names {
                check(name, &self.folded[place(name)..place(name + 1) - 1]);
            }
            return found;
        }
        let finder = Finder::new(anchor);
        let (mut from, last) = (place(names.start), place(names.end));
        while let Some(at) = finder.find(&self.folded[from..last]) {
            let name = self.name_at(from + at);
            let end = place(name + 1);
            check(name, &self.folded[place(name)..end - 1]);
            from = end;
        }
        found
    }
}

/// Tells quickly whether an item is below a folder, by remembering the answer for each folder.
struct Scope<'a> {
    index: &'a Index,
    folder: u32,
    hidden: bool,
    /// Zero when unknown, one inside, two outside.
    known: Vec<u8>,
}

impl<'a> Scope<'a> {
    const INSIDE: u8 = 1;
    const OUTSIDE: u8 = 2;

    fn new(index: &'a Index, folder: u32, hidden: bool) -> Self {
        let mut known = vec![0; index.items.len().max(folder as usize + 1)];
        known[folder as usize] = Self::INSIDE;
        Self {
            index,
            folder,
            hidden,
            known,
        }
    }

    fn contains(&mut self, item: u32) -> bool {
        if item == self.folder {
            return false;
        }
        let mut climbed = Vec::new();
        let mut at = item;
        let answer = loop {
            // A link is not a folder: nothing to remember about it.
            if at < LINK {
                match self.known.get(at as usize) {
                    None => break Self::OUTSIDE,
                    Some(0) => {}
                    Some(answer) => break *answer,
                }
            }
            // The top of the drive, without having met the folder.
            let Some(entry) = self.index.present(at).filter(|entry| {
                climbed.len() < DEEPEST && (self.hidden || entry.flags & HIDDEN == 0)
            }) else {
                break Self::OUTSIDE;
            };
            if at < LINK {
                climbed.push(at);
            }
            at = entry.parent;
        };
        for step in climbed {
            self.known[step as usize] = answer;
        }
        answer == Self::INSIDE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Index {
        let mut index = Index::new(PathBuf::from("C:\\"), 5);
        let mut add = |number, parent, name, is_dir, hidden| {
            index.set(
                number,
                Node {
                    parent,
                    name,
                    is_dir,
                    hidden,
                },
            );
        };
        // Children may come before their folder.
        add(21, 20, "Photo été.jpg", false, false);
        add(20, 5, "Images", true, false);
        add(22, 5, "photo.png", false, false);
        add(30, 5, "Caché", true, true);
        add(31, 30, "photo secrète.png", false, false);
        // A folder that never came.
        add(40, 39, "photo orpheline.png", false, false);
        index
    }

    fn find(index: &Index, text: &str, folder: Option<&str>, hidden: bool) -> Vec<String> {
        let folder = folder.map(|path| index.locate(Path::new(path)).expect("folder"));
        let query = Query::parse(text).expect("query");
        let (found, count) = index.find(&query, folder, hidden, usize::MAX);
        assert_eq!(found.len(), count);
        let best = index.find(&query, folder, hidden, 1).0;
        assert_eq!(best.first(), found.first());
        found
            .into_iter()
            .map(|found| index.path(found.item).expect("path").display().to_string())
            .collect()
    }

    #[test]
    fn finds_paths_from_names() {
        let index = sample();
        assert_eq!(index.len(), 6);
        assert_eq!(
            find(&index, "photo", None, false),
            [r"C:\photo.png", r"C:\Images\Photo été.jpg"]
        );
        assert_eq!(find(&index, "photo", None, true).len(), 3);
        assert_eq!(
            find(&index, "*.jpg", Some(r"c:\images"), false),
            [r"C:\Images\Photo été.jpg"]
        );
        assert_eq!(
            find(&index, "photo", Some(r"C:\Caché"), false),
            [r"C:\Caché\photo secrète.png"]
        );
        assert_eq!(find(&index, "*", None, false).len(), 3);
        assert_eq!(index.locate(Path::new(r"C:\Images\none")), None);
    }

    #[test]
    fn follows_changes() {
        let mut index = sample();
        let folder = Node {
            parent: 5,
            name: "Albums",
            is_dir: true,
            hidden: false,
        };
        index.set(20, folder);
        assert_eq!(
            find(&index, "photo ete", None, false),
            [r"C:\Albums\Photo été.jpg"]
        );
        assert_eq!(find(&index, "images", None, true), Vec::<String>::new());
        index.remove(20);
        assert_eq!(
            find(&index, "photo ete", None, true),
            [r"C:\Caché\photo secrète.png"]
        );
        assert_eq!(index.len(), 5);
        index.remove(20);
        index.remove(9999);
        assert_eq!(index.len(), 5);
    }

    #[test]
    fn a_file_is_found_in_each_of_its_places() {
        let mut index = sample();
        let place = |parent, name| Node {
            parent,
            name,
            is_dir: false,
            hidden: false,
        };
        index.set_places(
            60,
            &[
                place(5, "tool.exe"),
                place(20, "outil.exe"),
                place(30, "tool2.exe"),
            ],
        );
        assert_eq!(index.len(), 9);
        assert_eq!(
            find(&index, "outil", Some(r"C:\Images"), false),
            [r"C:\Images\outil.exe"]
        );
        assert_eq!(find(&index, "*.exe", None, false).len(), 2);
        assert_eq!(find(&index, "*.exe", None, true).len(), 3);
        index.set_places(60, &[place(5, "tool.exe"), place(20, "new.exe")]);
        assert!(index.has_links(60));
        assert_eq!(find(&index, "*.exe", None, true).len(), 2);
        assert_eq!(index.links.len(), 2, "places are used again");
        index.wasted = WASTE;
        index.pack_if_needed();
        assert_eq!(index.wasted, 0);
        assert_eq!(find(&index, "new", None, true), [r"C:\Images\new.exe"]);
        index.remove(60);
        assert_eq!(find(&index, "*.exe", None, true), Vec::<String>::new());
        assert_eq!(index.len(), 6);
    }

    #[test]
    fn a_loop_of_folders_ends() {
        let mut index = Index::new(PathBuf::from("C:\\"), 5);
        for (number, parent) in [(10, 11), (11, 10)] {
            let name = "loop";
            index.set(
                number,
                Node {
                    parent,
                    name,
                    is_dir: true,
                    hidden: false,
                },
            );
        }
        assert_eq!(find(&index, "loop", None, true), Vec::<String>::new());
        assert_eq!(index.path(10), None);
    }

    #[test]
    fn packing_loses_nothing() {
        let mut index = sample();
        let long = "x".repeat(200);
        for round in 0..60_000 {
            let name = format!("{long}{round}");
            index.set(
                50,
                Node {
                    parent: 5,
                    name: &name,
                    is_dir: false,
                    hidden: false,
                },
            );
        }
        assert!(index.names.len() < WASTE * 2);
        assert_eq!(index.len(), 7);
        assert_eq!(find(&index, "59999", None, false).len(), 1);
        assert_eq!(find(&index, "photo", None, false).len(), 2);
    }
}
