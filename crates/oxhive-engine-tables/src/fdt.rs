// Public: Devicetree Specification 0.4, chapter 5
//! A flattened device tree: what a machine without ACPI tells of itself to its guest.
//!
//! Each new property and each new node is written before those that there were: it is how the trees of these machines have always been, and guests number their devices in the order in which they find them.

use crate::machine::Span;
use std::borrow::Cow;

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Node {
    name: String,
    /// In the order in which they were made.
    props: Vec<(Cow<'static, str>, Vec<u8>)>,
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
            None => self.props.push((name.into(), value)),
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
        self.keeping(&[])
    }
    /// The same, with places of the memory that nobody may use: where each one is, and how long.
    fn keeping(&self, kept: &[[u64; 2]]) -> Vec<u8> {
        let (mut nodes, mut names) = (Vec::new(), Vec::new());
        self.write(&mut nodes, &mut names);
        nodes.extend_from_slice(&END.to_be_bytes());
        // The header, of ten words, and the list of the memory that is kept, that ends with zeros.
        let first = 40 + 16 * (kept.len() + 1);
        let strings = first + nodes.len();
        let mut out = Vec::with_capacity(strings + names.len());
        for word in [0xd00d_feed, strings + names.len(), first, strings, 40, 17, 16, 0, names.len(), nodes.len()] {
            out.extend_from_slice(&(word as u32).to_be_bytes());
        }
        kept.iter().chain([&[0; 2]]).flatten().for_each(|n| out.extend_from_slice(&n.to_be_bytes()));
        out.append(&mut nodes);
        out.append(&mut names);
        out
    }
}

/// The longest file with a tree: that is also all that Linux takes.
pub const LONGEST: u64 = 2 << 20;
/// How many nodes may be one inside of another.
const DEEPEST: usize = 64;

/// A tree that a person made, with what the machine puts in it.
pub struct Given {
    root: Node,
    kept: Vec<[u64; 2]>,
    /// How many cells an address and a size have in the root.
    cells: [u32; 2],
}

/// The words and texts of a file, that may be anything.
struct Words<'a>(&'a [u8]);
impl<'a> Words<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (now, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(now)
    }
    fn word(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_be_bytes)
    }
    /// The first `n` of what goes up to the next word.
    fn padded(&mut self, n: usize) -> Option<&'a [u8]> {
        self.take(n.checked_next_multiple_of(4)?)?.get(..n)
    }
}
fn text(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|b| *b == 0)?;
    String::from_utf8(bytes[..end].to_vec()).ok()
}

impl Given {
    pub fn read(file: &[u8]) -> Result<Given, String> {
        let bad = || "it is no tree of devices, or it is broken".to_string();
        let word = |n: usize| file.get(n * 4..n * 4 + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes).ok_or_else(bad);
        let from = |n: u32| file.get(n as usize..).ok_or_else(bad);
        // The version of now is the 17, and what it needs that others know is the 16.
        if word(0)? != 0xd00d_feed || word(1)? as usize > file.len() || word(5)? < 16 || word(6)? > 17 {
            return Err(bad());
        }
        let mut kept = Vec::new();
        for one in from(word(4)?)?.as_chunks::<16>().0 {
            let n = u128::from_be_bytes(*one);
            if n == 0 {
                break;
            }
            kept.push([(n >> 64) as u64, n as u64]);
        }
        let mut words = Words(from(word(2)?)?);
        let root = nodes(&mut words, from(word(3)?)?).ok_or_else(bad)?;
        let cells = |name: &str| root.props.iter().find(|p| p.0 == name).map_or(Some(0), |p| p.1.as_slice().try_into().ok().map(u32::from_be_bytes));
        let cells = [cells("#address-cells"), cells("#size-cells")].map(|n| n.filter(|n| [1, 2].contains(n)));
        let [Some(address), Some(size)] = cells else { return Err("dtb file invalid (#address-cells or #size-cells 0)".into()) };
        Ok(Given { root, kept, cells: [address, size] })
    }
    /// In the cells that its root has for an address, or for a size.
    fn number(&self, size: bool, n: u64) -> Result<Vec<u8>, String> {
        match (self.cells[usize::from(size)], u32::try_from(n)) {
            (1, Ok(n)) => Ok(n.to_be_bytes().to_vec()),
            (1, Err(_)) => Err("dtb file not compatible with RAM size > 4GB".into()),
            _ => Ok(n.to_be_bytes().to_vec()),
        }
    }
    /// All the memory, with its node, in the place of the one that the file says.
    pub fn memory(&mut self, all: &[(Span, Option<u32>)]) -> Result<&mut Given, String> {
        self.root.nodes.retain(|n| n.name != "memory" && !n.name.starts_with("memory@"));
        for (span, of) in all {
            let place = [self.number(false, span.first)?, self.number(true, span.len())?].concat();
            let node = self.root.at(&format!("memory@{:x}", span.first));
            node.texts("device_type", &["memory"]).bytes("reg", place);
            if let Some(of) = of {
                node.cells("numa-node-id", &[*of]);
            }
        }
        Ok(self)
    }
    /// What the kernel is told, and where its first disk is.
    pub fn chosen(&mut self, line: &str, disk: Option<Span>) -> Result<&mut Given, String> {
        let disk = disk.map(|d| Ok::<_, String>([self.number(false, d.first)?, self.number(false, d.last.saturating_add(1))?])).transpose()?;
        let chosen = self.root.at("chosen");
        if !line.is_empty() {
            chosen.texts("bootargs", &[line]);
        }
        if let Some([first, end]) = disk {
            chosen.bytes("linux,initrd-start", first).bytes("linux,initrd-end", end);
        }
        Ok(self)
    }
    /// One of the root, that is made again from nothing.
    pub(crate) fn again(&mut self, name: &str) -> &mut Node {
        self.root.nodes.retain(|n| n.name != name);
        self.root.at(name)
    }
    pub fn tree(&self) -> Vec<u8> {
        self.root.keeping(&self.kept)
    }
}

