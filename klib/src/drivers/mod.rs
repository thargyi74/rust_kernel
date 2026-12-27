// SPDX-License-Identifier: GPL-2.0-only
//! Device facts read from the device tree, and register maps. Nothing here
//! touches hardware: `foundation` does the reads and writes. Linux
//! counterpart: `drivers/`.

pub mod clocksource;
pub mod irqchip;
pub mod rtc;
pub mod serial;
pub mod tty;

use crate::fdt::{Fdt, Node};

/// The first node, depth-first from the root, for which `matches` is true,
/// as `for_each_matching_node()` walks the tree (`include/linux/of.h`).
/// The recursion is bounded: `Fdt::new` refuses trees deeper than 32.
pub(crate) fn find_first<'a>(fdt: &Fdt<'a>, matches: &dyn Fn(&Node<'a>) -> bool) -> Option<Node<'a>> {
    fn walk<'a>(node: Node<'a>, matches: &dyn Fn(&Node<'a>) -> bool) -> Option<Node<'a>> {
        if matches(&node) {
            return Some(node);
        }
        node.children().find_map(|child| walk(child, matches))
    }
    walk(fdt.root(), matches)
}
