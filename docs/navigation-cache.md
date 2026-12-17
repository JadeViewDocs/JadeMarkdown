# Optional persistent navigation hints

JadeMarkdown does not automatically read or write a cache. A host can export
only the top and bottom of each block (8 bytes per block), the final document
height and format metadata from a completed layout. No source text, source
path, glyphs, images, selection, search terms or reading history are stored.

The optional file adapter is passive. Give it an absolute, dedicated directory
and select a mode. If you do nothing, the mode is Disabled. ReadOnly will not
create a directory or touch entries. The caller chooses where to do file I/O.

~~~rust
use jade_markdown::file_cache::{CacheConfig, CacheKey, CacheMode, FileCache};

let cache = FileCache::default();
cache.configure(CacheConfig {
    directory: Some(dedicated_absolute_directory),
    mode: CacheMode::ReadWrite,
    ..CacheConfig::default()
})?;

// Compute these on the host's worker. Take the content fingerprint from the
// exact immutable bytes you parsed, not the path, size or modification time.
let key = CacheKey::new(content_md5, environment_fingerprint, logical_width);
if let (Some(ticket), Some(key)) = (cache.ticket(), key) {
    // A hit is only a lookup hint. Measure the indicated visible range using
    // the normal renderer before painting, selection, or hit testing.
    let hint = ticket.read(key).ok().flatten().filter(|_| ticket.is_current());
    let block = hint.as_ref().and_then(|index| index.block_at(y));
    // Export numeric bounds on the render thread; only this Send payload
    // (and the ticket/key) needs to go to the host's disk worker.
    if let Some(index) = finished_layout.navigation_index() {
        let _ = ticket.write(key, &index);
    }
}
~~~

The environment fingerprint must identify the renderer/layout revision,
parsing and typography settings, font files and fallback environment, and
device scale. The exact logical width is included separately. If the host
cannot identify its font or external resource environment, it should skip
persistence. The Reader requires an explicit font environment version. Change
it if the font set, font versions or system fallback configuration change.
The format uses a checksum to detect accidental damage; MD5 fingerprints are
not for authentication, integrity verification of the source, or security.

### Windows example

~~~powershell
cargo run --release --example reader -- --navigation-cache C:\Temp\JadeMarkdownNavigation --navigation-font-key my-stable-font-environment-v1 --at-y 125000 D:\Docs\large.md
~~~

Use --navigation-cache-read-only instead to allow reads without any writes.
--at-y takes a logical layout coordinate known to the caller, not a source
line number; the Reader does not persist positions automatically. Without a
suitable hit, the existing resumable layout continues until it measures the
target. A hit only accelerates this positioned reopen; it does not replace
parsing, accelerate a normal first screen, or avoid the full background index.
Very large target ranges fall back to the normal pass. Documents with
externally resolved image blocks are conservatively excluded, even if the
image is missing today.

### Linux X11 example

~~~sh
cargo run --release --locked --example reader -- --navigation-cache /absolute/path/to/jade-nav --navigation-font-key my-stable-font-environment-v1 --at-y 125000 large.md
~~~

The Linux reader accepts the same path, font key, read-only and positioned
open flags. It keys Linux entries separately and keeps source bytes only
until the background hash is known. The visible range is measured before
accepting a hit and the full index still grows in the background. Other
requirements and cache limits are the same.

### Retention and failure behavior

- Limits default to 32 MiB, 64 entries, 1 MiB per file, 14 days, and the two
  newest stable-width entries per content fingerprint, including settings
  variants. Policy can lower these limits. "Recent" means last successful
  write, not last access. Reads do not refresh entry timestamps.
- The adapter verifies the embedded identity, lengths, version, checksum and
  finite, nondecreasing bounds before returning a hint. A miss, malformed
  entry, stale reply, unavailable MD5, or occupied file leaves rendering
  usable. The API surfaces ordinary I/O errors for diagnostics.
- Writers coordinate by a nonblocking directory lock. Files are published by
  same-directory rename; a failed Windows replacement does not delete the
  previous snapshot. Cleanup is nonrecursive and limited to the adapter's own
  names; the old directory is not migrated or removed on a path change.
- A cache ticket becomes stale whenever mode, directory or policy changes.
  Background callers should also compare their current document/layout
  generation before using a result. The example's bounded mailbox retains
  only the latest work and does not wait for disk or MD5 before showing the
  normal first screen. Every interaction uses the geometry actually drawn.
