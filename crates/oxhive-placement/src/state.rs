//! Indexed state. Nodes and VMs are sorted by id: input order has no effect.
use crate::model::*;
use crate::reason::Reason;
use std::collections::{BTreeMap, BTreeSet};

pub const NONE: usize = usize::MAX;
/// vCPUs and MiB.
pub type Res = [i64; 2];

pub struct State {
    /// Sorted copy of the input, up to date with what has been decided.
    pub input: Cluster,
    pub domain: Vec<usize>,
    pub domains: Vec<String>,
    pub cap: Vec<Res>,
    pub free: Vec<Res>,
    pub disk_free: Vec<BTreeMap<String, i64>>,
    pub residents: Vec<BTreeSet<usize>>,
    pub need: Vec<Res>,
    pub pos: Vec<usize>,
    pub replicas: Vec<Vec<usize>>,
    /// Required separations, symmetric.
    pub apart: Vec<Vec<usize>>,
    pub soft_apart: Vec<Vec<usize>>,
    pub soft_together: Vec<Vec<usize>>,
    /// Connected components of required "together": placed and moved at once.
    pub group: Vec<usize>,
    pub groups: Vec<Vec<usize>>,
    /// Position of each group when refitting: largest first.
    pub rank: Vec<usize>,
    pub total: Res,
    pub scenarios: Vec<Scenario>,
}

/// Set of nodes down at the same time, including those that already are.
pub struct Scenario {
    pub down: Vec<usize>,
    pub domains: usize,
}

/// VMs of one group that are placed together.
#[derive(Clone)]
pub struct Unit {
    pub vms: Vec<usize>,
    pub need: Res,
}

fn bad<T>(msg: String) -> Result<T, InputError> {
    Err(InputError(msg))
}

