//! Port of superworkspace `sw_browser/refs.py` (MIT, © superbird labs): references that still mean
//! the same node after the page has changed.
//!
//! Between reading a snapshot and acting, a timeline re-renders; a reference keyed on something
//! the browser reassigns then lands on the wrong row and reports a click. So a reference is ours,
//! keyed on (frame, backend node, document): backend ids are renderer-local and restart with a new
//! document. A node whose frame is unknown never has its number reused.
//!
//! The algorithm is ego-lite's (`page-ref-registry.ts`, MIT, © 2026 CitroLabs; its notice is in
//! `LICENSE-ego-lite.txt` beside this file); ours lives for the life of a page rather than in a
//! file.
use std::collections::{BTreeMap, HashMap};

/// Stale references kept, the newest numbers; older ones count as never issued.
const STALE_MOST: usize = 1000;

/// A page with this many numbered elements at once is making them in a loop.
pub const MOST: u32 = 50_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub backend: i64,
    pub frame: String,
    pub document: String,
    pub role: String,
    pub name: String,
}

type Identity = (String, i64, String);

impl Node {
    fn identity(&self) -> Identity {
        (self.frame.clone(), self.backend, self.document.clone())
    }
}

/// One node of a snapshot as it is offered for numbering; `known` is false when its frame is
/// of unknown provenance.
pub struct Raw {
    pub backend: Option<i64>,
    pub frame: String,
    pub document: String,
    pub role: String,
    pub name: String,
    pub known: bool,
}

/// The numbers a model points with, for one page.
pub struct Refs {
    next: u32,
    by_ref: HashMap<u32, Node>,
    by_identity: HashMap<Identity, u32>,
    /// Kept so stale ("take a new snapshot") differs from never issued, with what each meant,
    /// so a redrawn one can be found again.
    stale: BTreeMap<u32, Node>,
}

impl Default for Refs {
    fn default() -> Self {
        Refs {
            next: 1,
            by_ref: HashMap::new(),
            by_identity: HashMap::new(),
            stale: BTreeMap::new(),
        }
    }
}

impl Refs {
    /// Numbers a snapshot's nodes, reusing what was seen before. Aligned to the input (None
    /// where unnumberable), not keyed by backend id, which repeats across frames.
    pub fn take(&mut self, nodes: &[Raw]) -> Result<Vec<Option<u32>>, String> {
        let mut given = Vec::with_capacity(nodes.len());
        for raw in nodes {
            let Some(backend) = raw.backend.filter(|&b| b > 0) else {
                given.push(None);
                continue;
            };
            let node = Node {
                backend,
                frame: raw.frame.clone(),
                document: raw.document.clone(),
                role: raw.role.clone(),
                name: raw.name.clone(),
            };
            let seen = if raw.known {
                self.by_identity.get(&node.identity()).copied()
            } else {
                None
            };
            let r = match seen {
                Some(r) => r,
                None => {
                    // live ones only: a new page retires the old page's, so the count starts
                    // again, while numbers stay unique for the life of the page
                    if self.by_ref.len() >= MOST as usize {
                        return Err(format!(
                            "This page has made {MOST} different elements, which no real page \
                             does. Something on it is making elements in a loop."
                        ));
                    }
                    let r = self.next;
                    self.next += 1;
                    if raw.known {
                        self.by_identity.insert(node.identity(), r);
                    }
                    r
                }
            };
            self.by_ref.insert(r, node);
            self.stale.remove(&r);
            given.push(Some(r));
        }
        Ok(given)
    }

    /// Says which document each frame shows; retires references whose frame moved on or is gone.
    pub fn documents_now(&mut self, docs: &HashMap<String, String>) -> usize {
        let gone: Vec<u32> = self
            .by_ref
            .iter()
            .filter(|(_, n)| docs.get(&n.frame) != Some(&n.document))
            .map(|(&r, _)| r)
            .collect();
        for r in &gone {
            let node = self.by_ref.remove(r).expect("listed above");
            self.by_identity.remove(&node.identity());
            self.retire(*r, node);
        }
        gone.len()
    }

    /// Keeps what a retired number meant, its name cut, and only the newest `STALE_MOST`.
    fn retire(&mut self, r: u32, mut node: Node) {
        if let Some((at, _)) = node.name.char_indices().nth(super::snapshot::MOST_NAME) {
            node.name.truncate(at);
        }
        self.stale.insert(r, node);
        while self.stale.len() > STALE_MOST {
            self.stale.pop_first();
        }
    }

    pub fn look_up(&self, r: u32) -> Option<&Node> {
        self.by_ref.get(&r)
    }

    pub fn is_stale(&self, r: u32) -> bool {
        self.stale.contains_key(&r)
    }

    /// What a reference pointed at, live or stale.
    pub fn meant(&self, r: u32) -> Option<&Node> {
        self.by_ref.get(&r).or_else(|| self.stale.get(&r))
    }

    /// The same number for the node found again; the node's old one no longer means it.
    pub fn repoint(&mut self, r: u32, node: Node) {
        if let Some(old) = self.by_ref.get(&r) {
            self.by_identity.remove(&old.identity());
        }
        if let Some(&other) = self.by_identity.get(&node.identity()) {
            if other != r {
                self.by_ref.remove(&other);
                self.retire(other, node.clone());
            }
        }
        self.by_identity.insert(node.identity(), r);
        self.by_ref.insert(r, node);
        self.stale.remove(&r);
    }

