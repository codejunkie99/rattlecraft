//! Minimum cut of a graph, for the segmentation functions.
//!
//! The algorithm is that of Boykov and Kolmogorov, "An experimental comparison of min-cut/
//! max-flow algorithms for energy minimization in vision" (2004). Two search trees grow from
//! the source and from the sink. The trees stay after each step, which makes the algorithm
//! fast for the graphs of images.

use std::collections::VecDeque;

const NONE: u32 = u32::MAX;
/// The parent of a node that connects directly to the source or to the sink.
const TERMINAL: u32 = u32::MAX - 1;
const ORPHAN: u32 = u32::MAX - 2;

#[derive(Clone, Copy)]
struct Node {
    /// First arc of the node.
    first: u32,
    /// The arc to the parent in the tree.
    parent: u32,
    /// Distance to the terminal and the time of its calculation.
    dist: u32,
    time: u32,
    /// Positive: free capacity from the source. Negative: free capacity to the sink.
    excess: i32,
    sink: bool,
    active: bool,
}

#[derive(Clone, Copy)]
struct Arc {
    head: u32,
    next: u32,
    free: i32,
}

/// A graph with a source and a sink. Use it for one calculation.
pub struct Graph {
    nodes: Vec<Node>,
    /// The arcs `2 k` and `2 k + 1` are the two directions of an edge.
    arcs: Vec<Arc>,
    flow: i64,
    active: VecDeque<u32>,
    orphans: VecDeque<u32>,
    time: u32,
}

impl Graph {
    pub fn new(nodes: usize, edges: usize) -> Self {
        let node = Node { first: NONE, parent: NONE, dist: 0, time: 0, excess: 0, sink: false, active: false };
        Self {
            nodes: vec![node; nodes],
            arcs: Vec::with_capacity(edges * 2),
            flow: 0,
            active: VecDeque::new(),
            orphans: VecDeque::new(),
            time: 0,
        }
    }

    /// Adds an edge with the capacity `there` from `a` to `b` and `back` from `b` to `a`.
    pub fn edge(&mut self, a: usize, b: usize, there: i32, back: i32) {
        if a == b {
            return;
        }
        let i = self.arcs.len() as u32;
        self.arcs.push(Arc { head: b as u32, next: self.nodes[a].first, free: there.max(0) });
        self.arcs.push(Arc { head: a as u32, next: self.nodes[b].first, free: back.max(0) });
        self.nodes[a].first = i;
        self.nodes[b].first = i + 1;
    }

    /// Adds the cost of the two sides of the cut for one node. `source` is the cost when the
    /// node is on the side of the sink, and `sink` is the cost on the side of the source.
    pub fn terminal(&mut self, n: usize, source: i32, sink: i32) {
        let old = self.nodes[n].excess as i64;
        let source = source.max(0) as i64 + old.max(0);
        let sink = sink.max(0) as i64 + (-old).max(0);
        self.flow += source.min(sink);
        self.nodes[n].excess = (source - sink).clamp(-(i32::MAX as i64), i32::MAX as i64) as i32;
    }

    /// True if the node is on the side of the source. Call it after [`Graph::solve`].
    pub fn on_source_side(&self, n: usize) -> bool {
        self.nodes[n].parent != NONE && !self.nodes[n].sink
    }

    fn activate(&mut self, n: u32) {
        let node = &mut self.nodes[n as usize];
        if !node.active {
            node.active = true;
            self.active.push_back(n);
        }
    }

    /// Calculates the maximum flow, which is equal to the cost of the minimum cut.
    pub fn solve(&mut self) -> i64 {
        for i in 0..self.nodes.len() {
            let n = &mut self.nodes[i];
            if n.excess != 0 {
                n.sink = n.excess < 0;
                n.parent = TERMINAL;
                n.dist = 1;
                self.activate(i as u32);
            }
        }
        let mut current = None;
        loop {
            let i = match current.take() {
                Some(i) => i,
                None => match self.active.pop_front() {
                    Some(i) => {
                        self.nodes[i as usize].active = false;
                        i
                    }
                    None => break,
                },
            };
            if self.nodes[i as usize].parent == NONE {
                continue;
            }
            let bridge = self.grow(i);
            self.time += 1;
            if let Some(arc) = bridge {
                self.augment(arc);
                while let Some(o) = self.orphans.pop_front() {
                    self.adopt(o);
                }
                // The node can have more paths to the other tree.
                current = Some(i);
            }
        }
        self.flow
    }