impl State {
    pub fn new(mut input: Cluster) -> Result<State, InputError> {
        let (n, m) = (input.nodes.len(), input.vms.len());
        if n > MAX_NODES || m > MAX_VMS {
            return bad(format!("too large: at most {MAX_NODES} nodes and {MAX_VMS} VMs"));
        }
        input.nodes.sort_by(|a, b| a.id.cmp(&b.id));
        input.vms.sort_by_key(|v| v.id);
        if let Some(w) = input.nodes.windows(2).find(|w| w[0].id == w[1].id) {
            return bad(format!("duplicate node: '{}'", w[0].id));
        }
        if let Some(w) = input.vms.windows(2).find(|w| w[0].id == w[1].id) {
            return bad(format!("duplicate VM: {}", w[0].id));
        }
        let node_ix: BTreeMap<&str, usize> = input.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
        let vm_ix: BTreeMap<u32, usize> = input.vms.iter().enumerate().map(|(i, v)| (v.id, i)).collect();

        let mut names = BTreeMap::new();
        let mut domains = vec![];
        let mut domain = vec![];
        let (mut cap, mut free, mut disk_free) = (vec![], vec![], vec![]);
        for x in &input.nodes {
            let name = x.domain.as_ref().unwrap_or(&x.id);
            let d = *names.entry(name.clone()).or_insert_with(|| {
                domains.push(name.clone());
                domains.len() - 1
            });
            domain.push(d);
            let r = &x.reserved;
            let amounts = [x.cpu, x.memory_mib, r.cpu, r.memory_mib];
            if amounts.iter().chain(x.storage_gib.values()).chain(r.storage_gib.values()).any(|a| *a > MAX_AMOUNT) {
                return bad(format!("node '{}': amount out of range", x.id));
            }
            if x.cpu == 0 || x.memory_mib == 0 {
                return bad(format!("node '{}': CPU and memory must be greater than 0", x.id));
            }
            if let Some(c) = r.storage_gib.keys().find(|c| !x.storage_gib.contains_key(*c)) {
                return bad(format!("node '{}': reserves class '{c}', which it does not have", x.id));
            }
            cap.push([x.cpu as i64, x.memory_mib as i64]);
            free.push([x.cpu as i64 - r.cpu as i64, x.memory_mib as i64 - r.memory_mib as i64]);
            disk_free.push(
                x.storage_gib
                    .iter()
                    .map(|(c, g)| (c.clone(), *g as i64 - r.storage_gib.get(c).map_or(0, |u| *u as i64)))
                    .collect::<BTreeMap<_, _>>(),
            );
        }

        let mut parent: Vec<usize> = (0..m).collect();
        fn root(p: &mut [usize], mut i: usize) -> usize {
            while p[i] != i {
                p[i] = p[p[i]];
                i = p[i];
            }
            i
        }
        let (mut apart, mut soft_apart, mut soft_together) =
            (vec![vec![]; m], vec![vec![]; m], vec![vec![]; m]);
        let (mut need, mut pos, mut replicas) = (vec![], vec![], vec![]);
        for (i, v) in input.vms.iter().enumerate() {
            let it = &v.intent;
            if [v.cpu, v.memory_mib, v.disk_gib].iter().any(|a| *a > MAX_AMOUNT) {
                return bad(format!("VM {}: amount out of range", v.id));
            }
            if it.tolerate.failures > MAX_FAILURES {
                return bad(format!("VM {}: at most {MAX_FAILURES} failures can be tolerated", v.id));
            }
            if v.disk_gib > 0 && (it.replicas == 0 || it.class.is_none()) {
                return bad(format!("VM {}: with a disk, specify the performance class and at least one replica", v.id));
            }
            let find = |id: &String| {
                node_ix.get(id.as_str()).copied().ok_or_else(|| InputError(format!("VM {}: unknown node '{id}'", v.id)))
            };
            need.push([v.cpu as i64, v.memory_mib as i64]);
            pos.push(v.node.as_ref().map(find).transpose()?.unwrap_or(NONE));
            let mut on = v.replicas_on.iter().map(find).collect::<Result<Vec<_>, _>>()?;
            on.sort_unstable();
            if on.windows(2).any(|w| w[0] == w[1]) {
                return bad(format!("VM {}: two replicas on the same node", v.id));
            }
            if v.disk_gib > 0 {
                let class = it.class.as_ref().unwrap();
                for r in &on {
                    let Some(f) = disk_free[*r].get_mut(class) else {
                        return bad(format!("VM {}: its replica is on '{}', which has no class '{class}'", v.id, input.nodes[*r].id));
                    };
                    *f -= v.disk_gib as i64;
                }
            } else if !on.is_empty() {
                return bad(format!("VM {}: has replicas but no disk", v.id));
            }
            replicas.push(on);
            for (peers, together) in [(&it.together, true), (&it.apart, false)] {
                for p in peers {
                    let Some(&j) = vm_ix.get(&p.vm) else {
                        return bad(format!("VM {}: refers to VM {}, which does not exist", v.id, p.vm));
                    };
                    if i == j {
                        return bad(format!("VM {}: refers to itself", v.id));
                    }
                    match (together, p.required) {
                        (true, true) => {
                            let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                            parent[a.max(b)] = a.min(b);
                        }
                        (true, false) => link(&mut soft_together, i, j),
                        (false, true) => link(&mut apart, i, j),
                        (false, false) => link(&mut soft_apart, i, j),
                    }
                }
            }
        }
        for l in [&mut apart, &mut soft_apart, &mut soft_together] {
            l.iter_mut().for_each(|x| {
                x.sort_unstable();
                x.dedup();
            });
        }
        let mut residents = vec![BTreeSet::new(); n];
        for (v, &p) in pos.iter().enumerate().filter(|(_, p)| **p != NONE) {
            residents[p].insert(v);
            (0..2).for_each(|d| free[p][d] -= need[v][d]);
        }
        let mut groups: Vec<Vec<usize>> = vec![];
        let mut group = vec![0; m];
        for i in 0..m {
            let r = root(&mut parent, i);
            if r == i {
                group[i] = groups.len();
                groups.push(vec![i]);
            } else {
                group[i] = group[r];
                groups[group[r]].push(i);
            }
        }
        let total = cap.iter().fold([0, 0], |a: Res, c: &Res| [a[0] + c[0], a[1] + c[1]]);
        let mut st = State {
            input, domain, domains, cap, free, disk_free, residents, need, pos, replicas, apart, soft_apart,
            soft_together, group, groups, rank: vec![], total, scenarios: vec![],
        };
        let mut order: Vec<usize> = (0..st.groups.len()).collect();
        order.sort_by_key(|g| (std::cmp::Reverse(st.size(st.unit(&st.groups[*g]).need)), *g));
        st.rank = vec![0; order.len()];
        order.iter().enumerate().for_each(|(r, g)| st.rank[*g] = r);
        st.build_scenarios()?;
        Ok(st)
    }

    /// Dominant size in millionths of the cluster.
    pub fn size(&self, r: Res) -> i128 {
        (0..2).map(|d| r[d] as i128 * 1_000_000 / (self.total[d] as i128).max(1)).max().unwrap()
    }

    pub fn unit(&self, vms: &[usize]) -> Unit {
        let need = vms.iter().fold([0, 0], |a, v| [a[0] + self.need[*v][0], a[1] + self.need[*v][1]]);
        Unit { vms: vms.to_vec(), need }
    }

