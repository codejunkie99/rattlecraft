//! The minimum cut of a graph with a source and a sink, with the algorithm of Boykov and
//! Kolmogorov (2004). It grows one search tree from each terminal, sends flow where the trees
//! meet, and repairs the trees. Capacities are whole numbers, so the result is exact.

use std::collections::VecDeque;

const NONE: u32 = u32::MAX;
const TERMINAL: u32 = u32::MAX - 1;
const ORPHAN: u32 = u32::MAX - 2;

/// A capacity that is larger than the sum of all other capacities of a node in this program.
pub const HARD: i32 = 1 << 28;

#[derive(Clone, Copy)]
struct Node {
    /// The first arc of the list of this node.
    first: u32,
    /// The arc to the parent in the search tree.
    parent: u32,
    /// The next active node. A node that is the last in the queue points to itself.
    next: u32,
    /// The time when `dist` was correct.
    time: u32,
    dist: u32,
    /// Free capacity: from the source when positive, to the sink when negative.
    tr: i32,
    in_sink: bool,
}

#[derive(Clone, Copy)]
struct Arc {
    head: u32,
    next: u32,
    cap: i32,
}

/// A graph with terminals. Arc `i ^ 1` is the reverse of arc `i`.
pub struct Graph {
    nodes: Vec<Node>,
    arcs: Vec<Arc>,
    flow: i64,
    queue: [(u32, u32); 2],
    orphans: Vec<u32>,
    time: u32,
}

impl Graph {
    pub fn new(nodes: usize, edges: usize) -> Self {
        let node = Node { first: NONE, parent: NONE, next: NONE, time: 0, dist: 0, tr: 0, in_sink: false };
        Self { nodes: vec![node; nodes], arcs: Vec::with_capacity(edges * 2), flow: 0, queue: [(NONE, NONE); 2], orphans: Vec::new(), time: 0 }
    }

    /// Adds the arcs source -> node and node -> sink. Capacities must not be negative.
    pub fn add_terminal(&mut self, node: usize, from_source: i32, to_sink: i32) {
        let n = &mut self.nodes[node];
        let (mut a, mut b) = (from_source as i64, to_sink as i64);
        if n.tr > 0 {
            a += n.tr as i64;
        } else {
            b -= n.tr as i64;
        }
        self.flow += a.min(b);
        n.tr = (a - b).clamp(-(HARD as i64) * 2, HARD as i64 * 2) as i32;
    }

    /// Adds an arc from `a` to `b` and an arc back.
    pub fn add_edge(&mut self, a: usize, b: usize, cap: i32, back: i32) {
        let i = self.arcs.len() as u32;
        self.arcs.push(Arc { head: b as u32, next: self.nodes[a].first, cap });
        self.arcs.push(Arc { head: a as u32, next: self.nodes[b].first, cap: back });
        self.nodes[a].first = i;
        self.nodes[b].first = i + 1;
    }

    /// Computes the maximum flow. The value is the capacity of the minimum cut.
    pub fn solve(&mut self) -> i64 {
        for i in 0..self.nodes.len() {
            let n = &mut self.nodes[i];
            n.next = NONE;
            n.time = 0;
            n.parent = NONE;
            if n.tr != 0 {
                n.in_sink = n.tr < 0;
                n.parent = TERMINAL;
                n.dist = 1;
                self.activate(i as u32);
            }
        }
        self.time = 0;
        let mut current = NONE;
        loop {
            let mut i = current;
            if i != NONE {
                self.nodes[i as usize].next = NONE;
                if self.nodes[i as usize].parent == NONE {
                    i = NONE;
                }
            }
            if i == NONE {
                i = self.next_active();
                if i == NONE {
                    break;
                }
            }
            let meeting = self.grow(i);
            self.time += 1;
            if meeting == NONE {
                current = NONE;
                continue;
            }
            // The node stays active, because other paths can start here.
            self.nodes[i as usize].next = i;
            current = i;
            self.augment(meeting);
            self.adopt();
        }
        self.flow
    }

