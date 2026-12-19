// SPDX-License-Identifier: GPL-2.0-only
//! Paths, and the walk from a directory to the file a path names. Linux
//! counterpart: `fs/namei.c` (`link_path_walk` at `:2578-2674`,
//! `walk_component`, `handle_dots`).
//!
//! The walk works on any [`Tree`], so the host can test it without a
//! kernel. There are no symbolic links and no mounts, so it needs no
//! stack and no state but the current node.

use crate::uapi::errno::{ENAMETOOLONG, ENOENT, ENOTDIR};
use crate::uapi::limits::NAME_MAX;
use alloc::vec::Vec;

/// One part of a path, between slashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component<'a> {
    Name(&'a [u8]),
    /// `.`
    Dot,
    /// `..`
    DotDot,
}

/// A path in its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed<'a> {
    /// It starts with `/`.
    pub absolute: bool,
    pub components: Vec<Component<'a>>,
    /// It ends with `/` after at least one component, so it can only name
    /// a directory.
    pub trailing_slash: bool,
}

/// Splits `path` at its slashes; several in a row count as one. An empty
/// path gives `-ENOENT` (Linux `getname_flags`), and a name over
/// `NAME_MAX` bytes gives `-ENAMETOOLONG`.
pub fn parse(path: &[u8]) -> Result<Parsed<'_>, i64> {
    if path.is_empty() {
        return Err(-ENOENT);
    }
    let mut components = Vec::new();
    for name in path.split(|&b| b == b'/').filter(|name| !name.is_empty()) {
        components.push(match name {
            b"." => Component::Dot,
            b".." => Component::DotDot,
            _ if name.len() > NAME_MAX => return Err(-ENAMETOOLONG),
            _ => Component::Name(name),
        });
    }
    let trailing_slash = !components.is_empty() && path.ends_with(b"/");
    Ok(Parsed { absolute: path.starts_with(b"/"), components, trailing_slash })
}

/// A tree of files that [`walk`] can search.
pub trait Tree {
    type Node: Clone;
    fn is_dir(&self, n: &Self::Node) -> bool;
    /// The entry `name` of `dir`, which is a directory.
    fn lookup(&self, dir: &Self::Node, name: &[u8]) -> Option<Self::Node>;
    /// The directory that holds `dir`; `None` at the root.
    fn parent(&self, dir: &Self::Node) -> Option<Self::Node>;
}

/// The node that `path` names, from `root` if it is absolute and from
/// `start` otherwise.
pub fn walk<T: Tree>(t: &T, root: &T::Node, start: &T::Node, path: &[u8]) -> Result<T::Node, i64> {
    let parsed = parse(path)?;
    let from = if parsed.absolute { root } else { start };
    let node = walk_components(t, from, &parsed.components)?;
    if parsed.trailing_slash && !t.is_dir(&node) {
        return Err(-ENOTDIR);
    }
    Ok(node)
}

/// Takes `components` in order. The current node must be a directory each
/// time, for `.` and `..` too (`namei.c:2666-2671`).
fn walk_components<T: Tree>(t: &T, from: &T::Node, components: &[Component]) -> Result<T::Node, i64> {
    let mut node = from.clone();
    for component in components {
        if !t.is_dir(&node) {
            return Err(-ENOTDIR);
        }
        node = match component {
            Component::Name(name) => t.lookup(&node, name).ok_or(-ENOENT)?,
            Component::Dot => node,
            // The root is its own parent (`follow_dotdot`).
            Component::DotDot => t.parent(&node).unwrap_or(node),
        };
    }
    Ok(node)
}

/// The last component of a path whose other components were walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Last<'a> {
    /// A name (Linux `LAST_NORM`). It may be missing in the parent.
    Name { name: &'a [u8], trailing_slash: bool },
    /// `/`, `.` or `..` (Linux `LAST_ROOT`, `LAST_DOT`, `LAST_DOTDOT`):
    /// nothing that can be created or removed.
    NotNormal,
}

/// Walks all of `path` but its last component. Gives the directory that
/// holds (or may hold) the last component, and that component, so a file
/// can be created or removed there (Linux `path_parentat`).
pub fn walk_parent<'p, T: Tree>(
    t: &T,
    root: &T::Node,
    start: &T::Node,
    path: &'p [u8],
) -> Result<(T::Node, Last<'p>), i64> {
    let parsed = parse(path)?;
    let from = if parsed.absolute { root } else { start };
    let (last, before) = match parsed.components.split_last() {
        Some((&Component::Name(name), before)) => (Last::Name { name, trailing_slash: parsed.trailing_slash }, before),
        Some((_, before)) => (Last::NotNormal, before),
        None => (Last::NotNormal, &[][..]),
    };
    let parent = walk_components(t, from, before)?;
    if !t.is_dir(&parent) {
        return Err(-ENOTDIR);
    }
    Ok((parent, last))
}

