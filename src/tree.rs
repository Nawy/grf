//! Scan results as a tree: categories at the top, folders and files below.
//!
//! Nodes live in one `Vec` and refer to each other by index. A node stores only
//! its own name; full paths are rebuilt by walking up.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    ffi::OsStr,
    ops::{AddAssign, SubAssign},
    path::{Path, PathBuf},
};

use crate::{
    format,
    rules::{self, Category, RiskLevel, CATEGORIES},
    scan::{Batch, Stamp},
};

pub type NodeId = u32;

/// Parent of the category nodes.
const NONE: NodeId = NodeId::MAX;

/// A number of files and their combined size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Tally {
    pub files: u64,
    pub bytes: u64,
}

impl AddAssign for Tally {
    fn add_assign(&mut self, other: Tally) {
        self.files += other.files;
        self.bytes += other.bytes;
    }
}

impl SubAssign for Tally {
    fn sub_assign(&mut self, other: Tally) {
        self.files -= other.files;
        self.bytes -= other.bytes;
    }
}

impl std::iter::Sum for Tally {
    fn sum<I: Iterator<Item = Tally>>(tallies: I) -> Tally {
        tallies.fold(Tally::default(), |mut sum, tally| {
            sum += tally;
            sum
        })
    }
}

#[derive(Debug)]
struct Node {
    name: Box<OsStr>,
    parent: NodeId,
    children: Vec<NodeId>,
    kind: Kind,
    expanded: bool,
    /// Nothing at or below this node may go, not even empty folders.
    excluded: bool,
    /// See [`Tree::touched`].
    touched: u64,
    total: Tally,
    selected: Tally,
}

/// One visible line of the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub id: NodeId,
    /// Topmost of the folders merged into this row; equals `id` if there are none.
    pub first: NodeId,
    pub depth: usize,
    /// Whether it can be unfolded.
    pub is_folder: bool,
    pub is_expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Category,
    Folder { removable: bool },
    File { created: u64, modified: u64 },
    Link,
}

#[derive(Debug)]
pub struct Tree {
    root: PathBuf,
    /// The first nodes are the categories, so a category is its own node id.
    nodes: Vec<Node>,
    /// Folder nodes by path, only needed while results arrive.
    folders: HashMap<(Category, PathBuf), NodeId>,
    /// See [`Batch::program`].
    programs: Vec<(NodeId, PathBuf)>,
    /// See [`Batch::recent`] and [`Batch::whole`].
    recent: Vec<NodeId>,
    whole: HashSet<NodeId>,
    /// See [`FoundFile::trifle`](crate::scan::FoundFile::trifle).
    trifles: HashSet<NodeId>,
    left_out: Tally,
}

impl Tree {
    pub fn new(root: PathBuf) -> Tree {
        let nodes = CATEGORIES
            .iter()
            .map(|info| Node::new(OsStr::new(info.title), NONE, Kind::Category))
            .collect();
        Tree {
            root,
            nodes,
            folders: HashMap::new(),
            programs: Vec::new(),
            recent: Vec::new(),
            whole: HashSet::new(),
            trifles: HashSet::new(),
            left_out: Tally::default(),
        }
    }

    /// Adds scan results. Safe files start out selected, everything else does not.
    pub fn add(&mut self, batch: Batch) {
        let folder = self.folder(batch.category, &batch.folder);
        if batch.removable {
            self.node_mut(folder).kind = Kind::Folder { removable: true };
        }
        if let Some(program) = batch.program {
            self.programs.push((folder, program));
        }
        if batch.recent {
            self.recent.push(folder);
        }
        if batch.whole {
            self.whole.insert(folder);
        }
        for link in &batch.links {
            self.push(link, folder, Kind::Link);
        }
        let selected = batch.category.level() == RiskLevel::Safe;
        let mut sum = Tally::default();
        for file in batch.files {
            let Stamp { size, created, modified } = file.stamp;
            let size = Tally { files: 1, bytes: size };
            sum += size;
            let id = self.push(&file.name, folder, Kind::File { created, modified });
            if file.trifle {
                self.trifles.insert(id);
            }
            let node = self.node_mut(id);
            node.total = size;
            node.touched = created.max(modified);
            node.selected = if selected { size } else { Tally::default() };
        }
        let mut next = folder;
        while next != NONE {
            let node = self.node_mut(next);
            node.total += sum;
            if selected {
                node.selected += sum;
            }
            next = node.parent;
        }
    }

