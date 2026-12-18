# JadeMarkdown downstream changes

Based on upstream AccessKit Unix 0.24.1 from crates.io, under its MIT or Apache-2.0 license.
The adapter optionally delegates the native AT-SPI document Text interface to a source-backed provider. The extension is scoped to document objects; ordinary accessibility objects and their AT-SPI interfaces are unchanged. Synchronous registration captures the provider weakly before queueing the D-Bus interface registration, so an old document cannot read a new document.
