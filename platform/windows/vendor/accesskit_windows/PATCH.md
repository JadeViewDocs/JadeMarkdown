# Windows UIA text and checkbox integration

Vendored from AccessKit Windows 0.35.3 at
[6d0a5fe](https://github.com/AccessKit/accesskit/tree/6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8/adapters/windows).
See the upstream MIT, Apache-2.0, and Chromium BSD license files.

AccessKit supplies a checkbox's UIA role and state in the element tree, but
does not associate the checkbox with text read through UIA TextPattern.
This patch exposes text-backed checkboxes as compatible embedded objects
using the existing document text ranges. It adds native text-range queries
only; it does not alter labels, selection offsets, clipboard, focus, or
rendering. Other embedded roles are unchanged. The adapter also surfaces
standard UIA quote, heading, and list styles from the existing semantic
ancestry and uses the correct run at a text range's exclusive scroll endpoint.
For an unnamed presentation wrapper containing a readable quote Text control,
navigation exposes the Text control without a second stop for its wrapper.
A text range within the quote resolves to that Text control, not the wrapper.

The adapter exposes vertical UIA ScrollPattern and GetVisibleRanges. Jade's
Windows projection retains a bounded source-backed continuation beyond the
viewport; automatically revealing that range extends the next window without
layout for the entire document. Offscreen continuation never returns visual
highlight rectangles. When the embedding renderer supplies a stable source,
DocumentRange reads to the real document end independently of the viewport.
Measured TextPattern ranges remain available for visible geometry and
cross-compare by source offsets; runtime-visible roles and emphasis are not
injected into plain source text.

The JadeMarkdown changes are in `src/embedded_checkbox*`,
`src/filters.rs`, `src/node.rs`, `src/text.rs`, `src/text_style.rs`, and
`src/logical.rs`; the adapter and subclass publish source and geometry together.
JadeMarkdown uses this fork through a local path in the repository, and through the exact
version of `jade-markdown-accesskit-windows` in published packages. Remove the fork when upstream handles these ranges.

Regression tests (Windows, no desktop interaction):

```powershell
cargo test --manifest-path platform/windows/vendor/accesskit_windows/Cargo.toml --lib embedded_checkbox::tests
```
