//! A zip archive streamed while it is sent: stored (uncompressed) entries,
//! each file read from disk only when its turn comes, so exporting a whole
//! account holds one small buffer, not the account. Every size is known in
//! advance, so the response has an exact Content-Length; CRC-32s are
//! computed on the way and written in data descriptors and the central
//! directory, which is what unzip tools read.
use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;

pub enum Source {
    Bytes(Vec<u8>),
    File(PathBuf),
}

pub struct Entry {
    pub name: String,
    pub size: u64,
    /// Seconds since the Unix epoch (stored as DOS local time, UTC).
    pub modified: u64,
    pub source: Source,
}

const LOCAL: u64 = 30;
const DESCRIPTOR: u64 = 16;
const CENTRAL: u64 = 46;
const END: u64 = 22;
/// Data descriptor follows the data (bit 3); names are UTF-8 (bit 11).
const FLAGS: u16 = 0x0808;

/// Exact size of the archive these entries make.
pub fn archive_len(entries: &[Entry]) -> u64 {
    entries
        .iter()
        .map(|e| LOCAL + e.name.len() as u64 + e.size + DESCRIPTOR + CENTRAL + e.name.len() as u64)
        .sum::<u64>()
        + END
}

pub fn check(entries: &[Entry]) -> io::Result<()> {
    let total = archive_len(entries);
    if entries.len() > u16::MAX as usize || total > u32::MAX as u64 {
        return Err(io::Error::other("export too large for a zip archive"));
    }
    if entries.iter().any(|e| e.name.len() > u16::MAX as usize) {
        return Err(io::Error::other("document name too long for a zip archive"));
    }
    Ok(())
}

/// DOS date and time for `seconds` since 1970 (UTC), clamped to 1980-2107.
fn dos_time(seconds: u64) -> (u16, u16) {
    let days = (seconds / 86400) as i64;
    let secs = seconds % 86400;
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    if year < 1980 {
        return (0, (1 << 5) | 1);
    }
    let year = year.min(2107);
    let time = ((secs / 3600) << 11 | (secs % 3600 / 60) << 5 | ((secs % 60) / 2)) as u16;
    let date = (((year - 1980) << 9) | (month << 5) | day) as u16;
    (time, date)
}

struct Done {
    crc: u32,
    offset: u32,
}

pub struct ZipStream {
    entries: Vec<Entry>,
    index: usize,
    done: Vec<Done>,
    /// Header or trailer bytes waiting to be read.
    pending: Vec<u8>,
    pending_at: usize,
    file: Option<Box<dyn Read + Send>>,
    remaining: u64,
    crc: crc32fast::Hasher,
    offset: u64,
    finished: bool,
}

impl ZipStream {
    pub fn new(entries: Vec<Entry>) -> io::Result<Self> {
        check(&entries)?;
        let mut zip = Self {
            entries,
            index: 0,
            done: Vec::new(),
            pending: Vec::new(),
            pending_at: 0,
            file: None,
            remaining: 0,
            crc: crc32fast::Hasher::new(),
            offset: 0,
            finished: false,
        };
        zip.start_entry()?;
        Ok(zip)
    }

    fn queue(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        self.offset += bytes.len() as u64;
    }