    /// True when the node is on the source side of the minimum cut. `free` is the answer for a
    /// node that neither terminal can reach.
    pub fn on_source_side(&self, node: usize, free: bool) -> bool {
        let n = &self.nodes[node];
        if n.parent == NONE { free } else { !n.in_sink }
    }

    fn activate(&mut self, i: u32) {
        if self.nodes[i as usize].next == NONE {
            let (first, last) = self.queue[1];
            if last == NONE {
                self.queue[1] = (i, i);
            } else {
                self.nodes[last as usize].next = i;
                self.queue[1] = (first, i);
            }
            self.nodes[i as usize].next = i;
        }
    }

    fn next_active(&mut self) -> u32 {
        loop {
            if self.queue[0].0 == NONE {
                self.queue[0] = self.queue[1];
                self.queue[1] = (NONE, NONE);
                if self.queue[0].0 == NONE {
                    return NONE;
                }
            }
            let i = self.queue[0].0;
            let n = &mut self.nodes[i as usize];
            if n.next == i {
                self.queue[0] = (NONE, NONE);
            } else {
                self.queue[0].0 = n.next;
            }
            n.next = NONE;
            if n.parent != NONE {
                return i;
            }
        }
    }

    /// The free capacity of arc `a` in the direction of the flow in a tree: from the parent to the
    /// child in the source tree, and from the child to the parent in the sink tree.
    fn tree_cap(&self, a: u32, in_sink: bool) -> i32 {
        self.arcs[(a ^ !in_sink as u32) as usize].cap
    }

    /// Adds free neighbors to the tree of node `i`. Returns the arc from the source tree to the
    /// sink tree when the trees meet.
    fn grow(&mut self, i: u32) -> u32 {
        let Node { first, time, dist, in_sink, .. } = self.nodes[i as usize];
        let mut a = first;
        while a != NONE {
            let arc = self.arcs[a as usize];
            // From node i, flow leaves in the source tree and arrives in the sink tree.
            if self.arcs[(a ^ in_sink as u32) as usize].cap > 0 {
                let n = &mut self.nodes[arc.head as usize];
                if n.parent == NONE {
                    n.in_sink = in_sink;
                    n.parent = a ^ 1;
                    n.time = time;
                    n.dist = dist + 1;
                    self.activate(arc.head);
                } else if n.in_sink != in_sink {
                    return a ^ in_sink as u32;
                } else if n.time <= time && n.dist > dist {
                    // A shorter way to the terminal.
                    n.parent = a ^ 1;
                    n.time = time;
                    n.dist = dist + 1;
                }
            }
            a = arc.next;
        }
        NONE
    }

    /// Sends flow along the path through the arc `middle`.
    fn augment(&mut self, middle: u32) {
        let ends = [(self.arcs[(middle ^ 1) as usize].head, false), (self.arcs[middle as usize].head, true)];
        let mut amount = self.arcs[middle as usize].cap;
        for (start, in_sink) in ends {
            let mut i = start;
            loop {
                let a = self.nodes[i as usize].parent;
                if a == TERMINAL {
                    break;
                }
                amount = amount.min(self.tree_cap(a, in_sink));
                i = self.arcs[a as usize].head;
            }
            amount = amount.min(self.nodes[i as usize].tr.abs());
        }
        self.arcs[middle as usize].cap -= amount;
        self.arcs[(middle ^ 1) as usize].cap += amount;
        for (start, in_sink) in ends {
            let mut i = start;
            loop {
                let a = self.nodes[i as usize].parent;
                if a == TERMINAL {
                    break;
                }
                let forward = a ^ !in_sink as u32;
                self.arcs[forward as usize].cap -= amount;
                self.arcs[(forward ^ 1) as usize].cap += amount;
                if self.arcs[forward as usize].cap == 0 {
                    self.nodes[i as usize].parent = ORPHAN;
                    self.orphans.push(i);
                }
                i = self.arcs[a as usize].head;
            }
            let n = &mut self.nodes[i as usize];
            n.tr += if in_sink { amount } else { -amount };
            if n.tr == 0 {
                n.parent = ORPHAN;
                self.orphans.push(i);
            }
        }
        self.flow += amount as i64;
    }