    /// Call once all results are in: puts the largest items first, or the oldest in a
    /// search for old files.
    pub fn finish(&mut self) {
        self.folders = HashMap::new();
        let is_old_search = !self.node(Category::OldFiles as NodeId).children.is_empty();
        if is_old_search {
            self.gather_old_items();
        }
        for id in 0..self.nodes.len() {
            let mut children = std::mem::take(&mut self.nodes[id].children);
            children.sort_by_key(|&child| {
                let node = self.node(child);
                let touched = if is_old_search { node.touched } else { 0 };
                (touched, Reverse(node.total.bytes))
            });
            self.nodes[id].children = children;
        }
    }

    /// Turns the folder tree of old files into a flat list: folders in which everything
    /// is old, as high up as possible, and the old files of all other folders.
    fn gather_old_items(&mut self) {
        let mut is_recent = vec![false; self.nodes.len()];
        for id in std::mem::take(&mut self.recent) {
            let mut next = id;
            while next != NONE && !is_recent[next as usize] {
                is_recent[next as usize] = true;
                next = self.node(next).parent;
            }
        }
        // Children always come after their parents.
        for id in (0..self.nodes.len()).rev() {
            let Node { parent, touched, .. } = self.nodes[id];
            if parent != NONE {
                let parent = self.node_mut(parent);
                parent.touched = parent.touched.max(touched);
            }
        }

        let category = Category::OldFiles as NodeId;
        // The only child is the folder that was scanned; it always stays.
        let mut pending = std::mem::take(&mut self.node_mut(category).children);
        for &root in &pending {
            if !is_recent[root as usize] {
                self.whole.remove(&root);
                is_recent[root as usize] = true;
            }
        }
        let mut items = Vec::new();
        while let Some(id) = pending.pop() {
            let is_repository = matches!(self.node(id).kind, Kind::Folder { .. })
                && rules::is_repository(&self.node(id).name);
            if is_repository {
                self.left_out += self.node(id).total;
            } else if !is_recent[id as usize] {
                if self.node(id).total.files > 0 && !self.trifles.contains(&id) {
                    items.push((id, self.path(id)));
                }
            } else if self.whole.contains(&id) {
                self.left_out += self.node(id).total;
            } else {
                pending.extend(std::mem::take(&mut self.node_mut(id).children));
            }
        }
        self.whole = HashSet::new();
        self.trifles = HashSet::new();

        let total = items.iter().map(|&(id, _)| self.node(id).total).sum();
        for (id, path) in &items {
            let node = self.node_mut(*id);
            // Its own name is its whole path now, which `path` and `label` just join.
            node.name = path.as_os_str().into();
            node.parent = category;
        }
        let ids: HashSet<NodeId> = items.iter().map(|&(id, _)| id).collect();
        let node = self.node_mut(category);
        node.children = items.into_iter().map(|(id, _)| id).collect();
        node.total = total;

        // A running program keeps the whole item it is part of.
        let mut programs = HashSet::new();
        for (id, _) in std::mem::take(&mut self.programs) {
            let mut item = id;
            while self.node(item).parent != NONE && !ids.contains(&item) {
                item = self.node(item).parent;
            }
            if ids.contains(&item) && programs.insert(item) {
                self.programs.push((item, self.path(item)));
            }
        }
    }

    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).children.first().copied()
    }

    /// Old files that are not offered, because they are part of a project or a program
    /// with newer files.
    pub fn left_out(&self) -> Tally {
        self.left_out
    }

    /// When the newest file at or below a node was changed or created; only known in a
    /// search for old files.
    pub fn touched(&self, id: NodeId) -> u64 {
        self.node(id).touched
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn category_total(&self, category: Category) -> Tally {
        self.node(category as NodeId).total
    }

    pub fn level_total(&self, level: RiskLevel) -> Tally {
        CATEGORIES
            .iter()
            .filter(|info| info.level == level)
            .map(|info| self.category_total(info.category))
            .sum()
    }

    /// The biggest files of a category, largest first.
    pub fn largest_files(&self, category: Category, limit: usize) -> Vec<(PathBuf, u64)> {
        let mut files = Vec::new();
        let mut pending = vec![category as NodeId];
        while let Some(id) = pending.pop() {
            let node = self.node(id);
            if let Kind::File { .. } = node.kind {
                files.push((node.total.bytes, id));
            }
            pending.extend(&node.children);
        }
        files.sort_unstable_by_key(|&(bytes, id)| (Reverse(bytes), id));
        files.into_iter().take(limit).map(|(bytes, id)| (self.path(id), bytes)).collect()
    }

    pub fn selected(&self) -> Tally {
        CATEGORIES.iter().map(|info| self.category_selected(info.category)).sum()
    }

    pub fn category_selected(&self, category: Category) -> Tally {
        self.node(category as NodeId).selected
    }

    pub fn level_selected(&self, level: RiskLevel) -> Tally {
        CATEGORIES
            .iter()
            .filter(|info| info.level == level)
            .map(|info| self.category_selected(info.category))
            .sum()
    }

    /// Selects exactly the categories for which `wanted` holds.
    pub fn select_categories(&mut self, wanted: impl Fn(Category) -> bool) {
        for info in CATEGORIES {
            self.select(info.category as NodeId, wanted(info.category));
        }
    }

    /// Selects or clears a node and everything below it.
    pub fn select(&mut self, id: NodeId, selected: bool) {
        let before = self.node(id).selected;
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            let node = self.node_mut(id);
            node.selected = if selected { node.total } else { Tally::default() };
            pending.extend(&node.children);
        }
        let after = self.node(id).selected;
        let mut next = self.node(id).parent;
        while next != NONE {
            let node = self.node_mut(next);
            node.selected -= before;
            node.selected += after;
            next = node.parent;
        }
    }

    /// Parts of the results that belong to one program each, with that program's folder.
    pub fn programs(&self, category: Category) -> impl Iterator<Item = (NodeId, &Path)> {
        let programs = self.programs.iter().map(|(id, folder)| (*id, folder.as_path()));
        programs.filter(move |&(id, _)| self.category_of(id) == category as NodeId)
    }

    fn category_of(&self, mut id: NodeId) -> NodeId {
        while self.node(id).parent != NONE {
            id = self.node(id).parent;
        }
        id
    }

    pub fn category_at(&self, id: NodeId) -> Category {
        CATEGORIES[self.category_of(id) as usize].category
    }

    pub fn selected_in(&self, id: NodeId) -> Tally {
        self.node(id).selected
    }

    pub fn total_in(&self, id: NodeId) -> Tally {
        self.node(id).total
    }

    pub fn set_expanded(&mut self, id: NodeId, expanded: bool) {
        self.node_mut(id).expanded = expanded;
    }

    /// The lines to show, top to bottom, for one risk level or all of them.
    /// Folders without files are left out; they go along with their parent.
    pub fn rows(&self, level: Option<RiskLevel>) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut pending: Vec<(NodeId, usize)> = CATEGORIES
            .iter()
            .rev()
            .filter(|info| level.is_none_or(|level| info.level == level))
            .map(|info| (info.category as NodeId, 0))
            .collect();
        while let Some((first, depth)) = pending.pop() {
            if self.node(first).total.files == 0 {
                continue;
            }
            let id = self.end_of_chain(first);
            let node = self.node(id);
            let is_folder = matches!(node.kind, Kind::Category | Kind::Folder { .. });
            rows.push(Row { id, first, depth, is_folder, is_expanded: node.expanded });
            if node.expanded {
                pending.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        rows
    }

    /// Follows folders whose only content is another folder.
    fn end_of_chain(&self, mut id: NodeId) -> NodeId {
        while let Kind::Folder { .. } = self.node(id).kind {
            let mut shown =
                self.node(id).children.iter().filter(|&&child| self.node(child).total.files > 0);
            match (shown.next(), shown.next()) {
                (Some(&only), None) if matches!(self.node(only).kind, Kind::Folder { .. }) => {
                    id = only;
                }
                _ => break,
            }
        }
        id
    }

    /// Text of a row: a title, a file name, or the merged folder names.
    pub fn label(&self, row: &Row) -> String {
        let mut names = Vec::new();
        let mut id = row.id;
        loop {
            names.push(&*self.node(id).name);
            if id == row.first {
                break;
            }
            id = self.node(id).parent;
        }
        let path: PathBuf = names.into_iter().rev().collect();
        format::path(&path).into_owned()
    }

    /// Takes a node out of the selection together with its empty folders and links.
    pub fn exclude(&mut self, id: NodeId) {
        self.select(id, false);
        self.node_mut(id).excluded = true;
    }

    /// What to delete below a node, in order: the files of a folder, its subfolders,
    /// the folder.
    pub fn steps_in(&self, id: NodeId) -> Steps<'_> {
        Steps { tree: self, pending: vec![Visit::Enter { id, parent_goes: false }] }
    }

    /// Full path of a node; empty for a category.
    pub fn path(&self, id: NodeId) -> PathBuf {
        let mut names = Vec::new();
        let mut next = id;
        while next != NONE && self.node(next).kind != Kind::Category {
            names.push(&*self.node(next).name);
            next = self.node(next).parent;
        }
        names.into_iter().rev().collect()
    }

    /// Finds or creates the node of a folder at or below the scan root.
    fn folder(&mut self, category: Category, path: &Path) -> NodeId {
        // Results of one folder tend to arrive with their parents already known.
        let mut missing = Vec::new();
        let mut parent = category as NodeId;
        for ancestor in path.ancestors() {
            if let Some(&id) = self.folders.get(&(category, ancestor.to_owned())) {
                parent = id;
                break;
            }
            missing.push(ancestor);
            if ancestor == self.root {
                break;
            }
        }
        for folder in missing.into_iter().rev() {
            // The scan root is shown with its whole path.
            let name = match folder.file_name() {
                Some(name) if folder != self.root => name,
                _ => folder.as_os_str(),
            };
            parent = self.push(name, parent, Kind::Folder { removable: false });
            self.folders.insert((category, folder.to_owned()), parent);
        }
        parent
    }

    fn push(&mut self, name: &OsStr, parent: NodeId, kind: Kind) -> NodeId {
        let id = NodeId::try_from(self.nodes.len()).expect("fewer than 4 billion files");
        self.nodes.push(Node::new(name, parent, kind));
        self.node_mut(parent).children.push(id);
        id
    }

    fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id as usize]
    }
}