#[cfg(test)]
mod tests {
    use super::Component::*;
    use super::*;

    /// `/` holds `init` (a file), `etc/message` (a file) and `tmp/`.
    struct Toy;

    const ROOT: usize = 0;
    const INIT: usize = 1;
    const ETC: usize = 2;
    const MESSAGE: usize = 3;
    const TMP: usize = 4;
    /// Each node's name, parent and whether it is a directory.
    const NODES: [(&[u8], usize, bool); 5] =
        [(b"", ROOT, true), (b"init", ROOT, false), (b"etc", ROOT, true), (b"message", ETC, false), (b"tmp", ROOT, true)];

    impl Tree for Toy {
        type Node = usize;

        fn is_dir(&self, &n: &usize) -> bool {
            NODES[n].2
        }

        fn lookup(&self, &dir: &usize, name: &[u8]) -> Option<usize> {
            assert!(NODES[dir].2, "lookup in a file");
            (1..NODES.len()).find(|&n| NODES[n].1 == dir && NODES[n].0 == name)
        }

        fn parent(&self, &dir: &usize) -> Option<usize> {
            assert!(NODES[dir].2, "parent of a file");
            (dir != ROOT).then_some(NODES[dir].1)
        }
    }

    fn find(path: &str) -> Result<usize, i64> {
        walk(&Toy, &ROOT, &ROOT, path.as_bytes())
    }

    fn name(name: &str, trailing_slash: bool) -> Last<'_> {
        Last::Name { name: name.as_bytes(), trailing_slash }
    }

    #[test]
    fn parse_splits_at_slashes() {
        let parsed = |absolute, components: &[Component<'static>], trailing_slash| {
            Ok(Parsed { absolute, components: components.to_vec(), trailing_slash })
        };
        assert_eq!(parse(b"a"), parsed(false, &[Name(b"a")], false));
        assert_eq!(parse(b"//a/.//../...//"), parsed(true, &[Name(b"a"), Dot, DotDot, Name(b"...")], true));
        assert_eq!(parse(b"//"), parsed(true, &[], false));
        assert_eq!(parse(b"./"), parsed(false, &[Dot], true));
        assert_eq!(parse(b""), Err(-ENOENT));
        assert_eq!(parse(&[b'n'; 256]), Err(-ENAMETOOLONG));
    }

    #[test]
    fn walk_finds() {
        for (path, node) in [
            ("/init", INIT),
            ("//etc/./message", MESSAGE),
            ("/../etc/message", MESSAGE),
            ("etc/message", MESSAGE),
            ("/etc/", ETC),
            ("/etc/..//tmp/.", TMP),
            ("/", ROOT),
            ("/..", ROOT),
        ] {
            assert_eq!(find(path), Ok(node), "{path}");
        }
        assert_eq!(walk(&Toy, &ROOT, &ETC, b"message"), Ok(MESSAGE));
        assert_eq!(walk(&Toy, &ROOT, &ETC, b"/init"), Ok(INIT));
        assert_eq!(walk(&Toy, &ROOT, &ETC, b"message/"), Err(-ENOTDIR));
    }

    #[test]
    fn walk_errors() {
        for path in ["", "/nope", "/missing/../init", "/etc/init"] {
            assert_eq!(find(path), Err(-ENOENT), "{path}");
        }
        for path in ["/init/", "/init/../etc", "/init/.", "/init/x"] {
            assert_eq!(find(path), Err(-ENOTDIR), "{path}");
        }
        assert_eq!(find(&"n".repeat(256)), Err(-ENAMETOOLONG));
        assert_eq!(find(&"n".repeat(255)), Err(-ENOENT));
    }

    #[test]
    fn walk_parent_cases() {
        let at = |path| walk_parent(&Toy, &ROOT, &ROOT, path);
        assert_eq!(at(b"/tmp/a"), Ok((TMP, name("a", false))));
        assert_eq!(at(b"/tmp/a/"), Ok((TMP, name("a", true))));
        assert_eq!(at(b"/tmp/../x"), Ok((ROOT, name("x", false))));
        assert_eq!(at(b"/tmp/."), Ok((TMP, Last::NotNormal)));
        assert_eq!(at(b"/tmp/.."), Ok((TMP, Last::NotNormal)));
        assert_eq!(at(b"/"), Ok((ROOT, Last::NotNormal)));
        assert_eq!(at(b"/missing/x"), Err(-ENOENT));
        assert_eq!(at(b"/init/x"), Err(-ENOTDIR));
        assert_eq!(at(b"/init/."), Err(-ENOTDIR));
        assert_eq!(at(b""), Err(-ENOENT));
        assert_eq!(walk_parent(&Toy, &ROOT, &TMP, b"a"), Ok((TMP, name("a", false))));
        assert_eq!(walk_parent(&Toy, &ROOT, &INIT, b"a"), Err(-ENOTDIR));
    }
}
