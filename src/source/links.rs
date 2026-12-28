//! The link rule: which links of a package's tree become copies of what they point at, and which
//! are left out. It reads only the tree's own entries, never a link on disk, so a fetched archive
//! (`archive.rs`) and an author's folder (`mars check`) are judged the same way.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

/// The longest chain of links followed before a target counts as never ending, as an OS does it.
const MAX_HOPS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Node {
    File,
    Dir,
    /// A symlink, with its target as written.
    Link(String),
}

/// A tree by `/`-separated path relative to its root. A folder exists if it has an entry or
/// anything below it; hard links and special files are never inserted.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    nodes: BTreeMap<String, Node>,
    children: BTreeMap<String, BTreeSet<String>>,
}

/// Why a link is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Reason {
    /// Its target does not exist in the tree.
    Missing,
    /// Its target goes above the tree's root.
    Outside,
    /// Its target is an absolute path.
    Absolute,
    /// It points at a folder it is inside, or its chain of links never ends.
    Loop,
}

impl Reason {
    /// Why, as what the link does: "its link `x` {describe}". `root` names what its target may
    /// not leave.
    pub(crate) fn describe(self, root: &str) -> String {
        match self {
            Self::Missing => "points at something that does not exist".to_owned(),
            Self::Outside => format!("leaves {root}"),
            Self::Absolute => "points at an absolute path".to_owned(),
            Self::Loop => {
                "points at a folder that contains it, or at a chain of links that never ends"
                    .to_owned()
            }
        }
    }
}

/// A link left out, by the path it would have had in the output.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct LeftOut {
    pub path: String,
    pub reason: Reason,
}

/// One copy the rule makes. `from` is always a real file of the tree, never reached through a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Copy {
    Dir(String),
    File { from: String, to: String },
}

#[derive(Debug, Default)]
pub(crate) struct Outcome {
    /// In walk order: a folder comes before anything copied into it.
    pub copies: Vec<Copy>,
    /// Sorted by path.
    pub left_out: Vec<LeftOut>,
}

/// The folders the walk is inside: those from `start` down to `end` (the folder being walked), and
/// the parent's. Following a link starts a new segment at its target.
struct Inside {
    start: String,
    end: String,
    parent: Option<Rc<Inside>>,
}

impl Inside {
    fn contains(self: &Rc<Self>, dir: &str) -> bool {
        let mut segment = Some(self);
        while let Some(current) = segment {
            if is_at_or_below(dir, &current.start) && is_at_or_below(&current.end, dir) {
                return true;
            }
            segment = current.parent.as_ref();
        }
        false
    }
}

impl Tree {
    /// Add an entry; a later entry at the same path replaces an earlier one.
    pub(crate) fn insert(&mut self, path: &str, node: Node) {
        let mut child = path;
        while let Some((parent, name)) = split_last(child) {
            let new = self
                .children
                .entry(parent.to_owned())
                .or_default()
                .insert(name.to_owned());
            if !new {
                break;
            }
            child = parent;
        }
        self.nodes.insert(path.to_owned(), node);
    }

    fn node(&self, path: &str) -> Option<&Node> {
        static DIR: Node = Node::Dir;
        match self.nodes.get(path) {
            Some(node) => Some(node),
            None if path.is_empty() || self.children.contains_key(path) => Some(&DIR),
            None => None,
        }
    }

    /// A link that has entries below it: a tree git made never has one.
    pub(crate) fn entry_below_link(&self) -> Option<&str> {
        self.nodes
            .iter()
            .find(|(path, node)| matches!(node, Node::Link(_)) && self.children.contains_key(*path))
            .map(|(path, _)| path.as_str())
    }

