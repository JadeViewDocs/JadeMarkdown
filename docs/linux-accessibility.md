# Linux reader accessibility (AT-SPI)

This optional Linux bridge uses AccessKit's native AT-SPI transport over the desktop accessibility bus. It does not start a screen reader or speak on its own.

**Priority desktop: Ubuntu GNOME with Orca.** Under GNOME/Xorg the reader uses X11. Under a GNOME Wayland login it uses XWayland and still requires an X11 display. Neither the renderer nor this AT-SPI bridge adds a native Wayland window backend. No particular Ubuntu release was installed or runtime-qualified by this source change.

```sh
cargo run --features linux-accessibility --example reader -- --accessibility README.md
```

Without the Cargo feature, the reader has no AT-SPI adapter. With the feature, the initial AT-SPI document is discoverable but contains no Markdown body, text runs, source layout or off-screen tree. An assistive client can activate the discoverable “Markdown document” entry to enable this particular reader window. Pass the shown `--accessibility` flag to opt in locally and allow read-only clients to browse once AccessKit activates on the desktop bus. This flag alone does not turn the desktop accessibility bus on.

The enabled bridge exposes a bounded window of source-based paragraph, heading, link, image-alt, list, task and table semantics. Code language titles and the real Copy controls are distinct from the text of the block. A Copy action shares the reader's X11 clipboard owner and original-code extraction; link actions use the same HTTP/HTTPS policy as a click. The bridge does not provide a task toggle action for a static Markdown item. The bounded document exposes logical AT-SPI Text from shared display spans, with Unicode grapheme boundaries and separators between blocks/cells. Per-item roles and names are still separate accessible objects. No estimated character coordinates are published.

When the bridge is active, Alt+Up/Down requests the previous/next source item; adding Shift moves by heading. These reader shortcuts, and a reveal/focus request on an exposed keyboard-accessible document item, use the existing source anchor and incremental layout. The adapter commits requested semantic focus only after the target is in a presented frame. Ordinary pointer movement and scroll do not seize that focus. Only changed nodes are submitted against the last tree accepted by the platform adapter.

## Limits

- Stock AccessKit Unix 0.24.1 consults desktop-wide bus status. It does not expose a callback for this window's first read-only AT-SPI query or for the last client disconnecting. In discovery mode this is never treated as source demand. With the explicit command-line opt-in, other desktop accessibility users can cause the requested bounded source tree to be published too.
- AccessKit's stock transport serves already-published nodes. Native whole-document Say All across virtual viewport boundaries, per-character screen positions, remote text selection and OS-specific reading events are not supplied by this version. Ordinary reading/navigation shortcuts still use the shared source. The logical text per node is bounded; exceptionally long table cells aren't exposed as one unbounded Text request.
- Requires the usual X11/XWayland display, a working session/accessibility D-Bus and a screen reader or AT-SPI client installed in the desktop session. Linux compilation and Orca behavior are separate checks; this patch does not claim either was run. No dependency source was copied into this repository. [AccessKit](https://github.com/AccessKit/accesskit) (Apache-2.0/MIT) is opt-in only.
