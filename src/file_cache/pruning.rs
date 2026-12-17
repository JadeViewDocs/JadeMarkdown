//! Retain the newest successful stable-width writes, within strict disk bounds.
use super::{storage, CacheTicket, MAX_ENTRIES};
use std::{collections::HashMap, fs, io, path::PathBuf, time::SystemTime};

struct Entry {
    path: PathBuf,
    content: [u8; 16],
    modified: SystemTime,
    bytes: u64,
}

/// Called with the single directory writer lock. Reserve capacity for the new
/// entry before publishing, leaving its existing snapshot untouched on failure.
pub(super) fn run(
    ticket: &CacheTicket,
    pending: Option<(&str, [u8; 16], u64)>,
) -> io::Result<bool> {
    let policy = ticket.policy;
    let now = SystemTime::now();
    let mut newest: Vec<Entry> = Vec::new();
    let Some(directory) = ticket
        .admit_io(|| fs::read_dir(&ticket.directory))
        .transpose()?
    else {
        return Ok(false);
    };
    for item in directory {
        if !ticket.is_current() {
            return Ok(false);
        }
        let entry = item?;
        let Some(kind) = ticket.admit_io(|| entry.file_type()).transpose()? else {
            return Ok(false);
        };
        if !kind.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if pending.is_some_and(|(replaced, _, _)| replaced == name) {
            continue;
        }
        if storage::is_temporary(name) {
            if !storage::remove(ticket, &entry.path())? {
                return Ok(false);
            }
            continue;
        }
        let Some(content) = storage::managed_content(name) else {
            continue;
        };
        let Some(meta) = ticket.admit_io(|| entry.metadata()).transpose()? else {
            return Ok(false);
        };
        let modified = meta.modified()?;
        if !policy.can_store(meta.len().try_into().unwrap_or(usize::MAX))
            || storage::expired(modified, policy.max_age, now)
        {
            if !storage::remove(ticket, &entry.path())? {
                return Ok(false);
            }
            continue;
        }
        newest.push(Entry {
            path: entry.path(),
            content,
            modified,
            bytes: meta.len(),
        });
        if newest.len() > MAX_ENTRIES {
            let oldest = newest
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.modified)
                .unwrap()
                .0;
            if !storage::remove(ticket, &newest.swap_remove(oldest).path)? {
                return Ok(false);
            }
        }
    }
    newest.sort_unstable_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut per_content = HashMap::new();
    let mut bytes = 0;
    let mut files = 0;
    if let Some((_, content, occupied)) = pending {
        per_content.insert(content, 1);
        bytes = occupied;
        files = 1;
    }
    for entry in newest {
        let widths = per_content.entry(entry.content).or_insert(0);
        if files < policy.max_entries
            && *widths < policy.widths_per_content
            && bytes + entry.bytes <= policy.max_bytes
        {
            files += 1;
            *widths += 1;
            bytes += entry.bytes;
        } else if !storage::remove(ticket, &entry.path)? {
            return Ok(false);
        }
    }
    Ok(true)
}
