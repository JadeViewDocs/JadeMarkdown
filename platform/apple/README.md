# JadeMarkdown native Apple host

The reusable package lives in `platform/apple/`. Run and read the small
AppKit/UIKit integration examples in [`examples/apple/`](../../examples/apple).
The Rust dependency path `../../..` in `native/Cargo.toml` still resolves to
the repository root.

`JadeReaderView` is an AppKit view on macOS and a UIKit view on iOS/iPadOS.
Both render the original JadeMarkdown document and layout through the Rust library
in `native/`. The example owns native presentation and clipboard integration;
it does not parse Markdown, replace the renderer, use a WebView, or speak text itself.

In a macOS or iOS application target, add this local Swift package, link the
target-appropriate release build of `libjade_markdown_apple.a` from `native/`, and
configure the final application's `LIBRARY_SEARCH_PATHS` for its active
SDK and architecture, or pass `-Xlinker -L -Xlinker /absolute/library/directory`
to SwiftPM for a local executable. The `JadeAppleReader` library product carries
the system framework links; `CJadeApple` is an internal Clang header target.
Device, simulator, and macOS libraries are separate target outputs. The package's
deployment declarations are integration intent, not validated minimum versions.

```swift
import JadeAppleReader

// In the already-present native controller's view hierarchy:
let reader = JadeReaderView(frame: container.bounds)
container.addSubview(reader)
reader.autoresizingMask = [.width, .height] // AppKit
// UIKit instead: reader.autoresizingMask = [.flexibleWidth, .flexibleHeight]
reader.onOpenLink = { target in
    // Apply your app's URL/scheme policy, then open explicitly.
    return openLinkUsingApplicationPolicy(target)
}
reader.open(markdown, resourceRoot: directoryURL)
```

The read order, stable source IDs, and attached link/copy actions come from the
shared reader core. Accessibility bounds come from the same layout and visible
viewport as the Skia frame, with button bounds shared with paint and pointer hit
testing. Decorative images are skipped; named images retain their alt text.
The task list exposes read-only checked states, lists speak their ordinal, and
code blocks expose separate titles and actionable copy buttons. Tables expose
bounded, located cells; they do not yet provide a full native table navigation
surface. AppKit and UIKit lifecycle, frame conversion, notifications and actions
remain separate. On-demand snapshots replace the previous one rather than
constructing a document-wide tree on each scroll. The draw loop does not request
a snapshot unless completing a system-requested reveal. No VoiceOver flag is
required for other system clients to query the tree. UIKit releases its cache when
VoiceOver turns off; macOS uses demand-based projection with no perpetual observer.
Writing to the system clipboard happens only on explicit copy action.

This is a native integration source example, not a signed app or validated Apple
distribution artifact. Xcode SDK compile/link, OS-release combinations, real
VoiceOver reading/action/focus behavior and large-document workloads have not
been run. Paging waits for a native draw and confirms the target has real visible
bounds before announcing; actual OS focus movement must be checked on both systems.