    /// Adds the free neighbours of a node to its tree. The result is an arc from the source
    /// tree to the sink tree, if the node touches the other tree.
    fn grow(&mut self, i: u32) -> Option<u32> {
        let node = self.nodes[i as usize];
        let mut a = node.first;
        while a != NONE {
            let arc = self.arcs[a as usize];
            // The free capacity in the direction of the flow.
            let free = if node.sink { self.arcs[(a ^ 1) as usize].free } else { arc.free };
            if free > 0 {
                let j = &mut self.nodes[arc.head as usize];
                if j.parent == NONE {
                    j.sink = node.sink;
                    j.parent = a ^ 1;
                    j.time = node.time;
                    j.dist = node.dist + 1;
                    self.activate(arc.head);
                } else if j.sink != node.sink {
                    return Some(if node.sink { a ^ 1 } else { a });
                } else if j.time <= node.time && j.dist > node.dist {
                    // A shorter way to the terminal.
                    j.parent = a ^ 1;
                    j.time = node.time;
                    j.dist = node.dist + 1;
                }
            }
            a = arc.next;
        }
        None
    }

    /// Sends the largest possible flow along the path that contains the arc.
    fn augment(&mut self, middle: u32) {
        let mut flow = self.arcs[middle as usize].free;
        let source = self.arcs[(middle ^ 1) as usize].head;
        let sink = self.arcs[middle as usize].head;
        for (start, up) in [(source, 1u32), (sink, 0)] {
            let mut i = start;
            loop {
                let p = self.nodes[i as usize].parent;
                if p == TERMINAL {
                    flow = flow.min(self.nodes[i as usize].excess.abs());
                    break;
                }
                flow = flow.min(self.arcs[(p ^ up) as usize].free);
                i = self.arcs[p as usize].head;
            }
        }
        self.arcs[middle as usize].free -= flow;
        self.arcs[(middle ^ 1) as usize].free += flow;
        for (start, up) in [(source, 1u32), (sink, 0)] {
            let mut i = start;
            loop {
                let p = self.nodes[i as usize].parent;
                if p == TERMINAL {
                    let n = &mut self.nodes[i as usize];
                    n.excess -= if up == 1 { flow } else { -flow };
                    if n.excess == 0 {
                        n.parent = ORPHAN;
                        self.orphans.push_front(i);
                    }
                    break;
                }
                self.arcs[(p ^ up ^ 1) as usize].free += flow;
                let used = &mut self.arcs[(p ^ up) as usize];
                used.free -= flow;
                let empty = used.free == 0;
                let next = self.arcs[p as usize].head;
                if empty {
                    self.nodes[i as usize].parent = ORPHAN;
                    self.orphans.push_front(i);
                }
                i = next;
            }
        }
        self.flow += flow as i64;
    }

    /// Finds a new parent for a node that lost its connection, or makes the node free.
    fn adopt(&mut self, i: u32) {
        let sink = self.nodes[i as usize].sink;
        // The arc from the parent to the node for the source tree, and the opposite for the sink.
        let toward = if sink { 0 } else { 1 };
        let mut best = (u32::MAX, NONE);
        let mut a = self.nodes[i as usize].first;
        while a != NONE {
            let arc = self.arcs[a as usize];
            if self.arcs[(a ^ toward) as usize].free > 0 {
                let j = self.nodes[arc.head as usize];
                if j.sink == sink && j.parent != NONE {
                    if let Some(d) = self.origin(arc.head) {
                        if d < best.0 {
                            best = (d, a);
                        }
                    }
                }
            }
            a = arc.next;
        }
        let time = self.time;
        let node = &mut self.nodes[i as usize];
        node.parent = best.1;
        if best.1 != NONE {
            node.time = time;
            node.dist = best.0 + 1;
            return;
        }
        let mut a = node.first;
        while a != NONE {
            let arc = self.arcs[a as usize];
            let j = self.nodes[arc.head as usize];
            if j.sink == sink && j.parent != NONE {
                if self.arcs[(a ^ toward) as usize].free > 0 {
                    self.activate(arc.head);
                }
                if j.parent != TERMINAL && j.parent != ORPHAN && self.arcs[j.parent as usize].head == i {
                    self.nodes[arc.head as usize].parent = ORPHAN;
                    self.orphans.push_back(arc.head);
                }
            }
            a = arc.next;
        }
    }

