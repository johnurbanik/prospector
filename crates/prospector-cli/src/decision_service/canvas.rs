//! Project a focused decision onto the classic spatial editor. Evidence,
//! links, verdicts and commitments retain separate authoritative operations.
use super::{Patch, Result, Session, seed_session_graph};
use prospector_core::decisions::{Change, Sketch};
use prospector_core::models::{
    BoardEdge, BoardEdgeKind, BoardNode, BoardNodeKind, BoardNodeState, ProspectGraph,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Board {
    nodes: Vec<BoardNode>,
    edges: Vec<BoardEdge>,
}

fn key(reference: &str) -> String {
    format!("ref-{:x}", Sha256::digest(reference.as_bytes()))
}

fn card(
    reference: String,
    kind: BoardNodeKind,
    text: &str,
    detail: String,
    layout: &Sketch,
    i: usize,
) -> BoardNode {
    let id = key(&reference);
    let [x, y] = layout
        .positions
        .get(&id)
        .copied()
        .unwrap_or([24.0 + (i % 3) as f64 * 315.0, 24.0 + (i / 3) as f64 * 234.0]);
    BoardNode {
        id,
        kind,
        state: BoardNodeState::Open,
        text: text.into(),
        detail,
        x,
        y,
        source_ref: Some(reference),
    }
}

fn projection(s: &Session, id: &str) -> Result<ProspectGraph> {
    let h = &s.decisions;
    let d = h.decision(id).ok_or("Select a live decision to map.")?;
    let mut graph = seed_session_graph(None, "general", &d.objective);
    graph.id = h.workspace_id.clone();
    graph.title = d.objective.clone();
    graph.board_initialized = true;
    let empty = Sketch::default();
    let layout = h.layouts.get(id).unwrap_or(&empty);
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for decision in std::iter::once(d).chain(h.current().filter(|x| x.id != id)) {
        let detail = if decision.stale {
            "Review the changed evidence.".into()
        } else if decision.recommendation.is_empty() {
            decision.priority.clone()
        } else {
            decision.recommendation.clone()
        };
        let node = card(
            format!("decision:{}", decision.id),
            BoardNodeKind::Idea,
            &decision.objective,
            detail,
            layout,
            nodes.len(),
        );
        for dependency in &decision.depends_on {
            edges.push(BoardEdge {
                a: node.id.clone(),
                b: key(&format!("decision:{dependency}")),
                kind: BoardEdgeKind::Need,
            });
        }
        nodes.push(node);
    }
    for source in &d.sources {
        let fact = h
            .evidence
            .get(source)
            .and_then(|v| v.last())
            .ok_or("Missing source.")?;
        let detail = if fact.withdrawn {
            "Withdrawn. Historical only.".into()
        } else if let Some(value) = fact.value {
            format!(
                "{value}{} {} · {}",
                fact.upper.map_or(String::new(), |v| format!(" to {v}")),
                fact.unit,
                fact.quality.replace('_', " ")
            )
        } else {
            fact.source.clone()
        };
        let node = card(
            format!("evidence:{source}"),
            BoardNodeKind::Fact,
            &fact.text,
            detail,
            layout,
            nodes.len(),
        );
        edges.push(BoardEdge {
            a: nodes[0].id.clone(),
            b: node.id.clone(),
            kind: BoardEdgeKind::Link,
        });
        nodes.push(node);
    }
    validate(layout)?;
    nodes.extend(layout.notes.clone());
    let ids = nodes.iter().map(|n| &n.id).collect::<BTreeSet<_>>();
    for e in &layout.edges {
        if ids.contains(&e.a) && ids.contains(&e.b) {
            edges.push(e.clone())
        }
    }
    graph.board_nodes = nodes;
    graph.board_edges = edges;
    Ok(graph)
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn valid_position(x: f64, y: f64) -> bool {
    x.abs() <= 1e6 && y.abs() <= 1e6
}
pub(super) fn validate(layout: &Sketch) -> Result<()> {
    if layout.notes.len() > 512 || layout.edges.len() > 2048 || layout.positions.len() > 4096 {
        return Err("The canvas exceeds 512 notes, 2048 links or 4096 reference cards.".into());
    }
    let mut ids = BTreeSet::new();
    for node in &layout.notes {
        if !valid_id(&node.id)
            || node.id.starts_with("ref-")
            || !ids.insert(&node.id)
            || !valid_position(node.x, node.y)
            || node.source_ref.is_some()
            || node.text.trim().is_empty()
            || node.text.len() > 16384
            || node.detail.len() > 16384
        {
            return Err("Invalid manual card or linked source.".into());
        }
    }
    for (id, [x, y]) in &layout.positions {
        if !valid_id(id) || !id.starts_with("ref-") || !valid_position(*x, *y) {
            return Err("Invalid reference placement.".into());
        }
    }
    let mut links = BTreeSet::new();
    for e in &layout.edges {
        if (!ids.contains(&e.a) && !ids.contains(&e.b))
            || e.a == e.b
            || !valid_id(&e.a)
            || !valid_id(&e.b)
            || !links.insert((&e.a, &e.b, e.kind))
        {
            return Err("Invalid card link. Use the decision view to edit dependencies.".into());
        }
    }
    Ok(())
}

pub(super) fn view(s: &Session, selected: Option<&str>, replayed: bool) -> Result<Value> {
    let h = &s.decisions;
    let id = selected.unwrap_or(&h.focus);
    let graph = projection(s, id)?;
    let decisions=h.current().map(|d|json!({"id":d.id,"objective":d.objective,"status":d.status,"depends_on":d.depends_on})).collect::<Vec<_>>();
    let facts = h
        .facts()
        .filter(|f| h.decision(id).is_some_and(|d| d.sources.contains(&f.id)))
        .collect::<Vec<_>>();
    Ok(
        json!({"version":1,"workspace_id":h.workspace_id,"revision":s.revision,"focus":id,"replayed":replayed,
        "graph":graph,"has_user_session":true,"has_session":false,"decisions":decisions,"facts":facts}),
    )
}

pub(super) fn apply(s: &Session, id: &str, board: Board) -> Result<Session> {
    let d = s.decisions.decision(id).ok_or("Select a live decision.")?;
    let current = projection(s, id)?;
    let mut known = current
        .board_nodes
        .into_iter()
        .filter(|n| n.source_ref.is_some())
        .map(|n| (n.id.clone(), n))
        .collect::<BTreeMap<_, _>>();
    let mut required = current
        .board_edges
        .into_iter()
        .filter(|e| known.contains_key(&e.a) && known.contains_key(&e.b))
        .map(|e| (e.a, e.b, e.kind))
        .collect::<BTreeSet<_>>();
    let mut layout = Sketch::default();
    let mut ids = BTreeSet::new();
    let mut objective = None;
    let focus = key(&format!("decision:{id}"));
    for node in board.nodes {
        if !ids.insert(node.id.clone()) {
            return Err("Repeated card ID.".into());
        }
        if let Some(mut projected) = known.remove(&node.id) {
            projected.x = node.x;
            projected.y = node.y;
            if node.id == focus && node.text != projected.text {
                objective = Some(node.text.clone());
                projected.text.clone_from(&node.text);
            }
            if projected != node {
                return Err("Edit linked decisions and evidence from their source. Derived fields are read-only.".into());
            }
            layout.positions.insert(node.id, [node.x, node.y]);
        } else {
            layout.notes.push(node)
        }
    }
    if !known.is_empty() {
        return Err(
            "Keep all linked cards. Withdraw evidence or change links in the decision view.".into(),
        );
    }
    for edge in board.edges {
        if !ids.contains(&edge.a) || !ids.contains(&edge.b) {
            return Err("Unknown card in link.".into());
        }
        if !required.remove(&(edge.a.clone(), edge.b.clone(), edge.kind)) {
            layout.edges.push(edge)
        }
    }
    if !required.is_empty() {
        return Err("Edit source and dependency links in the decision view.".into());
    }
    validate(&layout)?;
    let mut next = if objective.is_some() {
        s.project(
            id,
            "decide",
            &Patch {
                objective,
                ..Default::default()
            },
            d.intent,
        )?
    } else {
        let mut next = s.clone();
        next.decisions.changes.push(Change {
            revision: s.revision.checked_add(1).ok_or("Revision overflow.")?,
            kind: "layout".into(),
            decision_id: id.into(),
            previous_focus: std::mem::replace(&mut next.decisions.focus, id.into()),
            summary: "Edited the spatial canvas.".into(),
            ..Default::default()
        });
        next
    };
    next.decisions.layouts.insert(id.into(), layout);
    Ok(next)
}
