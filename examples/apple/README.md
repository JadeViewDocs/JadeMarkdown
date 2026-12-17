# Apple reader examples

The examples only assemble a native window or controller and supply Markdown
and a link-opening policy. The Swift bridge and Rust static library are in
[`platform/apple/`](../../platform/apple); the renderer and semantic model
remain in the repository's `src/`.

## macOS

The `JadeMacReaderDemo` executable opens a native AppKit window. Pass an
optional Markdown file path to read that file, with local image paths
resolved relative to its directory. After building the matching
`libjade_markdown_apple.a`, point SwiftPM at its directory:

```sh
swift run --package-path examples/apple/demo \
  -Xlinker -L -Xlinker /absolute/path/to/macos-library-dir \
  JadeMacReaderDemo examples/code-samples.md
```

## iOS and iPadOS

Add the local package at `examples/apple/demo` to an Xcode iOS application and link its
`JadeUIKitReaderDemo` product, then set that app target's library search path
to the matching SDK/architecture directory for `libjade_markdown_apple.a`.
Create a controller from a scene or other application entry:

```swift
import JadeUIKitReaderDemo

window.rootViewController = ReaderViewController(markdown: "# JadeMarkdown")
```

The controller is not an iOS executable: the consuming app supplies the
application and scene lifecycle, bundle and signing. The examples and link
instructions are source-only; Apple build and VoiceOver behavior have not
been verified here.
