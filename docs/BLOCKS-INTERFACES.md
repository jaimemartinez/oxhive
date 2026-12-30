# The disks: who calls what (for those who write them; it goes away when they are joined)

`Bytes`, `Node`, `Status`, `Preallocation`, `Error` and `qcow2::format` are in the tree and are not changed without asking.

```rust
// qcow2/image.rs ------------------------------------------------ (A)
pub struct Image {
    pub(crate) file: Arc<dyn Bytes>,          // the tables, and the data if there is no external file
    pub(crate) data: Option<Arc<dyn Bytes>>,  // the external data file
    pub(crate) backing: Option<Arc<dyn Node>>,
    pub(crate) tables: Mutex<Tables>,
    pub(crate) guard: Guard,                  // reads and writes under way
    ..
}
impl Image {
    /// Reads the header and L1. `parts` gives what the header names: the backing disk and the data file. A dirty image that is opened to be written is repaired first.
    pub fn open(file: Arc<dyn Bytes>, how: Open, parts: &dyn Fn(&Header) -> Result<Parts>) -> Result<Self>;
    pub(crate) fn quiet(&self) -> Quiet<'_>;  // waits for what is under way and holds back the rest while it lives: for snapshots and resizing
    pub fn header(&self) -> Header;           // a copy
    pub fn close(&self) -> Result<()>;        // commit, and the dirty bit off
}
pub struct Open { pub write: bool, pub check: bool, pub cache: usize /* bytes of tables in memory */, pub unmap: bool }
pub struct Parts { pub backing: Option<Arc<dyn Node>>, pub data: Option<Arc<dyn Bytes>> }
impl Node for Image { .. }

// qcow2/tables.rs ----------------------------------------------- (A)
pub struct Tables {
    pub header: Header,
    pub l1: Vec<u64>,               // active, as numbers
    pub snapshots: Vec<Snapshot>,
    pub refs: Refs,
    ..
}
impl Tables {
    /// The entry of a guest cluster and, with extended L2, its bitmap (0 without it).
    pub fn entry(&mut self, file: &dyn Bytes, cluster: u64) -> Result<(u64, u64)>;
    /// Changes it. The table is made (or copied, if a snapshot shares it) when needed.
    pub fn set_entry(&mut self, file: &dyn Bytes, cluster: u64, entry: u64, bitmap: u64) -> Result<()>;
    /// `count` clusters together with refcount 1, the first that are free. Returns the offset in the file.
    pub fn allocate(&mut self, file: &dyn Bytes, count: u64) -> Result<u64>;
    /// One use less of each cluster of those bytes, once what pointed to them is gone from the drive: it counts at the next `commit`.
    pub fn release(&mut self, at: u64, len: u64);
    /// Writes all that is pending in the order that a power cut needs, and waits for the drive.
    pub fn commit(&mut self, file: &dyn Bytes) -> Result<()>;
    /// Writes the header now, by itself, and waits for the drive. What it points to has to be on the drive already.
    pub fn write_header(&mut self, file: &dyn Bytes) -> Result<()>;
    /// Version 3: the image says that its refcounts may be wrong until `clean`. Waits for the drive.
    pub fn dirty(&mut self, file: &dyn Bytes) -> Result<()>;
    pub fn clean(&mut self, file: &dyn Bytes) -> Result<()>;
    /// Forgets the tables that are in memory, after a `commit`: for who wrote in the file by itself.
    pub fn forget(&mut self);
}

// qcow2/refs.rs ------------------------------------------------- (A)
impl Refs {
    pub fn get(&mut self, file: &dyn Bytes, cluster: u64) -> Result<u64>;           // 0 if it has no block. `cluster`: number of host cluster
    /// EINVAL below 0 or above the maximum. The blocks are made when needed.
    pub fn change(&mut self, file: &dyn Bytes, cluster: u64, by: i64) -> Result<()>;
    pub fn table(&self) -> &[u64];                                                    // as it is in the file
}

// qcow2/snapshot.rs --------------------------------------------- (B)
#[derive(Clone, Debug)]
pub struct Snapshot { pub id: String, pub name: String, pub l1_at: u64, pub l1_size: u32, pub seconds: u32, pub nanoseconds: u32, pub clock: u64,
    pub state_size: u64, pub disk_size: u64, pub icount: Option<u64>, pub extra: Vec<u8> /* whatever comes after those */, .. }
/// Reads the table of the header (hostile numbers and all).
pub(crate) fn read(header: &Header, file: &dyn Bytes) -> Result<Vec<Snapshot>>;
impl Image {
    pub fn snapshots(&self) -> Vec<Snapshot>;
    pub fn snapshot_create(&self, name: &str, seconds: u32, nanoseconds: u32) -> Result<()>;
    pub fn snapshot_apply(&self, id_or_name: &str) -> Result<()>;
    pub fn snapshot_delete(&self, id: &str, name: &str) -> Result<()>;
    pub fn snapshot_open(&self, id_or_name: &str) -> Result<()>;   // only to be read: this image shows that one from now on
}
// qcow2/check.rs ------------------------------------------------ (B)
#[derive(Clone, Copy, PartialEq, Eq)] pub enum Fix { No, Leaks, All }
#[derive(Clone, Debug, Default)] pub struct Report { pub check_errors: u64, pub corruptions: u64, pub leaks: u64, pub corruptions_fixed: u64, pub leaks_fixed: u64,
    pub end: u64, pub total: u64, pub allocated: u64, pub fragmented: u64, pub compressed: u64 }
impl Image { pub fn check(&self, fix: Fix, say: &mut dyn FnMut(&str) /* each line, without its end */) -> Result<Report>; }
/// For `Image::open`, before there is an Image: the same work on the tables.
pub(crate) fn check_tables(tables: &mut Tables, file: &dyn Bytes, fix: Fix, say: &mut dyn FnMut(&str)) -> Result<Report>;
// qcow2/resize.rs ----------------------------------------------- (B)
impl Image { pub(crate) fn resize_to(&self, len: u64, preallocation: Preallocation) -> Result<()>; }
// qcow2/create.rs ----------------------------------------------- (B)
#[derive(Clone, Debug)] pub struct Options { pub size: u64, pub version: u32, pub cluster_size: u64, pub refcount_bits: u32, pub lazy_refcounts: bool, pub extended_l2: bool,
    pub compression: u8, pub preallocation: Preallocation, pub backing_file: Option<String>, pub backing_format: Option<String>,
    pub data_file: Option<String>, pub data_file_raw: bool }   // Default: what qemu-img does without options
/// `file` is empty. Leaves an image that is on the drive.
pub fn create(file: Arc<dyn Bytes>, data: Option<Arc<dyn Bytes>>, options: &Options) -> Result<()>;
// qcow2/bitmaps.rs ---------------------------------------------- (B)
pub struct BitmapInfo { pub name: String, pub granularity: u64, pub in_use: bool, pub auto: bool }
impl Image { pub fn bitmaps(&self) -> Result<Vec<BitmapInfo>>; }
pub(crate) fn places(header: &Header, file: &dyn Bytes) -> Result<Vec<(u64, u64)>>;   // what the bitmaps take in the file, (offset, length): for the check

// bytes.rs (the trait), file.rs, raw.rs, open.rs, memory.rs ------ (D)
pub struct FileBytes;  impl FileBytes {
    pub fn open(name: &str, how: Access) -> Result<Self>;      // takes the locks that qemu-img takes, and refuses with its text
    pub fn create(name: &str, len: u64, preallocation: Preallocation) -> Result<()>;
}
pub struct Access { pub write: bool, pub resize: bool, pub share: bool /* -U */, pub cache: Cache, pub unmap: bool }
#[derive(Clone, Copy, PartialEq, Eq, Default)] pub enum Cache { #[default] Writeback, None, Writethrough, Directsync, Unsafe }   // Cache::parse(text) -> Option<Self>
pub struct Raw; impl Raw { pub fn new(file: Arc<dyn Bytes>, writable: bool) -> Result<Self>; }  impl Node for Raw
/// open.rs
#[derive(Clone)] pub struct Want { pub format: Option<String>, pub access: Access, pub backing: bool, pub check: bool, pub data: bool /* no: only the tables are looked at */ }
pub fn open(name: &str, want: &Want) -> Result<Arc<dyn Node>>;    // names with driver options (`json:`, `driver=...`) come later
pub fn probe(first: &[u8], name: &str) -> &'static str;             // of a format that is not ours yet, `open` says so: it is never taken for raw
pub fn full_backing_name(of: &str, backing: &str) -> Result<String>;
/// memory.rs: Bytes in memory. With `Memory::cut(seed)`, a file as a power cut could have left it: of what was written since the last `sync`, any sectors of 512 bytes.
pub struct Memory;

// img/*.rs, bin/oxhive-img.rs ------------------------------------ (C)
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32;
```
