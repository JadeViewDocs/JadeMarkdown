#ifndef JADE_MARKDOWN_H
#define JADE_MARKDOWN_H

#include <stddef.h>
#include <stdint.h>
#include <windows.h>

#ifdef __cplusplus
extern "C" {
#endif

#ifndef JADE_MARKDOWN_API
#define JADE_MARKDOWN_API __declspec(dllimport)
#endif
#define JADE_MARKDOWN_CALL __cdecl
#define JADE_MARKDOWN_ABI_VERSION UINT32_C(0x00010000)

typedef struct JadeMarkdownView JadeMarkdownView;
typedef int32_t JadeMarkdownStatus;

enum {
    JADE_MARKDOWN_OK = 0,
    JADE_MARKDOWN_NO_SELECTION = 1,
    JADE_MARKDOWN_BUFFER_TOO_SMALL = 2,
    JADE_MARKDOWN_INVALID_ARGUMENT = -1,
    JADE_MARKDOWN_WIN32_ERROR = -2,
    JADE_MARKDOWN_WRONG_THREAD = -3,
    JADE_MARKDOWN_WINDOW_DESTROYED = -4,
    JADE_MARKDOWN_BUSY = -5,
    JADE_MARKDOWN_INVALID_UTF8 = -6,
    JADE_MARKDOWN_INTERNAL_ERROR = -7
};

enum {
    JADE_MARKDOWN_LINK_ACTIVATED = 1,
    JADE_MARKDOWN_IMAGE_ACTIVATED = 2
};

/* UTF-8 event strings are borrowed, length-delimited, and valid only for this call.
   Null alt_text is used for links. Do not throw or unwind out of the callback.
   Events report intent; no link is opened or image previewed by the DLL. */
typedef void (JADE_MARKDOWN_CALL *JadeMarkdownEventHandler)(
    void *context, uint32_t event, const char *target, size_t target_length,
    const char *alt_text, size_t alt_length);

JADE_MARKDOWN_API uint32_t JADE_MARKDOWN_CALL jade_markdown_abi_version(void);

/* All other calls must run on the owning Win32 UI thread. Use a normal message
   pump. Create returns a hidden, zero-sized child HWND; the host positions and
   shows it using MoveWindow/ShowWindow. The DLL stays loaded until process exit
   once a view is created, because system UIA clients can retain COM objects. */
JADE_MARKDOWN_API JadeMarkdownStatus JADE_MARKDOWN_CALL
jade_markdown_create(HWND parent, JadeMarkdownView **out_view);
JADE_MARKDOWN_API HWND JADE_MARKDOWN_CALL jade_markdown_hwnd(const JadeMarkdownView *view);

/* Release the handle even if its parent already destroyed the child. Passing a
   released handle again is invalid. Do not destroy the view in its callback; if
   needed, post a message to your host window and destroy it there. */
JADE_MARKDOWN_API JadeMarkdownStatus JADE_MARKDOWN_CALL
jade_markdown_destroy(JadeMarkdownView *view);

/* Inputs are copied. Markdown is byte-length-delimited UTF-8. image_root is an
   optional absolute directory given as length-delimited, native UTF-16 (no NUL
   terminator included). Its absence disables relative local image loading.
   Replacing the document resets scroll and selection. */
JADE_MARKDOWN_API JadeMarkdownStatus JADE_MARKDOWN_CALL
jade_markdown_set_document(JadeMarkdownView *view, const char *markdown, size_t markdown_length,
                           const WCHAR *image_root, size_t image_root_length);
JADE_MARKDOWN_API JadeMarkdownStatus JADE_MARKDOWN_CALL
jade_markdown_set_dark_mode(JadeMarkdownView *view, int32_t enabled);
JADE_MARKDOWN_API JadeMarkdownStatus JADE_MARKDOWN_CALL
jade_markdown_select_all(JadeMarkdownView *view);
JADE_MARKDOWN_API JadeMarkdownStatus JADE_MARKDOWN_CALL
jade_markdown_copy_selection(JadeMarkdownView *view);

/* required_capacity includes the trailing NUL. Query size with buffer=NULL and
   capacity=0, then call again with a buffer of that size. A nonempty undersized
   buffer is not written. No caller frees Rust allocations. */
JADE_MARKDOWN_API JadeMarkdownStatus JADE_MARKDOWN_CALL
jade_markdown_selected_text_utf8(JadeMarkdownView *view, char *buffer, size_t capacity,
                                 size_t *required_capacity);
JADE_MARKDOWN_API JadeMarkdownStatus JADE_MARKDOWN_CALL
jade_markdown_set_event_handler(JadeMarkdownView *view, JadeMarkdownEventHandler handler,
                               void *context);

#ifdef __cplusplus
}
#endif
#endif