/// One item to delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    File {
        path: PathBuf,
        stamp: Stamp,
    },
    /// The link itself, not what it points to.
    Link {
        path: PathBuf,
    },
    /// Only if it is empty by then.
    Folder {
        path: PathBuf,
    },
}

/// Walks the selection without recursion, since folders can nest thousands deep.
pub struct Steps<'a> {
    tree: &'a Tree,
    pending: Vec<Visit>,
}

enum Visit {
    Enter {
        id: NodeId,
        /// Whether everything in the parent was selected.
        parent_goes: bool,
    },
    Leave(NodeId),
}

impl Iterator for Steps<'_> {
    type Item = Step;

    fn next(&mut self) -> Option<Step> {
        loop {
            let (id, parent_goes) = match self.pending.pop()? {
                Visit::Leave(id) => return Some(Step::Folder { path: self.tree.path(id) }),
                Visit::Enter { id, parent_goes } => (id, parent_goes),
            };
            let node = self.tree.node(id);
            // A link or a folder without files has no checkbox of its own; it follows its parent.
            let goes =
                if node.total.files == 0 { parent_goes } else { node.selected == node.total };
            if node.excluded || (!goes && node.selected.files == 0) {
                continue;
            }
            if let Kind::File { created, modified } = node.kind {
                let stamp = Stamp { size: node.total.bytes, created, modified };
                return Some(Step::File { path: self.tree.path(id), stamp });
            }
            if node.kind == Kind::Link {
                return Some(Step::Link { path: self.tree.path(id) });
            }
            if goes && node.kind == (Kind::Folder { removable: true }) {
                self.pending.push(Visit::Leave(id));
            }
            let is_folder =
                |&&child: &&NodeId| matches!(self.tree.node(child).kind, Kind::Folder { .. });
            let (folders, items): (Vec<_>, Vec<_>) = node.children.iter().partition(is_folder);
            // The stack reverses the order, so files and links go last to come out first.
            for &child in folders.into_iter().rev().chain(items.into_iter().rev()) {
                self.pending.push(Visit::Enter { id: child, parent_goes: goes });
            }
        }
    }
}

