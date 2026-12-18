# Windows C SDK preview

Use the DLL and MSVC import library matching your process architecture (x86, x64 or ARM64). Rust applications should instead depend directly on the `jade-markdown` crate.

Put `jade_markdown.dll` beside your executable, include `jade_markdown.h`, and link the packaged `jade_markdown.lib`. The Cargo output names the import library `jade_markdown.dll.lib`. Match `JADE_MARKDOWN_ABI_VERSION` against `jade_markdown_abi_version()` if you load another build at runtime.

```c
#include <jade_markdown.h>

JadeMarkdownView *reader = NULL;
if (jade_markdown_create(my_parent_hwnd, &reader) == JADE_MARKDOWN_OK) {
    const char document[] = "# Hello\n\nA **native** Markdown view.";
    jade_markdown_set_document(reader, document, sizeof document - 1, NULL, 0);
    HWND child = jade_markdown_hwnd(reader);
    MoveWindow(child, 0, 0, 640, 480, TRUE);
    ShowWindow(child, SW_SHOW);
}
```

Position the child in the host's `WM_SIZE` handler and keep running the normal Win32 message pump. Call `jade_markdown_destroy(reader)` on the creating UI thread, also after the parent implicitly destroys the child. The DLL is pinned until process exit once a view is created because Windows UI Automation clients can retain COM objects after the HWND closes.

The child includes system DPI, a vertical scrollbar, Markdown painting, keyboard and pointer selection, the system clipboard, code-block Copy, and demand-driven native UI Automation. Ctrl+A selects the entire source document. `jade_markdown_selected_text_utf8` reads the plain selection without writing to the clipboard. Install an event handler if your application opens links or previews images. For local images, explicitly supply an absolute assets directory; the view does not fetch remote images.

This first C ABI is a native read-only view, not the complete Rust API: custom fonts or extensive style settings, search API, editing, GPU selection and a windowless target are not exposed. Source parsing and the first viewport are synchronous on the UI thread; remaining layout advances in short slices. Use the Rust crate directly for other renderer controls.

### Document outline (ABI 1.1)

After `jade_markdown_set_document` returns `OK`, call `jade_markdown_visit_outline` on the owning UI thread. It enumerates the source document before the first paint if needed. Keep the revision and block for each outline item and copy any UTF-8 label you need to display. Calling it with a null visitor only retrieves the revision. Call `jade_markdown_scroll_to_heading` when the host's user chooses a heading. `OK` means applied; `QUEUED` means the native view will apply it as the normal message pump measures the target. `STALE_DOCUMENT` means the view has been given a different document; rebuild the outline. This is native view behavior: the Rust renderer does not scroll or own a TOC widget. See the [C outline example and scroll test](../../../examples/windows/c-sdk/outline.c).

The outline functions are additive in ABI 1.1 and require a DLL providing those exports; all existing ABI 1.0 signatures are unchanged.

Run the [Win32 C consumer](../../../examples/windows/c-sdk/smoke.c) with the DLL beside it. Windows PowerShell `tests/uia.ps1 -Smoke <path-to-smoke.exe>` additionally exercises the OS provider in a separate process without showing a foreground window.
