use crate::Size;
use lk_proto::msg::{Owner, ViewerKind};
use std::collections::BTreeMap;

pub(crate) type ViewerId = u64;

struct Candidate {
    size: Size,
    activity: ViewerId,
}

#[derive(Default)]
pub(crate) struct Ownership {
    viewers: BTreeMap<ViewerId, Candidate>,
    owner: Option<ViewerId>,
    clock: ViewerId,
    provided_initial_pc: bool,
}

impl Ownership {
    pub(crate) fn attach(&mut self, id: ViewerId, kind: ViewerKind, size: Size) -> bool {
        if kind != ViewerKind::Pc {
            return false;
        }
        self.clock += 1;
        self.viewers.insert(id, Candidate { size, activity: self.clock });
        if !self.provided_initial_pc {
            self.provided_initial_pc = true;
            if self.owner.is_none() {
                return self.take(id);
            }
        }
        false
    }

    pub(crate) fn take(&mut self, id: ViewerId) -> bool {
        let Some(viewer) = self.viewers.get_mut(&id) else { return false };
        self.clock += 1;
        viewer.activity = self.clock;
        self.owner.replace(id) != Some(id)
    }

    pub(crate) fn release(&mut self, id: ViewerId) -> bool {
        if self.owner != Some(id) {
            return false;
        }
        self.owner = self
            .viewers
            .iter()
            .filter(|(other, _)| **other != id)
            .max_by_key(|(_, candidate)| candidate.activity)
            .map(|(&id, _)| id);
        true
    }

    pub(crate) fn detach(&mut self, id: ViewerId) -> bool {
        self.viewers.remove(&id);
        self.release(id)
    }

    pub(crate) fn resize(&mut self, id: ViewerId, size: Size) -> bool {
        let Some(viewer) = self.viewers.get_mut(&id) else { return false };
        let changed = viewer.size != size;
        viewer.size = size;
        changed && self.owner == Some(id)
    }

    pub(crate) fn size(&self) -> Option<Size> {
        self.owner.and_then(|id| self.viewers.get(&id)).map(|viewer| viewer.size)
    }

    pub(crate) fn owner_for(&self, id: ViewerId) -> Owner {
        match self.owner {
            Some(owner) if owner == id => Owner::You,
            Some(_) => Owner::Pc,
            None => Owner::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_the_most_recent_pc_window_and_its_dimensions() {
        let pc = Size { cols: 160, rows: 45 };
        let phone = Size { cols: 48, rows: 30 };
        let resized = Size { cols: 120, rows: 36 };
        let mut owners = Ownership::default();
        assert!(owners.attach(1, ViewerKind::Pc, pc));
        assert!(!owners.attach(2, ViewerKind::Phone, phone));
        assert!(!owners.attach(3, ViewerKind::Pc, pc));
        assert!(!owners.attach(4, ViewerKind::Observer, pc));
        assert!(!owners.take(4));
        assert!(!owners.resize(2, resized));
        assert_eq!(owners.size(), Some(pc));
        assert!(!owners.take(2));
        assert_eq!(owners.owner_for(1), Owner::You);
        assert_eq!(owners.owner_for(2), Owner::Pc);
        assert!(owners.take(3));
        assert!(owners.resize(3, resized));
        assert_eq!(owners.size(), Some(resized));
        assert!(owners.release(3));
        assert_eq!(owners.owner_for(1), Owner::You);
        assert!(!owners.detach(2));
        assert!(owners.detach(1));
        assert_eq!(owners.owner_for(3), Owner::You);
        assert!(owners.release(3));
        assert_eq!(owners.owner_for(3), Owner::None);
    }

    #[test]
    fn the_terminal_has_no_owner_if_only_phones_are_connected() {
        let size = Size { cols: 80, rows: 24 };
        let mut owners = Ownership::default();
        owners.attach(1, ViewerKind::Pc, size);
        owners.attach(2, ViewerKind::Phone, size);
        assert!(owners.detach(1));
        assert_eq!(owners.owner_for(2), Owner::None);
        assert_eq!(owners.size(), None);
    }
}