impl Node {
    fn new(name: &OsStr, parent: NodeId, kind: Kind) -> Node {
        Node {
            name: name.into(),
            parent,
            children: Vec::new(),
            kind,
            expanded: false,
            excluded: false,
            touched: 0,
            total: Tally::default(),
            selected: Tally::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::FoundFile;

    /// Any category that is selected from the start and keeps its folder.
    const SAFE: Category = CATEGORIES[0].category;

    /// A path as the scanner reports it on this system.
    fn at(path: &str) -> String {
        if cfg!(windows) {
            format!(r"\\?\C:{}", path.replace('/', r"\"))
        } else {
            path.to_owned()
        }
    }

    impl Tree {
        fn folder_id(&self, category: Category, path: &str) -> NodeId {
            (0..self.nodes.len() as NodeId)
                .filter(|&id| self.category_of(id) == category as NodeId)
                .find(|&id| self.path(id) == Path::new(&at(path)))
                .unwrap()
        }
    }

    fn batch(category: Category, folder: &str, files: &[(&str, u64)]) -> Batch {
        let files = files
            .iter()
            .map(|&(name, size)| FoundFile {
                name: name.into(),
                trifle: false,
                stamp: Stamp { size, created: 0, modified: 0 },
            })
            .collect();
        Batch { files, ..Batch::empty(at(folder).into(), category) }
    }

    #[test]
    fn totals_propagate_to_every_ancestor() {
        let mut tree = Tree::new(at("/").into());
        tree.add(batch(SAFE, "/T/a", &[("1", 10), ("2", 20)]));
        tree.add(batch(SAFE, "/T", &[("3", 5)]));
        tree.add(batch(Category::LargeFiles, "/T", &[("4", 100)]));
        tree.finish();

        assert_eq!(tree.category_total(SAFE), Tally { files: 3, bytes: 35 });
        assert_eq!(tree.level_total(RiskLevel::Safe), Tally { files: 3, bytes: 35 });
        assert_eq!(tree.level_total(RiskLevel::Caution), Tally::default());
        assert_eq!(tree.level_total(RiskLevel::Review), Tally { files: 1, bytes: 100 });
    }

    fn names(tree: &Tree) -> Vec<String> {
        CATEGORIES
            .iter()
            .flat_map(|info| tree.steps_in(info.category as NodeId))
            .map(|step| match step {
                Step::File { path, .. } => path.display().to_string(),
                Step::Link { path } => format!("{} (link)", path.display()),
                Step::Folder { path } => format!("{} (folder)", path.display()),
            })
            .collect()
    }

    #[test]
    fn steps_delete_files_before_their_folders() {
        let mut tree = Tree::new(at("/").into());
        let removable = |folder, files| Batch { removable: true, ..batch(SAFE, folder, files) };
        tree.add(batch(SAFE, "/", &[("top", 1)]));
        tree.add(removable("/a", &[("1", 1)]));
        tree.add(removable("/a/empty", &[]));
        tree.add(removable("/a/b", &[("2", 9)]));
        tree.add(batch(Category::LargeFiles, "/", &[("big", 99)]));
        tree.finish();
        assert_eq!(
            names(&tree),
            ["/top", "/a/1", "/a/b/2", "/a/b (folder)", "/a/empty (folder)", "/a (folder)"].map(at),
            "large files are not selected by default, the zone folder stays"
        );
    }

    #[test]
    fn a_folder_with_unselected_files_stays() {
        let mut tree = Tree::new(at("/").into());
        tree.add(Batch { removable: true, ..batch(SAFE, "/a", &[("keep", 9), ("drop", 1)]) });
        tree.add(Batch { removable: true, ..batch(SAFE, "/a/empty", &[]) });
        tree.finish();
        let folder = tree.folder_id(SAFE, "/a");
        let keep = tree.node(folder).children[0];
        tree.select(keep, false);
        assert_eq!(names(&tree), [at("/a/drop")]);
        assert_eq!(tree.selected(), Tally { files: 1, bytes: 1 });
        tree.select_categories(|_| false);
        assert_eq!(names(&tree), [""; 0]);
        assert_eq!(tree.selected(), Tally::default());
    }

    #[test]
    fn rows_merge_single_folders_and_hide_empty_ones() {
        let mut tree = Tree::new(at("/").into());
        let temp = SAFE;
        tree.add(batch(temp, "/U/Temp/big", &[("1", 9)]));
        tree.add(batch(temp, "/U/Temp/empty", &[]));
        tree.add(batch(temp, "/U/Temp", &[("2", 1)]));
        tree.add(batch(Category::LargeFiles, "/", &[("3", 1)]));
        tree.finish();
        let labels = |tree: &Tree, level| {
            let rows = tree.rows(level);
            rows.iter().map(|row| (row.depth, tree.label(row))).collect::<Vec<_>>()
        };

        assert_eq!(
            labels(&tree, None),
            [(0, SAFE.info().title.into()), (0, "Large files".to_owned())]
        );
        tree.set_expanded(temp as NodeId, true);
        let folder = tree.rows(None)[1];
        tree.set_expanded(folder.id, true);
        assert_eq!(
            labels(&tree, Some(RiskLevel::Safe)),
            [
                (0, SAFE.info().title.into()),
                (1, format::path(at("/U/Temp").as_ref()).into()),
                (2, "big".into()),
                (2, "2".to_owned()),
            ]
        );
        assert_eq!(labels(&tree, Some(RiskLevel::Caution)), []);
    }

    #[test]
    fn only_safe_items_start_out_selected() {
        let mut tree = Tree::new(at("/").into());
        for info in CATEGORIES {
            tree.add(batch(info.category, "/a", &[("x", 1)]));
        }
        for info in CATEGORIES {
            let expected = u64::from(info.level == RiskLevel::Safe);
            assert_eq!(tree.category_selected(info.category).files, expected, "{}", info.title);
        }
    }

    #[test]
    fn largest_files_have_full_paths() {
        let mut tree = Tree::new(at("/").into());
        tree.add(batch(Category::LargeFiles, "/", &[("small", 1)]));
        tree.add(batch(Category::LargeFiles, "/a/b", &[("big", 9), ("mid", 5)]));
        assert_eq!(
            tree.largest_files(Category::LargeFiles, 2),
            [(at("/a/b/big").into(), 9), (at("/a/b/mid").into(), 5)]
        );
    }
}
