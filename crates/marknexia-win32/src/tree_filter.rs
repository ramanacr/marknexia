//! The repository tree filter box: pure matching and tree reduction.
//!
//! The filter works on the in-memory [`TreeArena`] only. It never reads the
//! file system, so it can run on a worker thread while the window stays
//! responsive. Decision record: `compat/decisions/sidebar-filter-breadcrumb.md`.
//!
//! Rules:
//!
//! * The query is trimmed. A backslash counts as a forward slash, so
//!   `docs\guide` finds `docs/guide.md`.
//! * A file matches when its path relative to the repository root, written
//!   with `/` separators, contains the query. The comparison ignores case.
//!   The relative path ends with the file name, so a match in the name is a
//!   match in the path.
//! * Folders never match on their own. A folder is kept when a file below it
//!   matches, so the parents of every match stay visible.
//! * An empty query shows the full tree.
//! * At most [`MAX_MATCHES`] files are kept. The result then says that it was
//!   cut short, so a one-letter query in a huge repository cannot freeze the
//!   tree view.

use crate::chrome_model::TreeArena;

/// The most matching files one filter result keeps.
pub const MAX_MATCHES: usize = 2_000;

/// The query as the matcher uses it: trimmed, with `/` separators. An empty
/// result means "no filter".
#[must_use]
pub fn normalize_query(raw: &str) -> String {
    raw.trim().replace('\\', "/")
}

/// Appends the lowercase form of `text` to `buffer` (character by
/// character, so both sides of a comparison are folded the same way).
fn push_lowercase(buffer: &mut String, text: &str) {
    for character in text.chars() {
        buffer.extend(character.to_lowercase());
    }
}

/// The query in the form [`path_matches`] expects.
#[must_use]
pub fn fold_query(query: &str) -> String {
    let mut folded = String::with_capacity(query.len());
    push_lowercase(&mut folded, &normalize_query(query));
    folded
}

/// Whether the relative `path` (with `/` separators) contains `folded_query`
/// (from [`fold_query`]). An empty query matches every path.
#[must_use]
pub fn path_matches(path: &str, folded_query: &str) -> bool {
    let mut folded = String::with_capacity(path.len());
    push_lowercase(&mut folded, path);
    folded.contains(folded_query)
}

/// One node of a filtered tree, in tree order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FilterEntry {
    /// The node's index in the [`TreeArena`] (the tree item's lParam).
    pub index: usize,
    /// The position of the parent in [`FilterView::entries`]; `None` for the
    /// root.
    pub parent: Option<usize>,
    pub name: String,
    pub is_folder: bool,
    /// Whether any child of this node is in the view.
    pub has_children: bool,
}

/// The reduced tree for one query.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FilterView {
    /// The normalized query that produced this view.
    pub query: String,
    /// The kept nodes, parents before children, siblings in tree order.
    pub entries: Vec<FilterEntry>,
    /// The number of matching files in `entries`.
    pub matches: usize,
    /// More files matched than the limit allows.
    pub truncated: bool,
}

impl FilterView {
    /// The arena indices of the folders in the view. They are filled
    /// already, so expanding one must not insert its children again.
    pub fn folder_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.entries
            .iter()
            .filter(|entry| entry.is_folder)
            .map(|entry| entry.index)
    }

    /// The sidebar heading for this view: the base heading and the match
    /// count.
    #[must_use]
    pub fn heading(&self, base: &str) -> String {
        format!(
            "{base} \u{2014} {}",
            match_summary(self.matches, self.truncated)
        )
    }
}

/// "no matches", "1 match", "12 matches" or "first 2,000 matches".
#[must_use]
pub fn match_summary(matches: usize, truncated: bool) -> String {
    if truncated {
        format!("first {} matches", with_separators(matches))
    } else {
        match matches {
            0 => "no matches".to_owned(),
            1 => "1 match".to_owned(),
            count => format!("{} matches", with_separators(count)),
        }
    }
}

fn with_separators(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Reduces `arena` to the files that match `query` and their parent folders.
/// `limit` caps the matching files. An empty query matches every file; the
/// shell does not call this function for an empty query and shows the arena
/// itself.
///
/// The walk is iterative and never recurses, so deep trees use heap memory.
#[must_use]
pub fn filter_tree(arena: &TreeArena, query: &str, limit: usize) -> FilterView {
    let query = normalize_query(query);
    let folded_query = fold_query(&query);
    let nodes = arena.nodes();
    let library = arena.is_library();
    let mut view = FilterView {
        query,
        ..FilterView::default()
    };
    if nodes.is_empty() {
        return view;
    }

    // Pass 1: walk in tree order, build each node's relative path in one
    // reused buffer, and mark the matching files and their ancestors.
    let mut order: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut parents = vec![usize::MAX; nodes.len()];
    let mut kept = vec![false; nodes.len()];
    let mut path = String::new();
    let mut folded = String::new();
    // (node, parent, length of the parent's path text including its `/`)
    let mut stack: Vec<(usize, usize, usize)> = vec![(0, usize::MAX, 0)];
    while let Some((index, parent, prefix)) = stack.pop() {
        let Some(node) = nodes.get(index) else {
            continue;
        };
        path.truncate(prefix);
        order.push(index);
        parents[index] = parent;
        // The root names no part of the relative path; in a library tree
        // neither does a library folder's own node, so the filter sees the
        // path inside its folder, as it does inside a single repository.
        let nameless = index == 0 || (library && parent == 0);
        if !nameless {
            path.push_str(&node.name);
        }
        if node.is_folder {
            // The root's children start the relative path.
            let child_prefix = if nameless {
                0
            } else {
                path.push('/');
                path.len()
            };
            // Reversed, so the first child is popped (and numbered) first.
            stack.extend(
                node.children
                    .iter()
                    .rev()
                    .map(|child| (*child, index, child_prefix)),
            );
            continue;
        }
        folded.clear();
        push_lowercase(&mut folded, &path);
        if !folded.contains(&folded_query) {
            continue;
        }
        if view.matches >= limit {
            view.truncated = true;
            break;
        }
        view.matches += 1;
        // Keep the file and every ancestor that is not kept yet.
        let mut current = index;
        while current != usize::MAX && !kept[current] {
            kept[current] = true;
            current = parents[current];
        }
    }

    // Pass 2: the kept nodes in tree order, each with its parent's position.
    let mut positions = vec![usize::MAX; nodes.len()];
    for index in order {
        if !kept[index] {
            continue;
        }
        let parent = (parents[index] != usize::MAX).then(|| positions[parents[index]]);
        if let Some(parent) = parent {
            view.entries[parent].has_children = true;
        }
        positions[index] = view.entries.len();
        view.entries.push(FilterEntry {
            index,
            parent,
            name: nodes[index].name.clone(),
            is_folder: nodes[index].is_folder,
            has_children: false,
        });
    }
    view
}