    pub fn len(&self) -> usize {
        self.by_ref.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_ref.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(backend: i64, frame: &str, document: &str, known: bool) -> Raw {
        Raw {
            backend: Some(backend),
            frame: frame.into(),
            document: document.into(),
            role: "button".into(),
            name: String::new(),
            known,
        }
    }

    fn plain(backend: i64) -> Raw {
        node(backend, "f1", "d1", true)
    }

    #[test]
    fn a_node_seen_again_keeps_its_ref_and_a_new_one_gets_a_new_one() {
        let mut refs = Refs::default();
        let first = refs.take(&[plain(10), plain(11)]).unwrap();
        let again = refs.take(&[plain(11), plain(10), plain(99)]).unwrap();
        assert_eq!((first[0], first[1]), (again[1], again[0]));
        assert!(again[2].is_some() && again[2] != first[0] && again[2] != first[1]);
    }

    #[test]
    fn a_ref_resolves_back_to_its_node() {
        let mut refs = Refs::default();
        let r = refs.take(&[node(10, "f2", "d1", true)]).unwrap()[0].unwrap();
        let found = refs.look_up(r).unwrap();
        assert_eq!((found.backend, found.frame.as_str()), (10, "f2"));
    }

    #[test]
    fn the_same_backend_id_in_another_document_or_frame_is_another_node() {
        // backend ids are renderer-local and restart; without the document a navigation
        // silently re-points every reference
        let mut refs = Refs::default();
        let before = refs.take(&[node(10, "f1", "d1", true)]).unwrap();
        let after = refs.take(&[node(10, "f1", "d2", true)]).unwrap();
        assert_ne!(before, after);
        let two = refs
            .take(&[node(10, "f1", "d1", true), node(10, "f2", "d1", true)])
            .unwrap();
        assert_ne!(two[0], two[1]);
    }

    #[test]
    fn a_ref_whose_document_changed_goes_stale_and_others_survive() {
        let mut refs = Refs::default();
        let g = refs
            .take(&[node(10, "f1", "d1", true), node(20, "f2", "dx", true)])
            .unwrap();
        let (here, there) = (g[0].unwrap(), g[1].unwrap());
        let docs = HashMap::from([("f1".into(), "d1".into()), ("f2".into(), "CHANGED".into())]);
        assert_eq!(refs.documents_now(&docs), 1);
        assert!(refs.look_up(here).is_some());
        assert!(refs.look_up(there).is_none() && refs.is_stale(there));
        assert_eq!(refs.meant(there).unwrap().backend, 20);
        assert_eq!(refs.len(), 1);
    }

    #[test]
    fn a_node_of_unknown_provenance_is_never_reused() {
        let mut refs = Refs::default();
        let first = refs.take(&[node(10, "f1", "d1", false)]).unwrap();
        let again = refs.take(&[node(10, "f1", "d1", false)]).unwrap();
        assert_ne!(first, again);
    }

    #[test]
    fn a_node_with_no_backend_id_is_skipped() {
        let mut none = plain(0);
        none.backend = None;
        let g = Refs::default().take(&[none, plain(-3), plain(10)]).unwrap();
        assert_eq!((g[0], g[1]), (None, None));
        assert!(g[2].is_some());
    }

    #[test]
    fn a_ref_that_never_existed_is_unknown_not_stale() {
        // one answer says take a new snapshot, the other says that number was made up
        let refs = Refs::default();
        assert!(refs.look_up(999).is_none() && !refs.is_stale(999));
    }

    #[test]
    fn too_many_nodes_says_so() {
        let mut refs = Refs::default();
        let many: Vec<Raw> = (1..=i64::from(MOST)).map(plain).collect();
        assert_eq!(refs.take(&many).unwrap().len(), MOST as usize);
        assert_eq!(
            refs.take(&[plain(i64::from(MOST) + 1)]),
            Err(
                "This page has made 50000 different elements, which no real page does. \
                 Something on it is making elements in a loop."
                    .into()
            )
        );
    }

    #[test]
    fn a_new_page_starts_the_count_again() {
        let mut refs = Refs::default();
        let many: Vec<Raw> = (1..=i64::from(MOST)).map(plain).collect();
        refs.take(&many).unwrap();
        let docs = HashMap::from([("f1".into(), "d2".into())]);
        assert_eq!(refs.documents_now(&docs), MOST as usize);
        let r = refs.take(&[node(1, "f1", "d2", true)]).unwrap()[0].unwrap();
        assert!(r > MOST, "numbers stay unique: {r}");
        assert!(refs.is_stale(MOST));
    }

    #[test]
    fn the_stale_list_is_bounded_and_keeps_names_short() {
        let mut refs = Refs::default();
        let mut many: Vec<Raw> = (1..=1500).map(plain).collect();
        many[1499].name = "x".repeat(5000);
        refs.take(&many).unwrap();
        refs.documents_now(&HashMap::new());
        assert!(!refs.is_stale(500) && refs.is_stale(501) && refs.is_stale(1500));
        assert_eq!(refs.meant(1500).unwrap().name.chars().count(), 100);
    }

    #[test]
    fn repoint_moves_the_number_and_retires_the_nodes_old_one() {
        let mut refs = Refs::default();
        let g = refs.take(&[plain(10), plain(11)]).unwrap();
        let (ten, eleven) = (g[0].unwrap(), g[1].unwrap());
        let moved = refs.look_up(eleven).unwrap().clone();
        refs.repoint(ten, moved.clone());
        assert_eq!(refs.look_up(ten), Some(&moved));
        assert!(refs.look_up(eleven).is_none() && refs.is_stale(eleven));
        assert_eq!(refs.take(&[plain(11)]).unwrap(), vec![Some(ten)]);
    }
}