/// The root with all that it has. `None` if it is not well made.
fn nodes(words: &mut Words, names: &[u8]) -> Option<Node> {
    let mut open: Vec<Node> = Vec::new();
    loop {
        match words.word()? {
            BEGIN_NODE => {
                let name = text(words.0)?;
                words.padded(name.len() + 1)?;
                if open.len() == DEEPEST {
                    return None;
                }
                open.push(Node::new(name));
            }
            PROP => {
                let (len, name) = (words.word()? as usize, words.word()? as usize);
                let name = text(names.get(name..)?)?;
                open.last_mut()?.props.push((name.into(), words.padded(len)?.to_vec()));
            }
            END_NODE => {
                let mut done = open.pop()?;
                // In a file they are from the newest to the oldest.
                done.props.reverse();
                done.nodes.reverse();
                match open.last_mut() {
                    Some(over) => over.nodes.push(done),
                    None => return Some(done),
                }
            }
            NOTHING => {}
            _ => return None,
        }
    }
}

const BEGIN_NODE: u32 = 1;
const END_NODE: u32 = 2;
const PROP: u32 = 3;
const NOTHING: u32 = 4;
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
    fn one_that_is_given_stays_as_it_was_but_for_what_the_machine_says() {
        let mut root = Node::new("");
        root.cells("#address-cells", &[2]).cells("#size-cells", &[1]).texts("model", &["mine"]);
        root.at("memory").cells("reg", &[1, 2, 3]);
        root.at("chosen").texts("bootargs", &["old"]).texts("stdout-path", &["/port"]);
        root.at("soc").at("port").cells("reg", &[7]);
        let file = root.keeping(&[[0x1000, 0x2000]]);
        // As it came, byte by byte.
        assert_eq!(Given::read(&file).unwrap().tree(), file);
        let mut given = Given::read(&file).unwrap();
        given.memory(&[(Span::of(0x4000_0000, 1 << 20).unwrap(), Some(1))]).unwrap().chosen("new", Span::of(0x4100_0000, 0x10)).unwrap();
        let now = &given.root;
        let get = |node: &str, prop: &str| now.nodes.iter().find(|n| n.name == node).and_then(|n| n.props.iter().find(|p| p.0 == prop)).map(|p| p.1.clone());
        assert_eq!(get("memory", "reg"), None);
        assert_eq!(get("memory@40000000", "reg").unwrap(), [0, 0, 0, 0, 0x40, 0, 0, 0, 0, 0x10, 0, 0]);
        assert_eq!((get("chosen", "bootargs").unwrap(), get("chosen", "stdout-path").unwrap()), (b"new\0".to_vec(), b"/port\0".to_vec()));
        assert_eq!(get("chosen", "linux,initrd-end").unwrap(), 0x4100_0010u64.to_be_bytes());
        assert!(given.memory(&[(Span::of(0, 1 << 32).unwrap(), None)]).is_err_and(|e| e.contains("4GB")));
        // No file breaks it, wherever it is cut or changed.
        for n in 0..file.len() {
            let _ = Given::read(&file[..n]).map(|g| g.tree());
            for b in [0, 1, 0x7f, 0xff] {
                let mut bad = file.clone();
                bad[n] = b;
                let _ = Given::read(&bad).map(|g| g.tree());
            }
        }
        let deep = |n: usize| (0..n).fold(Node::new("x"), |all, _| {
            let mut over = Node::new("x");
            over.add(all);
            over
        });
        let mut root = Node::new("");
        root.cells("#address-cells", &[1]).cells("#size-cells", &[1]).add(deep(1000));
        assert!(Given::read(&root.tree()).is_err());
        assert!(Given::read(&Node::new("").tree()).is_err_and(|e| e.contains("cells")));
    }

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
