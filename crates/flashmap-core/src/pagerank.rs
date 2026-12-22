use crate::graph::DependencyGraph;

pub fn pagerank(graph: &DependencyGraph, iterations: usize) -> Vec<(String, f64)> {
    let petgraph = graph.graph();
    let count = petgraph.node_count();
    if count == 0 {
        return Vec::new();
    }

    let damping = 0.85;
    let base = (1.0 - damping) / count as f64;
    let mut rank = vec![1.0 / count as f64; count];

    for _ in 0..iterations {
        let mut next = vec![base; count];
        for node in petgraph.node_indices() {
            let outgoing: Vec<_> = petgraph.neighbors(node).collect();
            if outgoing.is_empty() {
                let share = damping * rank[node.index()] / count as f64;
                for value in &mut next {
                    *value += share;
                }
            } else {
                let share = damping * rank[node.index()] / outgoing.len() as f64;
                for target in outgoing {
                    next[target.index()] += share;
                }
            }
        }
        rank = next;
    }

    let mut ranked: Vec<(String, f64)> = petgraph
        .node_indices()
        .map(|index| (petgraph[index].clone(), rank[index.index()]))
        .collect();
    ranked.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });
    ranked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_is_deterministic_and_normalized() {
        let mut graph = DependencyGraph::new();
        graph.add_import("a.rs", "b.rs");
        graph.add_import("b.rs", "c.rs");
        let first = pagerank(&graph, 15);
        let second = pagerank(&graph, 15);
        assert_eq!(first, second);
        let total: f64 = first.iter().map(|(_, rank)| *rank).sum();
        assert!((total - 1.0).abs() < 0.0001);
    }
}