    /// The real path (no link in it) a link's target reaches, resolved one component at a time
    /// from the link's own folder.
    fn resolve(&self, link: &str, target: &str) -> Result<String, Reason> {
        let mut reached: Vec<&str> = split_last(link)
            .map(|(folder, _)| components(folder).collect())
            .unwrap_or_default();
        let mut pending: Vec<&str> = Vec::new();
        let mut hops = 1;
        push_target(&mut pending, target)?;
        while let Some(component) = pending.pop() {
            match component {
                "" | "." => continue,
                ".." => {
                    reached.pop().ok_or(Reason::Outside)?;
                    continue;
                }
                _ => {}
            }
            reached.push(component);
            match self.node(&reached.join("/")) {
                None => return Err(Reason::Missing),
                Some(Node::Dir) => {}
                Some(Node::File) => {
                    if pending.iter().any(|rest| !matches!(*rest, "" | ".")) {
                        return Err(Reason::Missing);
                    }
                }
                Some(Node::Link(next)) => {
                    hops += 1;
                    if hops > MAX_HOPS {
                        return Err(Reason::Loop);
                    }
                    reached.pop();
                    push_target(&mut pending, next)?;
                }
            }
        }
        Ok(reached.join("/"))
    }

    /// Walk the tree from its root through its links: each link that resolves becomes a copy of
    /// what it reaches, and the rest are left out.
    pub(crate) fn copies(&self) -> Outcome {
        let mut outcome = Outcome::default();
        let root = Rc::new(Inside {
            start: String::new(),
            end: String::new(),
            parent: None,
        });
        // An explicit stack: a chain of folder links can nest deeper than a thread's stack.
        let mut stack = vec![(String::new(), String::new(), false, root)];
        while let Some((real, out, copying, inside)) = stack.pop() {
            let mut below = Vec::new();
            for name in self.children.get(&real).into_iter().flatten() {
                let real_child = join(&real, name);
                let out_child = join(&out, name);
                match self.node(&real_child) {
                    Some(Node::File) => {
                        if copying {
                            outcome.copies.push(Copy::File {
                                from: real_child,
                                to: out_child,
                            });
                        }
                    }
                    Some(Node::Dir) | None => {
                        if copying {
                            outcome.copies.push(Copy::Dir(out_child.clone()));
                        }
                        let inside = Rc::new(Inside {
                            start: inside.start.clone(),
                            end: real_child.clone(),
                            parent: inside.parent.clone(),
                        });
                        below.push((real_child, out_child, copying, inside));
                    }
                    Some(Node::Link(target)) => {
                        let reached = match self.resolve(&real_child, target) {
                            Ok(reached) => reached,
                            Err(reason) => {
                                outcome.left_out.push(LeftOut {
                                    path: out_child,
                                    reason,
                                });
                                continue;
                            }
                        };
                        if self.node(&reached) == Some(&Node::File) {
                            outcome.copies.push(Copy::File {
                                from: reached,
                                to: out_child,
                            });
                        } else if inside.contains(&reached) {
                            outcome.left_out.push(LeftOut {
                                path: out_child,
                                reason: Reason::Loop,
                            });
                        } else {
                            outcome.copies.push(Copy::Dir(out_child.clone()));
                            let inside = Rc::new(Inside {
                                start: reached.clone(),
                                end: reached.clone(),
                                parent: Some(Rc::clone(&inside)),
                            });
                            below.push((reached, out_child, true, inside));
                        }
                    }
                }
            }
            // Reversed, so the stack takes folders in path order.
            stack.extend(below.into_iter().rev());
        }
        outcome.left_out.sort();
        outcome
    }
}

/// Queue a target's components so the first is popped first; an absolute target is refused. Only
/// `/` separates: git stores a link's target that way on every platform.
fn push_target<'a>(pending: &mut Vec<&'a str>, target: &'a str) -> Result<(), Reason> {
    let bytes = target.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if target.starts_with('/') || target.starts_with('\\') || drive {
        return Err(Reason::Absolute);
    }
    pending.extend(target.split('/').rev());
    Ok(())
}

fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|part| !part.is_empty())
}

fn split_last(path: &str) -> Option<(&str, &str)> {
    if path.is_empty() {
        return None;
    }
    Some(path.rsplit_once('/').unwrap_or(("", path)))
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// Whether `path` is `dir` or inside it.
pub(crate) fn is_at_or_below(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path == dir
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}
