use std::borrow::Cow;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};

use anyhow::{Context, Result};
use flate2::read::MultiGzDecoder;

const BUFFER: usize = 256 * 1024;
/// A line is cut here, so a file with no line breaks can't fill the memory.
pub const MAX_LINE: usize = 16 * 1024 * 1024;

pub type Input = BufReader<Box<dyn Read + Send>>;

/// Opens a file, or stdin for "-". Gzip is told by its first two bytes, in both.
pub fn open(path: &str) -> Result<Input> {
    let raw: Box<dyn Read + Send> = if path == "-" {
        Box::new(io::stdin())
    } else {
        Box::new(File::open(path).with_context(|| format!("cannot open {path}"))?)
    };
    decoded(raw).with_context(|| format!("cannot read {path}"))
}

fn decoded(mut raw: Box<dyn Read + Send>) -> io::Result<Input> {
    // A pipe may hand over one byte at a time.
    let mut magic = Vec::with_capacity(2);
    raw.by_ref().take(2).read_to_end(&mut magic)?;
    let gzip = magic == [0x1f, 0x8b];
    let whole = io::Cursor::new(magic).chain(raw);
    Ok(BufReader::with_capacity(
        BUFFER,
        if gzip {
            Box::new(MultiGzDecoder::new(whole))
        } else {
            Box::new(whole)
        },
    ))
}

pub enum Event<'a> {
    /// A line (lossy UTF-8) and its number, from 1. Empty lines are skipped but counted.
    Line(u64, &'a str),
    /// Every line that has arrived is done, and the next read may wait: the moment to flush.
    Idle,
}

/// Calls `f` for everything that happens on the way through the input. Returning false stops early.
pub fn for_each_event<R: Read>(
    reader: &mut BufReader<R>,
    mut f: impl FnMut(Event) -> bool,
) -> io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut line_no = 0u64;
    loop {
        if memchr::memchr(b'\n', reader.buffer()).is_none() && !f(Event::Idle) {
            return Ok(());
        }
        buf.clear();
        if !read_line(reader, &mut buf)? {
            return Ok(());
        }
        line_no += 1;
        let text = String::from_utf8_lossy(&buf);
        let text = text.trim_end_matches(['\n', '\r']);
        if !text.is_empty() && !f(Event::Line(line_no, text)) {
            return Ok(());
        }
    }
}

/// Calls `f` for every line. Returning false from `f` stops early.
pub fn for_each_line<R: Read>(
    reader: &mut BufReader<R>,
    mut f: impl FnMut(u64, &str) -> bool,
) -> io::Result<()> {
    for_each_event(reader, |e| match e {
        Event::Line(n, line) => f(n, line),
        Event::Idle => true,
    })
}

/// Reads up to and including the next line break, keeping at most MAX_LINE bytes of it.
fn read_line(reader: &mut impl BufRead, buf: &mut Vec<u8>) -> io::Result<bool> {
    let mut any = false;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(c) => c,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(any);
        }
        any = true;
        let end = memchr::memchr(b'\n', chunk);
        let used = end.map_or(chunk.len(), |i| i + 1);
        let keep = used.min(MAX_LINE.saturating_sub(buf.len()));
        buf.extend_from_slice(&chunk[..keep]);
        reader.consume(used);
        if end.is_some() {
            return Ok(true);
        }
    }
}

/// The line as it is safe to show on a terminal. Logs hold what strangers send, and an escape
/// sequence in a user agent could otherwise move the cursor or rename the window.
pub fn for_terminal(line: &str) -> Cow<'_, str> {
    if !line.contains(|c: char| c.is_control() && c != '\t') {
        return Cow::Borrowed(line);
    }
    let plain = without_colours(line);
    Cow::Owned(
        plain
            .chars()
            .map(|c| {
                if c.is_control() && c != '\t' {
                    '\u{fffd}'
                } else {
                    c
                }
            })
            .collect(),
    )
}

/// Drops colour codes like ESC[31m, which many programs write around the level.
pub fn without_colours(line: &str) -> Cow<'_, str> {
    if !line.contains("\x1b[") {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find("\x1b[") {
        out.push_str(&rest[..at]);
        let code = &rest[at + 2..];
        let end = code.find(|c: char| !(c.is_ascii_digit() || c == ';'));
        match end {
            Some(i) if code[i..].starts_with('m') => rest = &code[i + 1..],
            _ => {
                // Not a colour: leave it for the caller to see.
                out.push_str("\x1b[");
                rest = code;
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(data: &[u8], chunk: usize) -> Vec<(u64, String)> {
        let mut out = Vec::new();
        let mut r = BufReader::with_capacity(chunk, data);
        for_each_line(&mut r, |n, l| {
            out.push((n, l.to_string()));
            true
        })
        .unwrap();
        out
    }

    #[test]
    fn lines_are_whole_whatever_the_buffer() {
        for chunk in [1, 3, 7, 64] {
            assert_eq!(
                lines(b"one\r\n\ntwo\nlast", chunk),
                [(1, "one".into()), (3, "two".into()), (4, "last".into())]
            );
        }
    }

    #[test]
    fn a_line_without_end_is_cut() {
        let mut data = vec![b'x'; MAX_LINE + 5000];
        data.extend_from_slice(b"\nnext\n");
        let got = lines(&data, BUFFER);
        assert_eq!((got[0].1.len(), got[1].1.as_str()), (MAX_LINE, "next"));
    }

    #[test]
    fn says_when_it_is_about_to_wait() {
        let mut seen = String::new();
        let mut r = BufReader::with_capacity(8, &b"a\nb\nc\nd\ne\nf\n"[..]);
        for_each_event(&mut r, |e| {
            match e {
                Event::Line(_, l) => seen.push_str(l),
                Event::Idle => seen.push('.'),
            }
            true
        })
        .unwrap();
        assert_eq!(seen, ".abcd.ef.");
    }

    #[test]
    fn terminal_output_has_no_control_characters() {
        assert_eq!(for_terminal("a\tb"), "a\tb");
        assert_eq!(for_terminal("\x1b[1;31mERROR\x1b[0m down"), "ERROR down");
        assert_eq!(
            for_terminal("agent \x1b]0;owned\x07 \x1b[2J"),
            "agent \u{fffd}]0;owned\u{fffd} \u{fffd}[2J"
        );
    }
}
