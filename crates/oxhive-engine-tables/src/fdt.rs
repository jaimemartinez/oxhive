// Public: Devicetree Specification 0.4, chapter 5
//! A flattened device tree: what a machine without ACPI tells of itself to its guest.
//!
//! Each new property and each new node is written before those that there were: it is how the trees of these machines have always been, and guests number their devices in the order in which they find them.

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Node {
    name: String,
    /// In the order in which they were made.
    props: Vec<(&'static str, Vec<u8>)>,
    nodes: Vec<Node>,
}

impl Node {
    pub fn new(name: impl Into<String>) -> Node {
        Node { name: name.into(), ..Node::default() }
    }
    /// One that is there already keeps its place.
    pub fn bytes(&mut self, name: &'static str, value: Vec<u8>) -> &mut Node {
        match self.props.iter_mut().find(|p| p.0 == name) {
            Some(old) => old.1 = value,
            None => self.props.push((name, value)),
        }
        self
    }
    /// One that says something by being there.
    pub fn mark(&mut self, name: &'static str) -> &mut Node {
        self.bytes(name, Vec::new())
    }
    pub fn cells(&mut self, name: &'static str, cells: &[u32]) -> &mut Node {
        self.bytes(name, cells.iter().flat_map(|c| c.to_be_bytes()).collect())
    }
    /// Numbers of two cells.
    pub fn wide(&mut self, name: &'static str, numbers: &[u64]) -> &mut Node {
        self.bytes(name, numbers.iter().flat_map(|c| c.to_be_bytes()).collect())
    }
    pub fn texts(&mut self, name: &'static str, texts: &[&str]) -> &mut Node {
        self.bytes(name, texts.iter().flat_map(|t| t.bytes().chain([0])).collect())
    }
    pub fn add(&mut self, node: Node) -> &mut Node {
        self.nodes.push(node);
        self
    }
    /// The one inside of it with that name, that is made if it is not there.
    pub fn at(&mut self, name: &str) -> &mut Node {
        let n = self.nodes.iter().position(|n| n.name == name).unwrap_or_else(|| {
            self.nodes.push(Node::new(name));
            self.nodes.len() - 1
        });
        &mut self.nodes[n]
    }

    pub fn name(&self) -> &str {
        &self.name
    }
    /// Its properties, in the order in which they are written.
    pub fn properties(&self) -> impl Iterator<Item = (&'static str, &[u8])> {
        self.props.iter().rev().map(|(name, value)| (*name, value.as_slice()))
    }
    /// And what is inside of it.
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.iter().rev()
    }

    fn write(&self, out: &mut Vec<u8>, names: &mut Vec<u8>) {
        let pad = |out: &mut Vec<u8>| out.resize(out.len().next_multiple_of(4), 0);
        out.extend_from_slice(&BEGIN_NODE.to_be_bytes());
        out.extend_from_slice(self.name.as_bytes());
        out.push(0);
        pad(out);
        for (name, value) in self.props.iter().rev() {
            for word in [PROP, value.len() as u32, place(names, name)] {
                out.extend_from_slice(&word.to_be_bytes());
            }
            out.extend_from_slice(value);
            pad(out);
        }
        self.nodes.iter().rev().for_each(|n| n.write(out, names));
        out.extend_from_slice(&END_NODE.to_be_bytes());
    }
    /// The whole tree, with this node as its root.
    pub fn tree(&self) -> Vec<u8> {
        let (mut nodes, mut names) = (Vec::new(), Vec::new());
        self.write(&mut nodes, &mut names);
        nodes.extend_from_slice(&END.to_be_bytes());
        // The header, of ten words, and the list of the memory that is kept, that is empty.
        let first = 40 + 16;
        let strings = first + nodes.len();
        let mut out = Vec::with_capacity(strings + names.len());
        for word in [0xd00d_feed, strings + names.len(), first, strings, 40, 17, 16, 0, names.len(), nodes.len()] {
            out.extend_from_slice(&(word as u32).to_be_bytes());
        }
        out.extend_from_slice(&[0; 16]);
        out.append(&mut nodes);
        out.append(&mut names);
        out
    }
}

const BEGIN_NODE: u32 = 1;
const END_NODE: u32 = 2;
const PROP: u32 = 3;
const END: u32 = 9;

/// Where a name is among those of the properties: it is written the first time.
fn place(names: &mut Vec<u8>, name: &str) -> u32 {
    let mut at = 0;
    for old in names.split(|b| *b == 0) {
        if old == name.as_bytes() {
            return at as u32;
        }
        at += old.len() + 1;
    }
    let at = names.len() as u32;
    names.extend_from_slice(name.as_bytes());
    names.push(0);
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_new_goes_first() {
        let mut root = Node::new("");
        root.cells("a", &[1]).texts("bb", &["x", "yz"]).cells("a", &[2]);
        root.at("one").mark("a");
        root.at("two");
        root.at("one").mark("c");
        let t = root.tree();
        let word = |n: usize| u32::from_be_bytes(t[n..n + 4].try_into().unwrap());
        assert_eq!((word(0), word(4) as usize, word(8)), (0xd00d_feed, t.len(), 56));
        let names = &t[word(12) as usize..];
        assert_eq!(names, b"bb\0a\0c\0");
        // The root, without a name; then `bb`, of five bytes.
        assert_eq!([word(56), word(60), word(64), word(68), word(72)], [BEGIN_NODE, 0, PROP, 5, 0]);
        assert_eq!(&t[76..84], b"x\0yz\0\0\0\0");
        let two = t.windows(4).position(|w| w == b"two\0").unwrap();
        assert!(two < t.windows(4).position(|w| w == b"one\0").unwrap());
        assert_eq!(word(word(12) as usize - 4), END);
    }
}
