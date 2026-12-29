//! Plugin delay compensation: working out how much each connection between two nodes has to
//! be delayed so that every path arrives at a mixing point at the same time.

use crate::error::EngineError;

/// What the planner decided. Vectors are indexed by node, or by edge for `edge_delay`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdcPlan {
    /// How late the signals arriving at a node are, once aligned.
    pub in_latency: Vec<u32>,
    /// `in_latency` plus the node's own latency: how late its output is.
    pub out_latency: Vec<u32>,
    /// Frames of delay to insert on each edge.
    pub edge_delay: Vec<u32>,
}

/// Plans the delays for nodes in processing order. `edges` are `(from, to)` pairs with
/// `from < to`, and `chain_latency[n]` is the latency of node `n`'s own processing.
///
/// Every edge into a node ends up arriving with the same latency, the latest one, so the
/// signals add up sample-aligned.
///
/// # Errors
///
/// Returns [`EngineError::RoutingCycle`] when an edge does not point forward, which means the
/// nodes are not in processing order.
pub fn plan_delays(
    chain_latency: &[u32],
    edges: &[(usize, usize)],
) -> Result<PdcPlan, EngineError> {
    let node_count = chain_latency.len();
    if edges
        .iter()
        .any(|(from, to)| from >= to || *to >= node_count)
    {
        return Err(EngineError::RoutingCycle);
    }

    let mut in_latency = vec![0; node_count];
    let mut out_latency = vec![0; node_count];
    for (node, own_latency) in chain_latency.iter().enumerate() {
        in_latency[node] = edges
            .iter()
            .filter(|(_, to)| *to == node)
            .map(|(from, _)| out_latency[*from])
            .max()
            .unwrap_or(0);
        out_latency[node] = in_latency[node] + own_latency;
    }

    let edge_delay = edges
        .iter()
        .map(|(from, to)| in_latency[*to] - out_latency[*from])
        .collect();
    Ok(PdcPlan {
        in_latency,
        out_latency,
        edge_delay,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_without_latency_anywhere_needs_no_delay() {
        let plan = plan_delays(&[0, 0, 0], &[(0, 2), (1, 2)]).unwrap();

        assert_eq!(plan.edge_delay, [0, 0]);
        assert_eq!(plan.out_latency, [0, 0, 0]);
    }

    #[test]
    fn the_shorter_path_into_a_bus_is_delayed_to_match_the_longer_one() {
        // Node 0 has no latency, node 1 has 100, both feed bus 2, which feeds master 3.
        let plan = plan_delays(&[0, 100, 0, 0], &[(0, 2), (1, 2), (2, 3)]).unwrap();

        assert_eq!(plan.edge_delay, [100, 0, 0]);
        assert_eq!(plan.in_latency, [0, 0, 100, 100]);
        assert_eq!(plan.out_latency, [0, 100, 100, 100]);
    }

    #[test]
    fn latency_adds_along_a_chain_and_is_compensated_at_every_merge() {
        // 0 -> 1 -> 3 and 2 -> 3, where 1 adds 30 and 0 adds 10, and 3 adds 5.
        let plan = plan_delays(&[10, 30, 0, 5], &[(0, 1), (1, 3), (2, 3)]).unwrap();

        assert_eq!(plan.out_latency, [10, 40, 0, 45]);
        assert_eq!(plan.edge_delay, [0, 0, 40]);
    }

    #[test]
    fn edges_that_do_not_point_forward_are_a_routing_cycle() {
        assert!(matches!(
            plan_delays(&[0, 0], &[(1, 0)]),
            Err(EngineError::RoutingCycle)
        ));
        assert!(matches!(
            plan_delays(&[0, 0], &[(0, 0)]),
            Err(EngineError::RoutingCycle)
        ));
        assert!(matches!(
            plan_delays(&[0, 0], &[(0, 5)]),
            Err(EngineError::RoutingCycle)
        ));
    }
}
