// Own
//! The commands that there are, and what `help` says of them.

use super::command::{Command, Refusal, Understood, allocated, discard, open, read, read_pieces, reopen, signal, sleep, truncate, write, write_pieces, zone, zone_append, zone_report};

pub struct Entry {
    pub name: &'static str,
    pub other: &'static str,
    least: usize,
    most: usize,
    /// Without an open image there is nothing to do.
    pub needs_disk: bool,
    /// It asks for the permission to write before anything else.
    pub writes: bool,
    /// Its options, each one with `:` after it if it has a value.
    pub letters: &'static str,
    arguments: &'static str,
    about: &'static str,
    /// What `help` adds when it is asked for this one.
    pub more: &'static str,
    /// Understands the arguments, whose number is already right.
    pub read: fn(&Entry, &[&str]) -> Understood,
}

const ANY: usize = usize::MAX;
const NONE: Entry = Entry {
    name: "",
    other: "",
    least: 0,
    most: 0,
    needs_disk: true,
    writes: false,
    letters: "",
    arguments: "",
    about: "",
    more: "",
    read: |_, _| Ok(Command::Quit),
};

/// In order of name.
#[rustfmt::skip]
pub const COMMANDS: &[Entry] = &[
    Entry { name: "abort", needs_disk: false, about: "ends as a program that crashes", more: "Nothing is flushed or closed.",
        read: |_, _| Ok(Command::Abort), ..NONE },
    Entry { name: "aio_discard", least: 2, most: ANY, writes: true, letters: "Cq", arguments: "[-Cq] off len",
        about: "gives back a stretch of the disk, without waiting for it", more: "-C  report in one line, for a program\n-q  no report", read: discard, ..NONE },
    Entry { name: "aio_flush", about: "waits until nothing that was sent is left to do", more: "It does not ask the drive to keep anything: for that there is 'flush'.",
        read: |_, _| Ok(Command::Settle), ..NONE },
    Entry { name: "aio_read", least: 2, most: ANY, letters: "CiP:qrv", arguments: "[-Ciqrv] [-P pattern] off len [len..]",
        about: "reads a stretch of the disk, without waiting for it",
        more: "-C  report in one line, for a program\n-i  only count an invalid request\n-P  every byte has to be this one\n-q  no report\n-r  register the memory\n-v  show what was read",
        read: read_pieces, ..NONE },
    Entry { name: "aio_write", least: 2, most: ANY, writes: true, letters: "CfiP:qruz", arguments: "[-Cfiqruz] [-P pattern] off len [len..]",
        about: "writes a stretch of the disk, without waiting for it",
        more: "-C  report in one line, for a program\n-f  kept by the drive when it is answered\n-i  only count an invalid request\n-P  the byte to write, 0xcd if none\n-q  no report\n-r  register the memory\n-u  with -z, the room may be given back\n-z  write zeros without sending them",
        read: write_pieces, ..NONE },
    Entry { name: "alloc", other: "a", least: 1, most: 2, arguments: "off [len]", about: "says how much of a stretch is in this layer", read: allocated, ..NONE },
    Entry { name: "break", least: 2, most: 2, arguments: "event tag", about: "stops the first request that reaches an event, and calls it by a tag",
        read: |_, w| Ok(Command::Break { event: w[0].into(), tag: w[1].into() }), ..NONE },
    Entry { name: "close", other: "c", about: "closes the image", read: |_, _| Ok(Command::Close), ..NONE },
    Entry { name: "discard", other: "d", least: 2, most: ANY, writes: true, letters: "Cq", arguments: "[-Cq] off len", about: "gives back a stretch of the disk",
        more: "-C  report in one line, for a program\n-q  no report", read: discard, ..NONE },
    Entry { name: "flush", other: "f", about: "waits until the drive keeps all that was written", read: |_, _| Ok(Command::Flush), ..NONE },
    Entry { name: "help", other: "?", most: 1, needs_disk: false, arguments: "[command]", about: "says how the commands are used",
        read: |_, w| Ok(Command::Help(w.first().map(|c| c.to_string()))), ..NONE },
    Entry { name: "info", other: "i", about: "says what is known of the format of the image", read: |_, _| Ok(Command::Info), ..NONE },
    Entry { name: "length", other: "l", about: "says the size of the disk", read: |_, _| Ok(Command::Length), ..NONE },
    Entry { name: "map", about: "says which stretches of the disk are in this layer", read: |_, _| Ok(Command::Map), ..NONE },
    Entry { name: "open", other: "o", least: 1, most: ANY, needs_disk: false, letters: "rsnCkUt:i:d:o:",
        arguments: "[-rsnCkU] [-t cache] [-i aio] [-d discard] [-o options] [path]", about: "opens an image",
        more: "-r  only to be read\n-s  what is written is thrown away at the end\n-n  as -t none\n-C  keep in this layer what is read from behind\n-k  as -i native\n-U  although another program has it\n-t  cache mode\n-i  threads, native or io_uring\n-d  ignore or unmap\n-o  options of the image, more than once if wanted",
        read: open, ..NONE },
    Entry { name: "quit", other: "q", most: ANY, needs_disk: false, about: "ends the program", read: |_, _| Ok(Command::Quit), ..NONE },
    Entry { name: "read", other: "r", least: 2, most: ANY, letters: "bCl:pP:qrs:v", arguments: "[-bCqrv] [-P pattern [-s off] [-l len]] off len", about: "reads a stretch of the disk",
        more: "-b  the state of the machine and not the disk\n-C  report in one line, for a program\n-l  with -P, compare only so many bytes\n-P  every byte has to be this one\n-q  no report\n-r  register the memory\n-s  with -P, begin to compare so many bytes later\n-v  show what was read",
        read, ..NONE },
    Entry { name: "readv", least: 2, most: ANY, letters: "CP:qrv", arguments: "[-Cqrv] [-P pattern] off len [len..]", about: "reads a stretch of the disk to several pieces of memory",
        more: "-C  report in one line, for a program\n-P  every byte has to be this one\n-q  no report\n-r  register the memory\n-v  show what was read",
        read: read_pieces, ..NONE },
    Entry { name: "remove_break", least: 1, most: 1, arguments: "tag", about: "takes away what 'break' put, and lets go what it had stopped",
        read: |_, w| Ok(Command::RemoveBreak(w[0].into())), ..NONE },
    Entry { name: "reopen", most: ANY, letters: "c:o:rw", arguments: "[-r|-w] [-c cache] [-o options]", about: "changes how the image is used, without closing it",
        more: "-r  only to be read from now on\n-w  also to be written\n-c  cache mode\n-o  options of the image, more than once if wanted\nWhat is not said stays as it was.",
        read: reopen, ..NONE },
    Entry { name: "resume", least: 1, most: 1, arguments: "tag", about: "lets go on a request that 'break' stopped", read: |_, w| Ok(Command::Resume(w[0].into())), ..NONE },
    Entry { name: "sigraise", least: 1, most: 1, needs_disk: false, arguments: "signal", about: "sends itself a signal, by its number", read: signal, ..NONE },
    Entry { name: "sleep", least: 1, most: 1, needs_disk: false, arguments: "milliseconds", about: "waits, while what was sent goes on", read: sleep, ..NONE },
    Entry { name: "truncate", other: "t", least: 1, most: 3, writes: true, letters: "m:", arguments: "[-m preallocation] size", about: "gives the disk another size",
        more: "-m  off, metadata, falloc or full", read: truncate, ..NONE },
    Entry { name: "wait_break", least: 1, most: 1, arguments: "tag", about: "waits until 'break' has stopped a request", read: |_, w| Ok(Command::WaitBreak(w[0].into())), ..NONE },
    Entry { name: "write", other: "w", least: 2, most: ANY, writes: true, letters: "bcCfnpP:qrs:uz", arguments: "[-bcCfnqruz] [-P pattern | -s file] off len", about: "writes a stretch of the disk",
        more: "-b  the state of the machine and not the disk\n-c  compressed\n-C  report in one line, for a program\n-f  kept by the drive when it is answered\n-n  with -z, fail if it would be slow\n-P  the byte to write, 0xcd if none\n-q  no report\n-r  register the memory\n-s  write what a file has\n-u  with -z, the room may be given back\n-z  write zeros without sending them",
        read: write, ..NONE },
    Entry { name: "writev", least: 2, most: ANY, writes: true, letters: "CfqrP:", arguments: "[-Cfqr] [-P pattern] off len [len..]", about: "writes a stretch of the disk from several pieces of memory",
        more: "-C  report in one line, for a program\n-f  kept by the drive when it is answered\n-P  the byte to write, 0xcd if none\n-q  no report\n-r  register the memory",
        read: write_pieces, ..NONE },
    Entry { name: "zone_append", other: "zap", least: 3, most: 4, letters: "p", arguments: "[-p] off len len [len..]", about: "writes at the end of what a zone has",
        more: "-p  say where it was written", read: zone_append, ..NONE },
    Entry { name: "zone_close", other: "zc", least: 2, most: 2, arguments: "off len", about: "closes zones", read: zone, ..NONE },
    Entry { name: "zone_finish", other: "zf", least: 2, most: 2, arguments: "off len", about: "says that zones are full", read: zone, ..NONE },
    Entry { name: "zone_open", other: "zo", least: 2, most: 2, arguments: "off len", about: "opens zones", read: zone, ..NONE },
    Entry { name: "zone_report", other: "zrp", least: 2, most: 2, arguments: "off zones", about: "says how zones are", read: zone_report, ..NONE },
    Entry { name: "zone_reset", other: "zrs", least: 2, most: 2, arguments: "off len", about: "empties zones", read: zone, ..NONE },
];