    /// The distance of a node to its terminal. `None` if the node has no connection to it.
    fn origin(&mut self, start: u32) -> Option<u32> {
        let mut d = 0;
        let mut i = start;
        loop {
            let n = &mut self.nodes[i as usize];
            if n.time == self.time {
                d += n.dist;
                break;
            }
            d += 1;
            match n.parent {
                TERMINAL => {
                    n.time = self.time;
                    n.dist = 1;
                    break;
                }
                ORPHAN | NONE => return None,
                p => i = self.arcs[p as usize].head,
            }
        }
        // The nodes on the way keep the result.
        let (mut i, mut left) = (start, d);
        while self.nodes[i as usize].time != self.time {
            let n = &mut self.nodes[i as usize];
            n.time = self.time;
            n.dist = left;
            left -= 1;
            i = self.arcs[n.parent as usize].head;
        }
        Some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::select::distance::test_noise;

    /// The cost of a cut, from the definition.
    fn cost(n: usize, edges: &[(usize, usize, i32, i32)], terminals: &[(i32, i32)], source: impl Fn(usize) -> bool) -> i64 {
        let t: i64 = (0..n).map(|i| if source(i) { terminals[i].1 } else { terminals[i].0 } as i64).sum();
        let e: i64 = edges
            .iter()
            .map(|&(a, b, there, back)| match (source(a), source(b)) {
                (true, false) => there as i64,
                (false, true) => back as i64,
                _ => 0,
            })
            .sum();
        t + e
    }

    #[test]
    fn the_flow_is_equal_to_the_best_cut_of_all_cuts() {
        for seed in 0..300u64 {
            let mut r = test_noise(200, seed + 1).into_iter();
            let mut next = |m: u64| r.next().map_or(0, |v| v % m);
            let n = 2 + next(9) as usize;
            let edges: Vec<_> = (0..next(24))
                .map(|_| (next(n as u64) as usize, next(n as u64) as usize, next(20) as i32, next(20) as i32))
                .filter(|e| e.0 != e.1)
                .collect();
            let terminals: Vec<_> = (0..n).map(|_| (next(30) as i32, next(30) as i32)).collect();
            let mut g = Graph::new(n, edges.len());
            edges.iter().for_each(|&(a, b, c, d)| g.edge(a, b, c, d));
            terminals.iter().enumerate().for_each(|(i, &(s, t))| g.terminal(i, s, t));
            let flow = g.solve();
            let best = (0..1u32 << n).map(|cut| cost(n, &edges, &terminals, |i| cut >> i & 1 == 1)).min();
            assert_eq!(Some(flow), best, "seed {seed}");
            assert_eq!(cost(n, &edges, &terminals, |i| g.on_source_side(i)), flow, "seed {seed}");
        }
    }

    #[test]
    fn a_grid_gives_a_cut_with_the_cost_of_the_flow() {
        let (w, h) = (60usize, 50usize);
        let noise = test_noise(w * h * 3, 77);
        let mut edges = Vec::new();
        for i in 0..w * h {
            let c = |k: usize| (noise[i * 3 + k] % 50) as i32 + 1;
            if i % w + 1 < w {
                edges.push((i, i + 1, c(0), c(0)));
            }
            if i + w < w * h {
                edges.push((i, i + w, c(1), c(1)));
            }
        }
        let terminals: Vec<_> = (0..w * h)
            .map(|i| {
                let v = (noise[i * 3 + 2] % 200) as i32 - 100 + (i % w) as i32 * 2 - w as i32;
                (v.max(0), (-v).max(0))
            })
            .collect();
        let mut g = Graph::new(w * h, edges.len());
        edges.iter().for_each(|&(a, b, c, d)| g.edge(a, b, c, d));
        terminals.iter().enumerate().for_each(|(i, &(s, t))| g.terminal(i, s, t));
        let flow = g.solve();
        // A flow is never larger than a cut. Equal values prove that both are the best ones.
        assert_eq!(cost(w * h, &edges, &terminals, |i| g.on_source_side(i)), flow);
        assert!(flow > 0);
    }

    #[test]
    fn an_empty_graph_has_no_flow() {
        assert_eq!(Graph::new(0, 0).solve(), 0);
        let mut g = Graph::new(2, 1);
        g.edge(0, 0, 5, 5);
        g.terminal(0, 7, 3);
        assert_eq!(g.solve(), 3);
        assert!(g.on_source_side(0) && !g.on_source_side(1));
    }
}