    /// Finds a new parent for each node that lost its connection to the terminal.
    fn adopt(&mut self) {
        let mut queue = VecDeque::new();
        while let Some(i) = self.orphans.pop() {
            queue.push_back(i);
            while let Some(i) = queue.pop_front() {
                self.adopt_one(i, &mut queue);
            }
        }
    }

    fn adopt_one(&mut self, i: u32, queue: &mut VecDeque<u32>) {
        let Node { first, in_sink, .. } = self.nodes[i as usize];
        let (mut best, mut best_dist) = (NONE, u32::MAX);
        let mut a = first;
        while a != NONE {
            let j = self.arcs[a as usize].head;
            if self.tree_cap(a, in_sink) > 0 {
                let n = self.nodes[j as usize];
                if n.in_sink == in_sink && n.parent != NONE {
                    if let Some(d) = self.origin(j) {
                        if d < best_dist {
                            (best, best_dist) = (a, d);
                        }
                        // The nodes on the way now have a correct distance.
                        let (mut j, mut d) = (j, d);
                        while self.nodes[j as usize].time != self.time {
                            let n = &mut self.nodes[j as usize];
                            n.time = self.time;
                            n.dist = d;
                            d -= 1;
                            j = self.arcs[n.parent as usize].head;
                        }
                    }
                }
            }
            a = self.arcs[a as usize].next;
        }
        self.nodes[i as usize].parent = best;
        if best != NONE {
            self.nodes[i as usize].time = self.time;
            self.nodes[i as usize].dist = best_dist + 1;
            return;
        }
        // No parent: the node becomes free, and its children become orphans.
        let mut a = first;
        while a != NONE {
            let j = self.arcs[a as usize].head;
            let n = self.nodes[j as usize];
            if n.in_sink == in_sink && n.parent != NONE {
                if self.tree_cap(a, in_sink) > 0 {
                    self.activate(j);
                }
                if n.parent != TERMINAL && n.parent != ORPHAN && self.arcs[n.parent as usize].head == i {
                    self.nodes[j as usize].parent = ORPHAN;
                    queue.push_back(j);
                }
            }
            a = self.arcs[a as usize].next;
        }
    }

