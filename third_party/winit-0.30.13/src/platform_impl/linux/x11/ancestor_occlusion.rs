//! Monitor real map state of a window hidden by an unmapped ancestor.
//! StructureNotify on the child alone cannot see ancestor unmaps.
use std::collections::{HashMap, HashSet};

use x11rb::protocol::xproto::{self, ConnectionExt as _, EventMask, MapState};

use super::X11rbConnection;

const MAX_ANCESTORS: usize = 64;

#[derive(Default)]
struct Child {
    ancestors: HashSet<xproto::Window>,
    complete: bool,
}

struct Watch {
    children: HashSet<xproto::Window>,
    added_mask: bool,
}

#[derive(Default)]
pub(super) struct AncestorWatches {
    // Owned XIDs live here until DestroyNotify, even after Winit's weak Arc
    // has expired. This distinguishes foreign frame events from own-window
    // focus / destruction callbacks, including queued events after unwatch.
    children: HashMap<xproto::Window, Child>,
    watches: HashMap<xproto::Window, Watch>,
}

impl AncestorWatches {
    pub(super) fn register(&mut self, child: xproto::Window) {
        self.children.entry(child).or_default();
    }

    pub(super) fn owns(&self, window: xproto::Window) -> bool {
        self.children.contains_key(&window)
    }

    pub(super) fn complete(&self, child: xproto::Window) -> bool {
        self.children.get(&child).is_some_and(|entry| entry.complete)
    }

    pub(super) fn dependents(&self, ancestor: xproto::Window) -> Vec<xproto::Window> {
        self.watches
            .get(&ancestor)
            .map(|watch| watch.children.iter().copied().collect())
            .unwrap_or_default()
    }