    pub fn online(&self, n: usize) -> bool {
        self.input.nodes[n].online
    }

    /// Can receive new VMs and replicas, and its replicas count as reachable.
    pub fn usable(&self, n: usize) -> bool {
        self.input.nodes[n].online && !self.input.nodes[n].maintenance
    }

    pub fn node_id(&self, n: usize) -> String {
        self.input.nodes[n].id.clone()
    }

    pub fn vm_id(&self, v: usize) -> u32 {
        self.input.vms[v].id
    }

    pub fn ids(&self, vms: &[usize]) -> Vec<u32> {
        vms.iter().map(|v| self.vm_id(*v)).collect()
    }

    pub fn node_index(&self, id: &str) -> Result<usize, InputError> {
        self.input
            .nodes
            .binary_search_by(|n| n.id.as_str().cmp(id))
            .map_err(|_| InputError(format!("unknown node '{id}'")))
    }

    pub fn set_pos(&mut self, vms: &[usize], to: usize) {
        for &v in vms {
            let from = self.pos[v];
            if from != NONE {
                self.residents[from].remove(&v);
                (0..2).for_each(|d| self.free[from][d] += self.need[v][d]);
            }
            if to != NONE {
                self.residents[to].insert(v);
                (0..2).for_each(|d| self.free[to][d] -= self.need[v][d]);
            }
            self.pos[v] = to;
            self.input.vms[v].node = (to != NONE).then(|| self.node_id(to));
        }
    }

    fn disk(&mut self, v: usize, n: usize, sign: i64) {
        let vm = &self.input.vms[v];
        *self.disk_free[n].get_mut(vm.intent.class.as_ref().unwrap()).unwrap() += sign * vm.disk_gib as i64;
    }

    pub fn add_replica(&mut self, v: usize, n: usize) {
        self.disk(v, n, -1);
        self.replicas[v].push(n);
        self.replicas[v].sort_unstable();
        self.sync_replicas(v);
    }

    pub fn drop_replica(&mut self, v: usize, n: usize) {
        self.disk(v, n, 1);
        self.replicas[v].retain(|r| *r != n);
        self.sync_replicas(v);
    }

    fn sync_replicas(&mut self, v: usize) {
        self.input.vms[v].replicas_on = self.replicas[v].iter().map(|r| self.input.nodes[*r].id.clone()).collect();
    }

    pub fn tolerate(&self, v: usize) -> Tolerate {
        self.input.vms[v].intent.tolerate
    }

    /// A promise holds as long as total failures do not exceed the promised ones.
    pub fn covers(&self, v: usize, s: &Scenario) -> bool {
        let t = self.tolerate(v);
        let failed = if t.level == Level::Node { s.down.len() } else { s.domains };
        failed <= t.failures as usize
    }

    pub fn alive(&self, v: usize) -> usize {
        self.replicas[v].iter().filter(|r| self.usable(**r)).count()
    }

    pub fn data_available(&self, v: usize) -> bool {
        self.replicas[v].is_empty() || self.alive(v) * 2 > self.replicas[v].len()
    }

    /// Would a majority of replicas remain after the failures left to exhaust each promise in the
    /// group? The worst case is computed directly, without enumerating.
    pub fn data_survives(&self, v: usize) -> bool {
        let total = self.replicas[v].len();
        if total == 0 {
            return true;
        }
        let alive: Vec<usize> = self.replicas[v].iter().copied().filter(|r| self.usable(*r)).collect();
        let offline: Vec<usize> = (0..self.cap.len()).filter(|n| !self.online(*n)).collect();
        let down: BTreeSet<usize> = offline.iter().map(|n| self.domain[*n]).collect();
        self.groups[self.group[v]].iter().all(|w| {
            let t = self.tolerate(*w);
            let left = match t.level {
                Level::Node => {
                    let Some(extra) = (t.failures as usize).checked_sub(offline.len()) else { return true };
                    alive.len().saturating_sub(extra)
                }
                Level::Domain => {
                    let Some(extra) = (t.failures as usize).checked_sub(down.len()) else { return true };
                    let mut per = BTreeMap::<usize, usize>::new();
                    for r in alive.iter().filter(|r| !down.contains(&self.domain[**r])) {
                        *per.entry(self.domain[*r]).or_default() += 1;
                    }
                    let mut per: Vec<usize> = per.into_values().collect();
                    per.sort_unstable_by(|a, b| b.cmp(a));
                    per.iter().skip(extra).sum()
                }
            };
            t.failures == 0 || left * 2 > total
        })
    }