    /// The distance of node `j` to its terminal. `None` if the way ends at an orphan.
    fn origin(&mut self, mut j: u32) -> Option<u32> {
        let mut d = 0;
        loop {
            let n = &mut self.nodes[j as usize];
            if n.time == self.time {
                return Some(d + n.dist);
            }
            d += 1;
            match n.parent {
                TERMINAL => {
                    n.time = self.time;
                    n.dist = 1;
                    return Some(d);
                }
                ORPHAN => return None,
                a => j = self.arcs[a as usize].head,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::img::Rng;
    use super::*;

    struct Case {
        terminals: Vec<(i32, i32)>,
        edges: Vec<(usize, usize, i32, i32)>,
    }

    fn cut_value(c: &Case, source: impl Fn(usize) -> bool) -> i64 {
        let mut v = 0i64;
        for (i, (s, t)) in c.terminals.iter().enumerate() {
            v += if source(i) { *t } else { *s } as i64;
        }
        for &(a, b, cap, back) in &c.edges {
            match (source(a), source(b)) {
                (true, false) => v += cap as i64,
                (false, true) => v += back as i64,
                _ => {}
            }
        }
        v
    }

    fn solve(c: &Case) -> (i64, Vec<bool>) {
        let mut g = Graph::new(c.terminals.len(), c.edges.len());
        for (i, (s, t)) in c.terminals.iter().enumerate() {
            g.add_terminal(i, *s, *t);
        }
        for &(a, b, cap, back) in &c.edges {
            g.add_edge(a, b, cap, back);
        }
        let flow = g.solve();
        (flow, (0..c.terminals.len()).map(|i| g.on_source_side(i, false)).collect())
    }

    #[test]
    fn the_cut_is_minimal_on_random_small_graphs() {
        let mut rng = Rng(11);
        for case in 0..600 {
            let n = 1 + rng.below(9);
            let top = [2, 10, 1000][case % 3];
            let cap = |rng: &mut Rng| if rng.unit() < 0.3 { 0 } else { rng.below(top) as i32 };
            let terminals = (0..n).map(|_| (cap(&mut rng), cap(&mut rng))).collect();
            let edges = (0..rng.below(n * 3 + 1))
                .map(|_| (rng.below(n), rng.below(n), cap(&mut rng), cap(&mut rng)))
                .filter(|e| e.0 != e.1)
                .collect();
            let c = Case { terminals, edges };
            let (flow, side) = solve(&c);
            let best = (0..1u32 << n).map(|bits| cut_value(&c, |i| bits >> i & 1 == 1)).min().unwrap();
            assert_eq!(flow, best, "case {case}");
            assert_eq!(cut_value(&c, |i| side[i]), best, "the labels of case {case} give the minimum cut");
        }
    }

    /// A second solver with a simple method: shortest paths in the residual graph.
    fn reference_flow(c: &Case) -> i64 {
        let n = c.terminals.len();
        let (s, t) = (n, n + 1);
        let mut to: Vec<(usize, i64)> = Vec::new();
        let mut adj = vec![Vec::new(); n + 2];
        let mut add = |a: usize, b: usize, cap: i64, back: i64| {
            adj[a].push(to.len());
            to.push((b, cap));
            adj[b].push(to.len());
            to.push((a, back));
        };
        for (i, (a, b)) in c.terminals.iter().enumerate() {
            add(s, i, *a as i64, 0);
            add(i, t, *b as i64, 0);
        }
        for &(a, b, cap, back) in &c.edges {
            add(a, b, cap as i64, back as i64);
        }
        let mut flow = 0;
        loop {
            let mut from = vec![usize::MAX; n + 2];
            let mut q = VecDeque::from([s]);
            while let Some(v) = q.pop_front() {
                for &e in &adj[v] {
                    let (b, cap) = to[e];
                    if cap > 0 && from[b] == usize::MAX && b != s {
                        from[b] = e;
                        q.push_back(b);
                    }
                }
            }
            if from[t] == usize::MAX {
                return flow;
            }
            let path = std::iter::successors(Some(t), |v| (*v != s).then(|| to[from[*v] ^ 1].0)).take_while(|v| *v != s).collect::<Vec<_>>();
            let amount = path.iter().map(|v| to[from[*v]].1).min().unwrap();
            for v in path {
                to[from[v]].1 -= amount;
                to[from[v] ^ 1].1 += amount;
            }
            flow += amount;
        }
    }

    #[test]
    fn the_flow_on_pixel_grids_equals_a_reference_solver() {
        let mut rng = Rng(5);
        for (w, h, top) in [(12, 9, 8), (17, 17, 50), (31, 8, 3), (20, 25, 400)] {
            let terminals = (0..w * h).map(|_| (rng.below(top) as i32, rng.below(top) as i32)).collect();
            let mut edges = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    for (dx, dy) in [(1i32, 0i32), (0, 1), (1, 1), (-1, 1)] {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if nx >= 0 && nx < w as i32 && ny < h as i32 {
                            let c = rng.below(top) as i32;
                            edges.push((y * w + x, ny as usize * w + nx as usize, c, c));
                        }
                    }
                }
            }
            let c = Case { terminals, edges };
            let (flow, side) = solve(&c);
            assert_eq!(flow, reference_flow(&c));
            assert_eq!(cut_value(&c, |i| side[i]), flow);
        }
    }

    #[test]
    fn hard_terminals_and_free_nodes() {
        let c = Case { terminals: vec![(HARD, 0), (0, 0), (0, HARD), (0, 0)], edges: vec![(0, 1, 5, 5), (1, 2, 3, 3)] };
        let (flow, side) = solve(&c);
        assert_eq!((flow, &side[..3]), (3, &[true, true, false][..]));
        let mut g = Graph::new(1, 0);
        assert_eq!(g.solve(), 0);
        assert!(g.on_source_side(0, true) && !g.on_source_side(0, false));
        assert_eq!(Graph::new(0, 0).solve(), 0);
    }
}