pub fn find(name: &str) -> Option<&'static Entry> {
    COMMANDS.iter().find(|c| c.name == name || (!c.other.is_empty() && c.other == name))
}

impl Entry {
    pub fn usage(&self) -> String {
        let space = if self.arguments.is_empty() { "" } else { " " };
        format!("{}{space}{} -- {}", self.name, self.arguments, self.about)
    }

    /// `typed` is the name as it was given.
    pub fn count(&self, typed: &str, arguments: usize) -> Result<(), Refusal> {
        if (self.least..=self.most).contains(&arguments) {
            return Ok(());
        }
        let wanted = match (self.least, self.most) {
            (least, ANY) => format!("at least {least}"),
            (least, most) if least == most => format!("{least}"),
            (least, most) => format!("between {least} and {most}"),
        };
        Err(Refusal::Plain(format!("bad argument count {arguments} to {typed}, expected {wanted} arguments")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table() {
        assert!(COMMANDS.is_sorted_by_key(|c| c.name));
        for c in COMMANDS {
            assert_eq!(find(c.name).unwrap().name, c.name);
            assert!(c.other.is_empty() || find(c.other).unwrap().name == c.name);
            assert!(c.least <= c.most && !c.about.is_empty());
        }
        assert!(find("").is_none());
        assert_eq!(find("a").unwrap().usage(), "alloc off [len] -- says how much of a stretch is in this layer");
        assert_eq!(find("map").unwrap().usage(), "map -- says which stretches of the disk are in this layer");
    }
}