    /// Queue the next local header and open its data, or the trailer.
    fn start_entry(&mut self) -> io::Result<()> {
        self.pending.clear();
        self.pending_at = 0;
        let Some(entry) = self.entries.get(self.index) else {
            return self.finish();
        };
        let (time, date) = dos_time(entry.modified);
        let offset = self.offset as u32;
        let size = entry.size as u32;
        let name = entry.name.clone().into_bytes();
        let file: Box<dyn Read + Send> = match &entry.source {
            Source::Bytes(bytes) => Box::new(io::Cursor::new(bytes.clone())),
            Source::File(path) => Box::new(File::open(path)?),
        };
        let remaining = entry.size;
        let mut h = Vec::with_capacity(LOCAL as usize + name.len());
        h.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        h.extend_from_slice(&20u16.to_le_bytes());
        h.extend_from_slice(&FLAGS.to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes()); // stored
        h.extend_from_slice(&time.to_le_bytes());
        h.extend_from_slice(&date.to_le_bytes());
        h.extend_from_slice(&0u32.to_le_bytes()); // CRC: in the descriptor
        h.extend_from_slice(&size.to_le_bytes());
        h.extend_from_slice(&size.to_le_bytes());
        h.extend_from_slice(&(name.len() as u16).to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(&name);
        self.queue(&h);
        self.done.push(Done { crc: 0, offset });
        self.remaining = remaining;
        self.crc = crc32fast::Hasher::new();
        self.file = Some(file);
        Ok(())
    }

    fn end_entry(&mut self) {
        let crc = std::mem::replace(&mut self.crc, crc32fast::Hasher::new()).finalize();
        self.done[self.index].crc = crc;
        let size = self.entries[self.index].size as u32;
        let mut d = Vec::with_capacity(DESCRIPTOR as usize);
        d.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
        d.extend_from_slice(&crc.to_le_bytes());
        d.extend_from_slice(&size.to_le_bytes());
        d.extend_from_slice(&size.to_le_bytes());
        self.pending.clear();
        self.pending_at = 0;
        self.queue(&d);
        self.file = None;
        self.index += 1;
    }

    fn finish(&mut self) -> io::Result<()> {
        let start = self.offset as u32;
        let mut c = Vec::new();
        for (entry, done) in self.entries.iter().zip(&self.done) {
            let (time, date) = dos_time(entry.modified);
            let size = entry.size as u32;
            c.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            c.extend_from_slice(&20u16.to_le_bytes()); // made by (MS-DOS / FAT)
            c.extend_from_slice(&20u16.to_le_bytes());
            c.extend_from_slice(&FLAGS.to_le_bytes());
            c.extend_from_slice(&0u16.to_le_bytes());
            c.extend_from_slice(&time.to_le_bytes());
            c.extend_from_slice(&date.to_le_bytes());
            c.extend_from_slice(&done.crc.to_le_bytes());
            c.extend_from_slice(&size.to_le_bytes());
            c.extend_from_slice(&size.to_le_bytes());
            c.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            c.extend_from_slice(&[0; 12]); // extra, comment, disk, attributes
            c.extend_from_slice(&done.offset.to_le_bytes());
            c.extend_from_slice(entry.name.as_bytes());
        }
        let size = c.len() as u32;
        let count = self.entries.len() as u16;
        c.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        c.extend_from_slice(&[0; 4]);
        c.extend_from_slice(&count.to_le_bytes());
        c.extend_from_slice(&count.to_le_bytes());
        c.extend_from_slice(&size.to_le_bytes());
        c.extend_from_slice(&start.to_le_bytes());
        c.extend_from_slice(&0u16.to_le_bytes());
        self.queue(&c);
        self.finished = true;
        Ok(())
    }
}

impl Read for ZipStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pending_at < self.pending.len() {
                let n = out.len().min(self.pending.len() - self.pending_at);
                out[..n].copy_from_slice(&self.pending[self.pending_at..self.pending_at + n]);
                self.pending_at += n;
                return Ok(n);
            }
            if let Some(file) = self.file.as_mut() {
                if self.remaining > 0 {
                    let want = out.len().min(self.remaining as usize);
                    let n = file.read(&mut out[..want])?;
                    if n == 0 {
                        // The document changed size under us: end the
                        // response early rather than send a wrong archive.
                        return Err(io::Error::other("document shorter than recorded"));
                    }
                    self.crc.update(&out[..n]);
                    self.remaining -= n as u64;
                    self.offset += n as u64;
                    return Ok(n);
                }
                self.end_entry();
                continue;
            }
            if self.finished {
                return Ok(0);
            }
            self.start_entry()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_is_exactly_the_announced_length_and_readable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blob");
        std::fs::write(&path, b"hello from a file").unwrap();
        let entries = vec![
            Entry {
                name: "manifest.json".into(),
                size: 2,
                modified: 1_764_000_000,
                source: Source::Bytes(b"{}".to_vec()),
            },
            Entry {
                name: "documents/notes/größe.txt".into(),
                size: 17,
                modified: 0,
                source: Source::File(path),
            },
        ];
        let expected = archive_len(&entries);
        let mut out = Vec::new();
        ZipStream::new(entries)
            .unwrap()
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out.len() as u64, expected);
        // End of central directory: 2 entries, directory where it says.
        let end = &out[out.len() - 22..];
        assert_eq!(&end[..4], &0x0605_4b50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([end[10], end[11]]), 2);
        let cd = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
        assert_eq!(&out[cd..cd + 4], &0x0201_4b50u32.to_le_bytes());
        // The second entry's CRC matches its bytes.
        let crc = crc32fast::hash(b"hello from a file");
        assert!(out.windows(4).any(|w| w == crc.to_le_bytes()));
        assert!(out
            .windows("documents/notes/größe.txt".len())
            .any(|w| w == "documents/notes/größe.txt".as_bytes()));
    }

    #[test]
    fn dos_dates() {
        // 2026-11-26 03:46:24 UTC
        let (time, date) = dos_time(1_795_664_784);
        assert_eq!(date >> 9, 2026 - 1980);
        assert_eq!((date >> 5) & 15, 11);
        assert_eq!(date & 31, 26);
        assert_eq!(time >> 11, 3);
        assert_eq!((time >> 5) & 63, 46);
        assert_eq!(dos_time(0), (0, 33), "before 1980 clamps to 1980-01-01");
    }

    #[test]
    fn a_shrunken_file_ends_the_stream_with_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blob");
        std::fs::write(&path, b"short").unwrap();
        let mut zip = ZipStream::new(vec![Entry {
            name: "x".into(),
            size: 50,
            modified: 0,
            source: Source::File(path),
        }])
        .unwrap();
        let mut out = Vec::new();
        assert!(zip.read_to_end(&mut out).is_err());
    }
}
