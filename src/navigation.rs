//! Compact, width-specific navigation metadata. It cannot paint or hit-test.
use std::{fmt, ops::Range};

const MAGIC: &[u8; 8] = b"JMDNAV\0\x01";
const HEADER: usize = 16;
const CHECKSUM: usize = 4;
pub(crate) const MAX_ENTRY_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_BLOCKS: usize = (MAX_ENTRY_BYTES - 64) / 8;
const MAX_Y: f32 = 1_000_000_000.0;

/// A completed document's block bounds in logical layout pixels. Use it only
/// to choose where to measure; always hit-test the newly shaped layout.
#[derive(Clone, Debug, PartialEq)]
pub struct NavigationIndex {
    height: f32,
    blocks: Vec<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidNavigationIndex;

impl fmt::Display for InvalidNavigationIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid navigation index")
    }
}

impl std::error::Error for InvalidNavigationIndex {}

impl NavigationIndex {
    pub(crate) fn new(
        height: f32,
        blocks: impl ExactSizeIterator<Item = [f32; 2]>,
    ) -> Option<Self> {
        if blocks.len() > MAX_BLOCKS {
            return None;
        }
        let mut index = Self {
            height,
            blocks: Vec::with_capacity(blocks.len()),
        };
        if !(0.0..=MAX_Y).contains(&height) {
            return None;
        }
        let mut previous = [0.0; 2];
        for block in blocks {
            let [top, bottom] = block;
            if !(previous[0]..=height).contains(&top)
                || !(previous[1].max(top)..=height).contains(&bottom)
            {
                return None;
            }
            index.blocks.push(block);
            previous = block;
        }
        Some(index)
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    pub fn block_bounds(&self, block: usize) -> Option<Range<f32>> {
        let &[top, bottom] = self.blocks.get(block)?;
        Some(top..bottom)
    }

    /// First block with a bottom below y; gaps point to the following block.
    /// A position beyond the last block (including the bottom margin) has no hit.
    pub fn block_at(&self, y: f32) -> Option<usize> {
        if !y.is_finite() {
            return None;
        }
        let block = self.blocks.partition_point(|bounds| bounds[1] <= y);
        (block < self.len()).then_some(block)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HEADER + self.len() * 8 + CHECKSUM);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(self.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&self.height.to_le_bytes());
        for &[top, bottom] in &self.blocks {
            bytes.extend_from_slice(&top.to_le_bytes());
            bytes.extend_from_slice(&bottom.to_le_bytes());
        }
        let crc = crc32fast::hash(&bytes);
        bytes.extend_from_slice(&crc.to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, InvalidNavigationIndex> {
        if bytes.len() < HEADER + CHECKSUM || bytes.len() > MAX_ENTRY_BYTES || &bytes[..8] != MAGIC
        {
            return Err(InvalidNavigationIndex);
        }
        let count = word(&bytes[8..12]) as usize;
        if count > MAX_BLOCKS || bytes.len() != HEADER + count * 8 + CHECKSUM {
            return Err(InvalidNavigationIndex);
        }
        let end = bytes.len() - CHECKSUM;
        if crc32fast::hash(&bytes[..end]) != word(&bytes[end..]) {
            return Err(InvalidNavigationIndex);
        }
        let height = f32::from_bits(word(&bytes[12..16]));
        let ranges = bytes[HEADER..end].chunks_exact(8).map(|chunk| {
            [
                f32::from_bits(word(&chunk[..4])),
                f32::from_bits(word(&chunk[4..])),
            ]
        });
        Self::new(height, ranges).ok_or(InvalidNavigationIndex)
    }
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("fixed four-byte word"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_round_trip_and_search_gaps() {
        let index = NavigationIndex::new(101., [[10., 30.], [52., 95.]].into_iter()).unwrap();
        let bytes = index.encode();
        assert_eq!(bytes.len(), 36);
        assert_eq!(NavigationIndex::decode(&bytes), Ok(index.clone()));
        assert_eq!(index.block_at(10.), Some(0));
        assert_eq!(index.block_at(30.), Some(1));
        assert_eq!(index.block_bounds(1), Some(52. ..95.));
        assert_eq!(index.block_at(100.), None);
        assert_eq!(index.block_at(f32::NAN), None);
    }

    #[test]
    fn decoder_rejects_bad_length_version_checksum_and_coordinates() {
        let good = NavigationIndex::new(101., [[10., 30.], [52., 95.]].into_iter())
            .unwrap()
            .encode();
        for length in 0..good.len() {
            assert!(NavigationIndex::decode(&good[..length]).is_err());
        }
        for (offset, word) in [(7, [30, 0, 0, 0]), (8, u32::MAX.to_le_bytes())] {
            let mut bad = good.clone();
            bad[offset..offset + 4].copy_from_slice(&word);
            assert!(NavigationIndex::decode(&bad).is_err());
        }
        let mut bad = good.clone();
        bad[16] ^= 1;
        assert!(NavigationIndex::decode(&bad).is_err());
        for (field, value) in [(16, f32::NAN), (24, 1.0), (28, 20.0), (28, f32::INFINITY)] {
            let mut bad = good.clone();
            let end = bad.len() - 4;
            bad[field..field + 4].copy_from_slice(&value.to_le_bytes());
            let crc = crc32fast::hash(&bad[..end]);
            bad[end..].copy_from_slice(&crc.to_le_bytes());
            assert!(NavigationIndex::decode(&bad).is_err());
        }
    }
}
