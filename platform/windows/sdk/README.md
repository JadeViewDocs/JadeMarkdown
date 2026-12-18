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

Run the [Win32 C consumer](../../../examples/windows/c-sdk/smoke.c) with the DLL beside it. Windows PowerShell `tests/uia.ps1 -Smoke <path-to-smoke.exe>` additionally exercises the OS provider in a separate process without showing a foreground window.
