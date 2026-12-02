//! Pure-Rust parsers, analyzers, catalogs, and refactoring transforms shared by
//! the `openidea.dart` and `openidea.flutter` plugins.

pub mod cli;
pub mod dart_syntax;
pub mod flutter_catalog;
pub mod flutter_widgets;
pub mod pubspec;
pub mod test_json;

/// 0-based line and UTF-16 code-unit column position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPos {
    pub line: u32,
    pub character: u32,
}

impl TextPos {
    pub const fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }
}

/// 0-based UTF-16 text span.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextSpan {
    pub start: TextPos,
    pub end: TextPos,
}

impl TextSpan {
    pub const fn new(start: TextPos, end: TextPos) -> Self {
        Self { start, end }
    }
}

/// Precomputed line start byte offsets for fast byte-offset <-> UTF-16 `TextPos` mapping.
#[derive(Clone, Debug)]
pub struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut line_starts = vec![0];
        for (idx, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self { line_starts }
    }

    pub fn line_count(&self) -> u32 {
        self.line_starts.len() as u32
    }

    pub fn line_start(&self, line: u32) -> Option<usize> {
        self.line_starts.get(line as usize).copied()
    }

    /// Converts a byte offset into a 0-based `(line, utf16_col)` position.
    pub fn pos_at(&self, text: &str, byte_offset: usize) -> TextPos {
        let clamped = byte_offset.min(text.len());
        let line_idx = match self.line_starts.binary_search(&clamped) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let line_start = self.line_starts[line_idx];
        let slice = &text[line_start..clamped];
        let utf16_col: usize = slice.chars().map(char::len_utf16).sum();
        TextPos::new(line_idx as u32, utf16_col as u32)
    }

    /// Converts a 0-based `(line, utf16_col)` position to a byte offset.
    pub fn offset_at(&self, text: &str, pos: TextPos) -> usize {
        let line_idx = (pos.line as usize).min(self.line_starts.len().saturating_sub(1));
        let start = self.line_starts[line_idx];
        let end = self
            .line_starts
            .get(line_idx + 1)
            .map(|&n| n.saturating_sub(1))
            .unwrap_or(text.len());
        let line_text = text[start..end].strip_suffix('\r').unwrap_or(&text[start..end]);
        let mut utf16 = 0u32;
        for (rel_byte, ch) in line_text.char_indices() {
            if utf16 >= pos.character {
                return start + rel_byte;
            }
            utf16 += ch.len_utf16() as u32;
        }
        start + line_text.len()
    }

    pub fn span(&self, text: &str, byte_start: usize, byte_end: usize) -> TextSpan {
        TextSpan::new(self.pos_at(text, byte_start), self.pos_at(text, byte_end))
    }
}

/// Counts UTF-16 code units in `s`.
pub fn utf16_len(s: &str) -> u32 {
    s.chars().map(char::len_utf16).sum::<usize>() as u32
}

/// Byte offset of `utf16_col` within a single line (without trailing newline).
pub fn utf16_col_to_byte(line: &str, utf16_col: u32) -> usize {
    let mut seen = 0u32;
    for (idx, ch) in line.char_indices() {
        if seen >= utf16_col {
            return idx;
        }
        seen += ch.len_utf16() as u32;
    }
    line.len()
}

const MAX_CACHED_DOCS: usize = 4;

fn text_fingerprint(text: &str) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut hash = FNV_OFFSET;
    for b in len.to_le_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    let mix = |hash: &mut u64, slice: &[u8]| {
        for &b in slice {
            *hash ^= u64::from(b);
            *hash = hash.wrapping_mul(FNV_PRIME);
        }
    };
    if len <= 256 {
        mix(&mut hash, bytes);
    } else {
        mix(&mut hash, &bytes[..128]);
        let mid = len / 2;
        mix(&mut hash, &bytes[mid - 32..mid + 32]);
        mix(&mut hash, &bytes[len - 64..]);
    }
    hash
}

#[derive(Clone, Debug)]
struct DocCacheEntry<T> {
    path: String,
    version: u64,
    text_len: usize,
    text_fingerprint: u64,
    value: T,
}

/// Bounded MRU cache keyed by `(path, version, text_len, text_fingerprint)`.
#[derive(Clone, Debug)]
pub struct DocCache<T> {
    entries: Vec<DocCacheEntry<T>>,
    hits: u64,
    misses: u64,
}

impl<T> Default for DocCache<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            hits: 0,
            misses: 0,
        }
    }
}

impl<T> DocCache<T> {
    /// Returns the cached entry for `(path, version, text)` or inserts/resets a fresh `T::default()`.
    pub fn get_or_insert(&mut self, path: &str, version: u64, text: &str) -> &mut T
    where
        T: Default,
    {
        let text_len = text.len();
        let fp = text_fingerprint(text);
        if let Some(idx) = self.entries.iter().position(|e| e.path == path) {
            let matches = self.entries[idx].version == version
                && self.entries[idx].text_len == text_len
                && self.entries[idx].text_fingerprint == fp;
            if idx > 0 {
                let entry = self.entries.remove(idx);
                self.entries.insert(0, entry);
            }
            if matches {
                self.hits += 1;
            } else {
                self.misses += 1;
                let head = &mut self.entries[0];
                head.version = version;
                head.text_len = text_len;
                head.text_fingerprint = fp;
                head.value = T::default();
            }
            return &mut self.entries[0].value;
        }

        self.misses += 1;
        if self.entries.len() >= MAX_CACHED_DOCS {
            self.entries.pop();
        }
        self.entries.insert(
            0,
            DocCacheEntry {
                path: path.to_owned(),
                version,
                text_len,
                text_fingerprint: fp,
                value: T::default(),
            },
        );
        &mut self.entries[0].value
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_cache_hits_invalidates_and_evicts_lru() {
        let mut cache: DocCache<Option<u32>> = DocCache::default();
        assert!(cache.is_empty());

        *cache.get_or_insert("/a.dart", 1, "void a() {}") = Some(10);
        assert_eq!(*cache.get_or_insert("/a.dart", 1, "void a() {}"), Some(10));
        assert_eq!(cache.stats(), (1, 1));
        assert_eq!(cache.len(), 1);

        // New version replaces in place without growing len
        assert_eq!(*cache.get_or_insert("/a.dart", 2, "void a() {}"), None);
        *cache.get_or_insert("/a.dart", 2, "void a() {}") = Some(20);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.stats(), (2, 2));

        // Same (path, version) with different text misses and resets cleanly
        assert_eq!(*cache.get_or_insert("/a.dart", 2, "void b() {}"), None);
        assert_eq!(cache.stats(), (2, 3));

        // Insert 4 more distinct paths -> LRU (/a.dart) gets evicted
        for p in ["/b.dart", "/c.dart", "/d.dart", "/e.dart"] {
            *cache.get_or_insert(p, 1, "x") = Some(1);
        }
        assert_eq!(cache.len(), MAX_CACHED_DOCS);

        // Re-accessing /a.dart is now a miss
        let before = cache.stats();
        let _ = cache.get_or_insert("/a.dart", 2, "void b() {}");
        assert_eq!(cache.stats(), (before.0, before.1 + 1));
    }
}
