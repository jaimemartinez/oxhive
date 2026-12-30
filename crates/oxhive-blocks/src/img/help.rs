// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `--help` and `--version`.

use super::Tool;

pub const VERSION: &str = concat!("oxhive-img version ", env!("CARGO_PKG_VERSION"), "\n");

const ORDERS: &str = "\
  amend [--object OBJECT] [--image-opts] [-p] [-q] [-f FMT] [-t CACHE] [--force] -o OPTIONS FILENAME
  bench [-c COUNT] [-d DEPTH] [-f FMT] [--flush-interval=FLUSH_INTERVAL] [-i AIO] [-n] [--no-drain] [-o OFFSET] [--pattern=PATTERN] [-q]
        [-s BUFFER_SIZE] [-S STEP_SIZE] [-t CACHE] [-w] [-U] FILENAME
  bitmap (--merge SOURCE | --add | --remove | --clear | --enable | --disable)... [-b SOURCE_FILE [-F SOURCE_FMT]] [-g GRANULARITY]
         [--object OBJECT] [--image-opts] [-f FMT] FILENAME BITMAP
  check [--object OBJECT] [--image-opts] [-q] [-f FMT] [--output=human|json] [-r leaks|all] [-T SRC_CACHE] [-U] FILENAME
  commit [--object OBJECT] [--image-opts] [-q] [-f FMT] [-t CACHE] [-b BASE] [-r RATE_LIMIT] [-d] [-p] FILENAME
  compare [--object OBJECT] [--image-opts] [-f FMT] [-F FMT] [-T SRC_CACHE] [-p] [-q] [-s] [-U] FILENAME1 FILENAME2
  convert [--object OBJECT] [--image-opts] [--target-image-opts] [--target-is-zero] [--bitmaps [--skip-broken-bitmaps]] [-U] [-C] [-c] [-p] [-q] [-n]
          [-f FMT] [-t CACHE] [-T SRC_CACHE] [-O OUTPUT_FMT] [-B BACKING_FILE [-F BACKING_FMT]] [-o OPTIONS] [-l SNAPSHOT] [-S SPARSE_SIZE]
          [-r RATE_LIMIT] [-m THREADS] [-W] [--salvage] FILENAME [FILENAME2 [...]] OUTPUT_FILENAME
  create [--object OBJECT] [-q] [-f FMT] [-b BACKING_FILE [-F BACKING_FMT]] [-u] [-o OPTIONS] FILENAME [SIZE]
  dd [--image-opts] [-U] [-f FMT] [-O OUTPUT_FMT] [bs=BLOCK_SIZE] [count=BLOCKS] [skip=BLOCKS] if=INPUT of=OUTPUT
  info [--object OBJECT] [--image-opts] [-f FMT] [--output=human|json] [--backing-chain] [-U] FILENAME
  map [--object OBJECT] [--image-opts] [-f FMT] [--start-offset=OFFSET] [--max-length=LEN] [--output=human|json] [-U] FILENAME
  measure [--output=human|json] [-O OUTPUT_FMT] [-o OPTIONS] [--size N | [--object OBJECT] [--image-opts] [-f FMT] [-l SNAPSHOT] FILENAME]
  rebase [--object OBJECT] [--image-opts] [-U] [-q] [-f FMT] [-t CACHE] [-T SRC_CACHE] [-p] [-u] [-c] -b BACKING_FILE [-F BACKING_FMT] FILENAME
  resize [--object OBJECT] [--image-opts] [-f FMT] [--preallocation=PREALLOC] [-q] [--shrink] FILENAME [+|-]SIZE
  snapshot [--object OBJECT] [--image-opts] [-U] [-q] [-l | -a SNAPSHOT | -c SNAPSHOT | -d SNAPSHOT] FILENAME
";

const PARAMETERS: &str = "\
  FMT is the format of an image. It is guessed in most cases
  CACHE is how the drive is used: none, writeback (when nothing is said, but for convert), writethrough, directsync and unsafe (when nothing
    is said, for convert)
  OBJECT is mostly a password: 'secret,id=NAME,file=FILE', or 'secret_keyring,id=NAME,serial=KEY' for one in the keyring of the system. With
    'data=PASSWORD' everybody who uses this computer sees it in the list of processes: only for tests
  SIZE is in bytes, or with k, M, G, T, P or E for powers of 1024
  OPTIONS is a list, as name=value,name=value. '-o help' says which ones a format has
  SNAPSHOT is its ID or its name, or 'snapshot.id=ID,snapshot.name=NAME'
  '-c' compresses the image (qcow2 only)
  '-u' does not look at what is behind the image
  '-p' shows how far it is, and '-q' says nothing but errors
  '-S' is how many bytes of zeros in a row are left out (4k). With 0 everything is written
  '-n' writes in an image that is already there
  '-m' is how many threads copy at once (8), and '-W' lets them write in any order
  '-s' of compare also looks at the size and at where there is something
";

pub fn print(tool: &mut Tool) {
    let name = tool.name.clone();
    tool.say(format_args!(
        "{VERSION}usage: {name} [standard options] command [command options]\n\n    '-h', '--help'       display this help and exit\n    \
         '-V', '--version'    output version information and exit\n\nCommand syntax:\n{ORDERS}\nCommand parameters:\n{PARAMETERS}\n\
         Supported formats: {}\n",
        crate::open::opened().join(" ")
    ));
}
