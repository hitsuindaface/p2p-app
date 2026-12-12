//! File integrity for transfers (spec §7, T8).
//!
//! A file is split into `CHUNK_SIZE` chunks: always `size / CHUNK_SIZE + 1` of them, so the
//! last one may be empty. Its id is the BLAKE3 hash of all chunk hashes laid end to end.
//! The id therefore pins the content of every chunk and their order: the receiver checks the
//! chunk list against the id, then each chunk against its entry in the list, before writing it.

use std::io::{self, Read};

/// Small enough that a relay with default limits (128 KiB per circuit) still carries a chunk.
pub const CHUNK_SIZE: usize = 64 * 1024;
pub const HASH_LEN: usize = 32;

pub type Hash = [u8; HASH_LEN];

/// How many chunks a file of `size` bytes has.
pub fn chunk_count(size: u64) -> u64 {
    size / CHUNK_SIZE as u64 + 1
}

/// The exact length chunk `index` of a `size`-byte file must have, or `None` past the end.
pub fn chunk_len(size: u64, index: u64) -> Option<usize> {
    if index >= chunk_count(size) {
        return None;
    }
    let offset = index * CHUNK_SIZE as u64;
    Some((size - offset).min(CHUNK_SIZE as u64) as usize)
}

pub fn chunk_hash(data: &[u8]) -> Hash {
    *blake3::hash(data).as_bytes()
}

/// The file's id: the hash of its chunk hashes, in order.
pub fn file_id(chunks: &[Hash]) -> Hash {
    *blake3::hash(chunks.as_flattened()).as_bytes()
}

/// Reads a whole file and returns its id, size and chunk hashes.
pub fn hash_file(mut reader: impl Read) -> io::Result<(Hash, u64, Vec<Hash>)> {
    let (mut size, mut chunks, mut buf) = (0u64, Vec::new(), Vec::with_capacity(CHUNK_SIZE));
    loop {
        buf.clear();
        let n = (&mut reader)
            .take(CHUNK_SIZE as u64)
            .read_to_end(&mut buf)?;
        chunks.push(chunk_hash(&buf));
        size += n as u64;
        if n < CHUNK_SIZE {
            break;
        }
    }
    Ok((file_id(&chunks), size, chunks))
}

/// Checks a chunk list received from the sender against the offered id and size.
/// Returns the chunk hashes, or `None` if the list does not belong to that file.
pub fn check_chunk_list(list: &[u8], size: u64, id: &Hash) -> Option<Vec<Hash>> {
    let (chunks, rest) = list.as_chunks::<HASH_LEN>();
    if !rest.is_empty() || chunks.len() as u64 != chunk_count(size) || file_id(chunks) != *id {
        return None;
    }
    Some(chunks.to_vec())
}

