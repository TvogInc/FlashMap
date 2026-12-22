use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::EdgeRef;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct DependencyGraph {
    graph: DiGraph<String, ()>,
    nodes: BTreeMap<String, NodeIndex>,
    edges: BTreeSet<(String, String)>,
}

impl DependencyGraph {
    pub fn new() -> Self {
        Self {
            graph: DiGraph::new(),
            nodes: BTreeMap::new(),
            edges: BTreeSet::new(),
        }
    }

    pub fn add_file(&mut self, path: &str) {
        if !self.nodes.contains_key(path) {
            let index = self.graph.add_node(path.to_owned());
            self.nodes.insert(path.to_owned(), index);
        }
    }

    pub fn add_import(&mut self, from: &str, to: &str) {
        self.add_file(from);
        self.add_file(to);
        if let (Some(from_index), Some(to_index)) =
            (self.nodes.get(from).copied(), self.nodes.get(to).copied())
        {
            if !self.graph.contains_edge(from_index, to_index) {
                self.graph.add_edge(from_index, to_index, ());
                self.edges.insert((from.to_owned(), to.to_owned()));
            }
        }
    }

    pub fn clear_imports(&mut self) {
        self.edges.clear();
        let names: Vec<String> = self.nodes.keys().cloned().collect();
        self.graph = DiGraph::new();
        self.nodes.clear();
        for name in names {
            self.add_file(&name);
        }
    }

    pub fn remove_imports_from(&mut self, from: &str) {
        let Some(from_index) = self.nodes.get(from).copied() else {
            return;
        };
        let edges: Vec<_> = self
            .graph
            .edges_directed(from_index, petgraph::Direction::Outgoing)
            .map(|edge| (edge.id(), self.graph[edge.target()].clone()))
            .collect();
        for (edge_index, _) in &edges {
            self.graph.remove_edge(*edge_index);
        }
        let targets: BTreeSet<String> = edges.into_iter().map(|(_, target)| target).collect();
        self.edges
            .retain(|(source, target)| source != from || !targets.contains(target));
    }

    pub fn node_count(&self) -> usize {
        self.graph.node_count()
    }

    pub fn edge_count(&self) -> usize {
        self.graph.edge_count()
    }

    pub fn graph(&self) -> &DiGraph<String, ()> {
        &self.graph
    }

    pub fn index_for(&self, path: &str) -> Option<NodeIndex> {
        self.nodes.get(path).copied()
    }

    pub fn remove_file(&mut self, path: &str) {
        self.nodes.remove(path);
        self.edges.retain(|(from, to)| from != path && to != path);
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let node_names: BTreeSet<String> = self
            .nodes
            .keys()
            .cloned()
            .chain(
                self.edges
                    .iter()
                    .flat_map(|(from, to)| [from.clone(), to.clone()]),
            )
            .collect();
        let mut graph = DiGraph::new();
        let mut nodes = BTreeMap::new();
        for name in node_names {
            let index = graph.add_node(name.clone());
            nodes.insert(name, index);
        }
        for (from, to) in &self.edges {
            if let (Some(from_index), Some(to_index)) =
                (nodes.get(from).copied(), nodes.get(to).copied())
            {
                if !graph.contains_edge(from_index, to_index) {
                    graph.add_edge(from_index, to_index, ());
                }
            }
        }
        self.graph = graph;
        self.nodes = nodes;
    }
}

impl Default for DependencyGraph {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_file_edges() {
        let mut graph = DependencyGraph::new();
        graph.add_import("src/a.rs", "src/b.rs");
        graph.add_import("src/a.rs", "src/b.rs");
        assert_eq!(graph.node_count(), 2);
        assert_eq!(graph.edge_count(), 1);
    }
}