    fn attach(
        &mut self,
        child: xproto::Window,
        ancestor: xproto::Window,
        subscribe: impl FnOnce(xproto::Window) -> Option<bool>,
    ) -> bool {
        use std::collections::hash_map::Entry;
        let watch = match self.watches.entry(ancestor) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let Some(added_mask) = subscribe(ancestor) else { return false };
                entry.insert(Watch { children: HashSet::new(), added_mask })
            },
        };
        watch.children.insert(child);
        true
    }

    fn replace(
        &mut self,
        child: xproto::Window,
        ancestors: HashSet<xproto::Window>,
        complete: bool,
        mut unsubscribe: impl FnMut(xproto::Window),
    ) {
        let Some(entry) = self.children.get_mut(&child) else { return };
        let old = std::mem::replace(&mut entry.ancestors, ancestors);
        entry.complete = complete;
        for ancestor in old.difference(&entry.ancestors) {
            let Some(watch) = self.watches.get_mut(ancestor) else { continue };
            watch.children.remove(&child);
            if watch.children.is_empty() {
                if watch.added_mask {
                    unsubscribe(*ancestor);
                }
                self.watches.remove(ancestor);
            }
        }
    }

    // Only the STRUCTURE_NOTIFY bit installed by this observer is removed
    // on release; querying our own mask preserves all other connection-local
    // selections. Never select SubstructureNotify on the root.
    fn subscribe(connection: &X11rbConnection, ancestor: xproto::Window) -> Option<bool> {
        let mask = connection.get_window_attributes(ancestor).ok()?.reply().ok()?.your_event_mask;
        if mask.contains(EventMask::STRUCTURE_NOTIFY) {
            return Some(false);
        }
        connection
            .change_window_attributes(
                ancestor,
                &xproto::ChangeWindowAttributesAux::new()
                    .event_mask(mask | EventMask::STRUCTURE_NOTIFY),
            )
            .ok()?
            .check()
            .ok()?;
        Some(true)
    }

    fn unsubscribe(connection: &X11rbConnection, ancestor: xproto::Window) {
        let Some(mask) = connection
            .get_window_attributes(ancestor)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.your_event_mask)
        else { return };
        let mask = u32::from(mask) & !u32::from(EventMask::STRUCTURE_NOTIFY);
        if let Ok(cookie) = connection.change_window_attributes(
            ancestor,
            &xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::from(mask)),
        ) {
            let _ = cookie.check();
        }
    }

    fn walk(
        &mut self,
        child: xproto::Window,
        connection: &X11rbConnection,
    ) -> (HashSet<xproto::Window>, bool) {
        let mut path = HashSet::new();
        let Some(tree) = connection.query_tree(child).ok().and_then(|cookie| cookie.reply().ok())
        else { return (path, false) };
        let root = tree.root;
        let mut parent = tree.parent;
        for _ in 0..MAX_ANCESTORS {
            if parent == root {
                return (path, true);
            }
            if parent == 0 || parent == child || path.contains(&parent) {
                break;
            }
            if !self.attach(child, parent, |ancestor| Self::subscribe(connection, ancestor)) {
                break;
            }
            path.insert(parent);
            // Subscribe before reading the node's next parent. A subsequent
            // reparent cannot silently invalidate the observed chain.
            let Some(tree) = connection.query_tree(parent).ok().and_then(|cookie| cookie.reply().ok())
            else { break };
            if tree.root != root {
                break;
            }
            parent = tree.parent;
        }
        // BadWindow/racing reparent: retain only the observed prefix, no
        // stale full-chain claim. The child itself is always subscribed.
        (path, false)
    }

    pub(super) fn refresh(&mut self, child: xproto::Window, connection: &X11rbConnection) {
        if !self.owns(child) {
            return;
        }
        // One retry on a transient server-side tree change; no idle polling.
        for _ in 0..2 {
            let (path, complete) = self.walk(child, connection);
            self.replace(child, path, complete, |ancestor| Self::unsubscribe(connection, ancestor));
            if complete {
                break;
            }
        }
    }

    fn forget_destroyed(
        &mut self,
        window: xproto::Window,
        unsubscribe: impl FnMut(xproto::Window),
    ) {
        // Server destroyed this resource; its old event selection no
        // longer exists. Don't send an unsubscribe to a potentially reused XID.
        if let Some(watch) = self.watches.remove(&window) {
            for child in watch.children {
                if let Some(entry) = self.children.get_mut(&child) {
                    entry.ancestors.remove(&window);
                    entry.complete = false;
                }
            }
        }
        self.replace(window, HashSet::new(), false, unsubscribe);
        self.children.remove(&window);
    }

    pub(super) fn destroy(&mut self, window: xproto::Window, connection: &X11rbConnection) {
        self.forget_destroyed(window, |ancestor| Self::unsubscribe(connection, ancestor));
    }

    pub(super) fn unviewable(child: xproto::Window, connection: &X11rbConnection) -> bool {
        connection.get_window_attributes(child).ok().and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| matches!(reply.map_state, MapState::UNMAPPED | MapState::UNVIEWABLE))
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn shared_ancestors_are_subscribed_once_and_only_last_release_unwatches() {
        let mut watches = AncestorWatches::default();
        for child in [1, 2, 3] {
            watches.register(child);
        }
        let subscribed = RefCell::new(Vec::new());
        let subscribe = |ancestor| {
            subscribed.borrow_mut().push(ancestor);
            // 20 already had a structure-notify subscription (e.g. owned window).
            Some(ancestor != 20)
        };
        let mut released = Vec::new();
        for (child, path) in [(1, [10, 20]), (2, [11, 20]), (3, [11, 20])] {
            for ancestor in path {
                assert!(watches.attach(child, ancestor, subscribe));
            }
            watches.replace(child, path.into_iter().collect(), true, |id| released.push(id));
        }
        assert_eq!(*subscribed.borrow(), vec![10, 20, 11]);
        assert!(watches.dependents(999).is_empty());
        assert_eq!(watches.dependents(10), vec![1]);
        assert_eq!(watches.dependents(11).into_iter().collect::<HashSet<_>>(), HashSet::from([2, 3]));
        assert!(watches.complete(3));
        // Reparent 1 under 11: old 10 released, shared 11/20 not.
        for ancestor in [11, 20] {
            assert!(watches.attach(1, ancestor, subscribe));
        }
        watches.replace(1, HashSet::from([11, 20]), true, |id| released.push(id));
        assert_eq!(released, vec![10]);
        for child in [1, 2] {
            watches.forget_destroyed(child, |id| released.push(id));
        }
        assert_eq!(released, vec![10]);
        watches.forget_destroyed(3, |id| released.push(id));
        assert_eq!(released, vec![10, 11]); // never remove preexisting 20
        assert!(watches.children.is_empty());
        assert!(watches.watches.is_empty());
    }

    #[test]
    fn destroyed_ancestor_invalidates_children_and_reparent_resubscribes() {
        let mut watches = AncestorWatches::default();
        watches.register(1);
        assert!(watches.attach(1, 9, |_| Some(true)));
        assert!(watches.attach(1, 10, |_| Some(true)));
        watches.replace(1, HashSet::from([9, 10]), true, |_| panic!("new path"));
        let affected = watches.dependents(9);
        watches.forget_destroyed(9, |_| panic!("destroyed ancestor is not unsubscribed"));
        assert_eq!(affected, vec![1]);
        assert!(!watches.complete(1));
        assert!(watches.owns(1));
        assert!(watches.dependents(9).is_empty());
        // A new server window can reuse 9; it must subscribe again.
        assert!(watches.attach(1, 9, |_| Some(false)));
        let mut released = Vec::new();
        watches.replace(1, HashSet::from([9]), true, |id| released.push(id));
        assert_eq!(released, vec![10]);
        watches.forget_destroyed(1, |_| panic!("existing mask is not ours"));
        assert!(watches.children.is_empty());
        assert!(watches.watches.is_empty());
    }

    #[test]
    fn failed_subscription_does_not_install_a_false_dependency() {
        let mut watches = AncestorWatches::default();
        watches.register(1);
        assert!(!watches.attach(1, 9, |_| None));
        watches.replace(1, HashSet::new(), false, |_| panic!("no watch to release"));
        assert!(!watches.complete(1));
        assert!(watches.dependents(9).is_empty());
        assert!(watches.attach(1, 9, |_| Some(true)));
        watches.replace(1, HashSet::from([9]), true, |_| panic!("new path"));
        assert!(watches.complete(1));
        assert_eq!(watches.dependents(9), vec![1]);
    }
}