/// True if `data` is exactly chunk `index` of a `size`-byte file whose list says `expected`.
pub fn check_chunk(data: &[u8], size: u64, index: u64, expected: &Hash) -> bool {
    chunk_len(size, index) == Some(data.len()) && chunk_hash(data) == *expected
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn file(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 + i / 251) as u8).collect()
    }

    fn chunks_of(data: &[u8]) -> Vec<&[u8]> {
        let mut out: Vec<&[u8]> = data.chunks(CHUNK_SIZE).collect();
        if data.len().is_multiple_of(CHUNK_SIZE) {
            out.push(&[]); // the always-present last chunk
        }
        out
    }

    #[test]
    fn chunk_counts_and_lengths() {
        assert_eq!(chunk_count(0), 1);
        assert_eq!(chunk_len(0, 0), Some(0));
        assert_eq!(chunk_len(0, 1), None);
        let size = CHUNK_SIZE as u64;
        assert_eq!(chunk_count(size), 2);
        assert_eq!(chunk_len(size, 0), Some(CHUNK_SIZE));
        assert_eq!(chunk_len(size, 1), Some(0));
        let size = 2 * CHUNK_SIZE as u64 + 5;
        assert_eq!(chunk_count(size), 3);
        assert_eq!(chunk_len(size, 2), Some(5));
        assert_eq!(chunk_len(size, 3), None);
    }

    #[test]
    fn hash_file_matches_its_parts() {
        for len in [0, 1, CHUNK_SIZE - 1, CHUNK_SIZE, 3 * CHUNK_SIZE + 17] {
            let data = file(len);
            let (id, size, chunks) = hash_file(&data[..]).unwrap();
            assert_eq!(size, len as u64);
            assert_eq!(chunks.len() as u64, chunk_count(size));
            for (i, part) in chunks_of(&data).iter().enumerate() {
                assert_eq!(chunks[i], chunk_hash(part), "len {len} chunk {i}");
                assert!(check_chunk(part, size, i as u64, &chunks[i]));
            }
            assert_eq!(id, file_id(&chunks));
        }
    }

    #[test]
    fn honest_chunk_list_is_accepted() {
        let (id, size, chunks) = hash_file(&file(3 * CHUNK_SIZE)[..]).unwrap();
        assert_eq!(check_chunk_list(&chunks.concat(), size, &id), Some(chunks));
    }

    #[test]
    fn tampered_chunk_list_is_rejected() {
        // T8: the list must hash to the offered id, have the right length, in the right order.
        let (id, size, chunks) = hash_file(&file(3 * CHUNK_SIZE + 1)[..]).unwrap();
        let list = chunks.concat();

        let mut flipped = list.clone();
        flipped[40] ^= 1;
        let mut reordered = chunks.clone();
        reordered.swap(0, 1);
        let other_file = hash_file(&file(10)[..]).unwrap().2.concat();

        for (what, bad) in [
            ("flipped bit", flipped),
            ("reordered", reordered.concat()),
            ("one hash missing", list[..list.len() - HASH_LEN].to_vec()),
            ("extra hash", [&list[..], &[0; HASH_LEN]].concat()),
            ("partial hash", list[..list.len() - 1].to_vec()),
            ("another file's list", other_file),
            ("empty", vec![]),
        ] {
            assert_eq!(check_chunk_list(&bad, size, &id), None, "{what}");
        }
        // The right list with a lie about the size is refused too.
        assert_eq!(check_chunk_list(&list, size + CHUNK_SIZE as u64, &id), None);
    }

    #[test]
    fn corrupted_or_swapped_chunks_are_rejected() {
        // T8: a chunk is only written if it is exactly the chunk the list promised.
        let data = file(3 * CHUNK_SIZE + 100);
        let (_, size, chunks) = hash_file(&data[..]).unwrap();
        let parts = chunks_of(&data);

        let mut corrupted = parts[1].to_vec();
        corrupted[1000] ^= 0x80;
        assert!(!check_chunk(&corrupted, size, 1, &chunks[1]), "corrupted");
        assert!(!check_chunk(parts[2], size, 1, &chunks[1]), "swapped");
        assert!(
            !check_chunk(&parts[1][..CHUNK_SIZE - 1], size, 1, &chunks[1]),
            "truncated"
        );
        let longer = [parts[3], &[0]].concat();
        assert!(!check_chunk(&longer, size, 3, &chunks[3]), "extended");
        assert!(
            !check_chunk(parts[3], size, 4, &chunks[3]),
            "index past the end"
        );
        assert!(check_chunk(parts[1], size, 1, &chunks[1]), "the real chunk");
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]

        // Any change to any byte gives a different id.
        #[test]
        fn any_byte_change_changes_the_id(
            data in prop::collection::vec(any::<u8>(), 1..3 * CHUNK_SIZE),
            pos in any::<prop::sample::Index>(),
            mask in 1u8..=255,
        ) {
            let (id, ..) = hash_file(&data[..]).unwrap();
            let mut changed = data.clone();
            changed[pos.index(data.len())] ^= mask;
            prop_assert_ne!(id, hash_file(&changed[..]).unwrap().0);
        }
    }
}
