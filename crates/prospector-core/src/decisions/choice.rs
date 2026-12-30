//! Keep a graph choice and its native commitment in one change. Only
//! a declared option can acquire a lock. Earlier locks remain binding.
use crate::models::{DecisionStatus, ProspectGraph};
use serde::{Deserialize, Serialize};

/// Minimal information needed to undo the lock acquired by this change.
/// No graph snapshots, solver caches or unrelated notes are kept here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceChange {
    added_lock: bool,
    node: Option<PreviousNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviousNode {
    status: DecisionStatus,
    selected: Option<String>,
}

impl ChoiceChange {
    /// Keep the client's list and the solver's accepted values identical.
    /// A locked choice may be reaffirmed, but never silently replaced.
    pub fn available<'a>(graph: &'a ProspectGraph, id: &str) -> Option<&'a [String]> {
        let node = graph
            .modules
            .iter()
            .flat_map(|m| &m.decisions)
            .find(|n| n.id == id);
        let lock = graph.morphology_commitments.locked.get(id).or_else(|| {
            node.filter(|n| n.status == DecisionStatus::Locked)?
                .selected
                .as_ref()
        });
        if let Some(existing) = lock {
            return Some(std::slice::from_ref(existing));
        }
        graph
            .morphology
            .as_ref()
            .and_then(|m| m.dimensions.iter().find(|d| d.id == id))
            .map(|d| d.options.as_slice())
            .or_else(|| {
                node.map(|n| n.candidates.as_slice())
                    .filter(|options| !options.is_empty())
            })
    }

    pub(super) fn apply(
        graph: &mut ProspectGraph,
        id: &str,
        selection: &str,
    ) -> Result<Option<Self>, String> {
        let matches =
            Self::available(graph, id).is_none_or(|options| options.iter().any(|o| o == selection));
        let dimension = graph
            .morphology
            .as_ref()
            .and_then(|m| m.dimensions.iter().find(|d| d.id == id));
        let node = graph
            .modules
            .iter_mut()
            .flat_map(|m| &mut m.decisions)
            .find(|n| n.id == id);
        if node.is_none() && dimension.is_none() {
            return Ok(None);
        }
        let locks = &mut graph.morphology_commitments.locked;
        if locks.get(id).is_some_and(|v| v != selection)
            || node.as_ref().is_some_and(|n| {
                n.status == DecisionStatus::Locked && n.selected.as_deref() != Some(selection)
            })
        {
            return Err(format!(
                "A graph lock on '{id}' already selects another option. Preserve that lock or undo its selection first."
            ));
        }
        if !matches {
            return Err(format!(
                "Choose an exact option listed for '{id}'. The selection is unchanged."
            ));
        }
        let added_lock = dimension.is_some() && !locks.contains_key(id);
        if added_lock {
            locks.insert(id.to_owned(), selection.to_owned());
        }
        let node = node
            .filter(|n| n.status != DecisionStatus::Locked)
            .map(|n| {
                let previous = PreviousNode {
                    status: n.status,
                    selected: n.selected.replace(selection.to_owned()),
                };
                n.status = DecisionStatus::Locked;
                previous
            });
        Ok((added_lock || node.is_some()).then_some(Self { added_lock, node }))
    }

    pub fn restore(&self, graph: &mut ProspectGraph, id: &str) -> Result<(), String> {
        if self.added_lock {
            graph.morphology_commitments.locked.remove(id);
        }
        if let Some(old) = &self.node {
            let node = graph
                .modules
                .iter_mut()
                .flat_map(|m| &mut m.decisions)
                .find(|n| n.id == id)
                .ok_or("Missing graph decision for undo.")?;
            if old.status == DecisionStatus::Locked {
                return Err("An earlier graph lock cannot be replaced.".into());
            }
            node.selected.clone_from(&old.selected);
            node.status = old.status;
        }
        Ok(())
    }
}
