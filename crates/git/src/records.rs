//! Git separates names with zero bytes so a file name can contain a tab, a newline or even what looks like a change.
//! Local history reads the changes without needing a repository or touching any of those files.

/// Each entry of a listing made with `-z` ends with a zero byte.
pub(crate) fn entries(listing: &[u8]) -> impl Iterator<Item = &[u8]> {
    listing.split(|byte| *byte == 0).filter(|entry| !entry.is_empty())
}

pub(crate) struct Change<'a> {
    pub at: &'a str,
    pub time: u64,
    pub name: &'a [u8],
    old_mode: &'a str,
    mode: &'a str,
    before: &'a str,
    after: &'a str,
    status: &'a str,
}

impl Change<'_> {
    /// A change of permissions alone is no version. A change between a file and a link counts even with the same bytes.
    pub fn is_version(&self, text: Option<&str>) -> bool {
        (self.before != self.after || self.status == "T")
            && Some(self.after) != text
            && (text.is_none() || self.mode != "120000")
    }

    pub fn is_deleted_file(&self) -> bool {
        self.status == "D" && self.old_mode != "120000"
    }
}

/// Each recording starts with `/<hash> <seconds>`. The first change after it can start on the next line.
/// Stop at an incomplete record. A partial rename must never count as a deletion.
pub(crate) fn changes(listing: &[u8]) -> impl Iterator<Item = Change<'_>> {
    let mut fields = entries(listing);
    let mut recording = None;
    std::iter::from_fn(move || {
        loop {
            let raw = str::from_utf8(fields.next()?).ok()?;
            if let Some(header) = raw.strip_prefix('/') {
                let (at, seconds) = header.split_once(' ')?;
                recording = Some((at, seconds.parse().ok()?));
                continue;
            }
            let (at, time) = recording?;
            let mut parts = raw.trim_start().strip_prefix(':')?.split_ascii_whitespace();
            let old_mode = parts.next()?;
            let mode = parts.next()?;
            let before = parts.next()?;
            let after = parts.next()?;
            let status = parts.next()?;
            let name = fields.next()?;
            // Keep the old name of a rename. Its destination is a second name, never the start of a change.
            if status.starts_with('R') {
                fields.next()?;
            }
            return Some(Change { at, time, name, old_mode, mode, before, after, status });
        }
    })
}
