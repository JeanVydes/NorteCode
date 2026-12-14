//! Validation and application of atomic graph transitions.

use std::collections::{BTreeMap, BTreeSet};

use chrono::Utc;
use norte::{Error, NodeId, Result};

use super::{Commit, Session};

impl Commit {
    /// Validates commit.
    ///
    /// It checks what the commit can be judged on alone: no id twice, a head
    /// that is one of its own nodes, and no cycle among its nodes, a node that
    /// names itself included. A parent outside the commit is not checked here:
    /// that needs the stored graph, and it may be an older node a fork shares.
    /// [`Commit::check_parents`] is the half a store does.
    ///
    /// The cycle walk visits each node once: a node already fully walked is
    /// not walked again from the next start.
    /// # Errors
    /// Returns invalid input.
    pub fn validate(&self) -> Result<()> {
        let mut seen = BTreeSet::new();
        for node in &self.nodes {
            if !seen.insert(node.id) {
                return Err(Error::InvalidInput(format!(
                    "commit contains duplicate node {}",
                    node.id
                )));
            }
        }
        if let Some(head) = self.head
            && !seen.contains(&head)
        {
            return Err(Error::InvalidInput(format!(
                "commit head {head} is not part of the commit"
            )));
        }
        self.refuse_cycles()
    }

    /// Refuses a cycle among the commit's own nodes.
    ///
    /// Each node is walked up through the commit's own parents. A node proved
    /// clean is remembered as such, so a long chain costs one visit per node
    /// and not one walk per node. Meeting a node that is still being walked is
    /// a loop; a parent outside the commit ends that walk, because it is an
    /// older node and cannot point back into this commit.
    fn refuse_cycles(&self) -> Result<()> {
        #[derive(Clone, Copy, PartialEq)]
        enum Visit {
            Visiting,
            Clean,
        }

        let parents: BTreeMap<NodeId, Option<NodeId>> = self
            .nodes
            .iter()
            .map(|node| (node.id, node.parent))
            .collect();
        let mut states: BTreeMap<NodeId, Visit> = BTreeMap::new();
        for node in &self.nodes {
            if states.get(&node.id) == Some(&Visit::Clean) {
                continue;
            }
            // The walk is iterative: a commit may be one long chain, and a
            // recursion would be one stack frame per node.
            let mut path = Vec::new();
            let mut cursor = Some(node.id);
            while let Some(current) = cursor {
                match states.get(&current) {
                    Some(Visit::Clean) => break,
                    Some(Visit::Visiting) => {
                        return Err(Error::InvalidInput(format!(
                            "the commit has a cycle at node {current}"
                        )));
                    }
                    None => {}
                }
                let Some(parent) = parents.get(&current).copied().flatten() else {
                    states.insert(current, Visit::Clean);
                    break;
                };
                // Reaching here means the state was unknown, so it joins the
                // path being walked.
                states.insert(current, Visit::Visiting);
                path.push(current);
                cursor = Some(parent);
            }
            // Everything on the path is either clean or was already known.
            for id in path {
                states.insert(id, Visit::Clean);
            }
        }
        Ok(())
    }

    /// Refuses a commit whose node names a parent neither in the commit nor in
    /// the stored graph.
    ///
    /// `exists` answers for the graph: a parent it does not have is an id that
    /// never existed, not a fork. The check is the store's because only it
    /// knows the graph.
    /// # Errors
    /// Returns invalid input naming the missing parent.
    pub fn check_parents(&self, exists: impl Fn(NodeId) -> bool) -> Result<()> {
        let in_commit: BTreeSet<NodeId> = self.nodes.iter().map(|node| node.id).collect();
        for node in &self.nodes {
            if let Some(parent) = node.parent
                && !in_commit.contains(&parent)
                && !exists(parent)
            {
                return Err(Error::InvalidInput(format!(
                    "node {} names parent {parent}, which is not stored",
                    node.id
                )));
            }
        }
        Ok(())
    }

    /// Applies this commit to the session it was built for.
    pub fn apply(self, session: &mut Session) {
        if let Some(metadata) = self.metadata {
            session.metadata = metadata;
        }
        session.head = self.head.or(session.head);
        session.phase = self.phase;
        session.turn = self.turn;
        session.version = session.version.saturating_add(1);
        session.updated_at = Utc::now();
    }
}