    /// All node subsets up to the promised maximum are enough, plus whole domains: losing half
    /// a domain is never worse than losing all of it.
    pub fn build_scenarios(&mut self) -> Result<(), InputError> {
        let max = |l| {
            let t = self.input.vms.iter().map(|v| v.intent.tolerate);
            t.filter(|t| t.level == l && t.failures > 0).map(|t| t.failures as usize).max()
        };
        let n = self.cap.len();
        let (up, down): (Vec<usize>, Vec<usize>) = (0..n).partition(|i| self.online(*i));
        let hit: BTreeSet<usize> = down.iter().map(|i| self.domain[*i]).collect();
        let healthy: Vec<usize> = (0..self.domains.len()).filter(|d| !hit.contains(d)).collect();
        let nodes = max(Level::Node).and_then(|f| f.checked_sub(down.len()));
        let doms = max(Level::Domain).and_then(|f| f.checked_sub(hit.len()));
        let count = |len: usize, k: Option<usize>| k.map_or(0, |k| (0..=k as u64).map(|i| choose(len as u64, i)).sum());
        if count(up.len(), nodes) + count(healthy.len(), doms) > MAX_SCENARIOS {
            return bad(format!("too many failure combinations (maximum {MAX_SCENARIOS}): reduce the failures to tolerate"));
        }
        let mut out = vec![];
        if let Some(k) = nodes {
            subsets(&up, k, &mut |s| {
                let mut d = [down.as_slice(), s.as_slice()].concat();
                d.sort_unstable();
                let domains = d.iter().map(|i| self.domain[*i]).collect::<BTreeSet<_>>().len();
                out.push(Scenario { down: d, domains });
            });
        }
        if let Some(k) = doms {
            subsets(&healthy, k, &mut |s| {
                let d = (0..n).filter(|i| hit.contains(&self.domain[*i]) || s.contains(&self.domain[*i])).collect();
                out.push(Scenario { down: d, domains: hit.len() + s.len() });
            });
        }
        out.retain(|s| !s.down.is_empty());
        self.scenarios = out;
        Ok(())
    }

    /// Everything that prevents running `u` on `n`, not counting the reserve.
    pub fn reasons(&self, u: &Unit, n: usize) -> Vec<Reason> {
        let mut out = vec![];
        if !self.online(n) {
            out.push(Reason::Offline);
        } else if !self.usable(n) {
            out.push(Reason::Maintenance);
        }
        let miss = |d: usize| (u.need[d] - self.free[n][d]).max(0) as u64;
        if miss(0) > 0 {
            out.push(Reason::Cpu { missing: miss(0) });
        }
        if miss(1) > 0 {
            out.push(Reason::Memory { missing_mib: miss(1) });
        }
        for &v in &u.vms {
            for &o in self.apart[v].iter().filter(|o| self.pos[**o] == n && !u.vms.contains(o)) {
                out.push(Reason::Apart { vm: self.vm_id(v), other: self.vm_id(o) });
            }
        }
        for &o in self.groups[self.group[u.vms[0]]].iter().filter(|o| !u.vms.contains(o)) {
            let p = self.pos[o];
            if p != NONE && p != n {
                out.push(Reason::Together { vm: self.vm_id(u.vms[0]), other: self.vm_id(o), node: self.node_id(p) });
            }
        }
        out
    }

    /// Dominant usage in thousandths, bounded so that arithmetic does not overflow.
    pub fn load(&self, n: usize, extra: Res) -> i64 {
        (0..2).map(|d| (self.cap[n][d] - self.free[n][d] + extra[d]) * 1000 / self.cap[n][d]).max().unwrap().clamp(0, 10_000)
    }
}

fn link(l: &mut [Vec<usize>], i: usize, j: usize) {
    l[i].push(j);
    l[j].push(i);
}

fn choose(n: u64, k: u64) -> u64 {
    if k > n { 0 } else { (0..k).fold(1, |a, i| a * (n - i) / (i + 1)) }
}

/// Subsets of 0 to `k` elements, always in the same order.
fn subsets(items: &[usize], k: usize, f: &mut impl FnMut(&Vec<usize>)) {
    fn go(items: &[usize], from: usize, left: usize, cur: &mut Vec<usize>, f: &mut impl FnMut(&Vec<usize>)) {
        if left == 0 {
            return f(cur);
        }
        for i in from..items.len() {
            cur.push(items[i]);
            go(items, i + 1, left - 1, cur, f);
            cur.pop();
        }
    }
    (0..=k).for_each(|s| go(items, 0, s, &mut vec![], f));
}
