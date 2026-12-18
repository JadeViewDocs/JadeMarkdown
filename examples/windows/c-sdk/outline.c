/* Windows C SDK outline: populate a TOC before paint, then reveal its row in
   an off-screen, nonactivating HWND through the same API an app uses. */
#define WIN32_LEAN_AND_MEAN
#include <jade_markdown.h>
#include <stdio.h>
#include <string.h>

#define REQUIRE(expr) do { if (!(expr)) { \
    fprintf(stderr, "line %d: %s (Win32 %lu)\n", __LINE__, #expr, (unsigned long)GetLastError()); \
    goto done; \
} } while (0)

typedef struct OutlineProbe {
    JadeMarkdownView *view;
    const char *source;
    uint64_t *revision;
    size_t count;
    size_t far_block;
    int good;
} OutlineProbe;

static void JADE_MARKDOWN_CALL heading(void *context, uint64_t revision,
                                      const JadeMarkdownHeadingInfo *info,
                                      const char *title, size_t length) {
    OutlineProbe *probe = (OutlineProbe *)context;
    uint64_t current = 0;
    ++probe->count;
    if (revision != *probe->revision) probe->good = 0;
    if (jade_markdown_visit_outline(probe->view, NULL, NULL, &current) != JADE_MARKDOWN_OK
        || current != revision || jade_markdown_destroy(probe->view) != JADE_MARKDOWN_BUSY)
        probe->good = 0;
    if (probe->count == 1) {
        if (info->level != 1 || length != 5 || memcmp(title, "Intro", 5) != 0
            || !info->has_source_range || info->source_start != 0) probe->good = 0;
    } else if (probe->count == 2) {
        if (info->level != 3 || length != 11 || memcmp(title, "Destination", 11) != 0
            || !info->has_source_range || info->source_end <= info->source_start
            || memcmp(probe->source + info->source_start, "### Destination", 15) != 0)
            probe->good = 0;
        probe->far_block = info->block;
    } else if (probe->count == 3) {
        if (info->level != 5 || length != 12 || memcmp(title, "HTML heading", 12) != 0
            || info->has_source_range) probe->good = 0;
    }
}

int main(void) {
    static char document[32768] = "# Intro\n\n";
    const char replacement[] = "# Another document\n";
    HWND parent = NULL, child = NULL;
    JadeMarkdownView *view = NULL;
    OutlineProbe probe = { 0 };
    uint64_t revision = 0, next_revision = 0;
    ULONGLONG deadline;
    size_t used = strlen(document), i;
    SCROLLINFO info = { 0 };
    int result = 1;

    for (i = 0; i < 430; ++i) {
        int append;
        if (i == 380) {
            append = snprintf(document + used, sizeof(document) - used,
                              "### Destination\n\n<h5>HTML heading</h5>\n\n");
        } else {
            append = snprintf(document + used, sizeof(document) - used,
                              "Paragraph %zu with enough content to lay out.\n\n", i);
        }
        REQUIRE(append > 0 && (size_t)append < sizeof(document) - used);
        used += (size_t)append;
    }

    REQUIRE(jade_markdown_abi_version() >= UINT32_C(0x00010001));
    parent = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, L"STATIC", L"Outline ABI test",
                             WS_POPUP, -30000, -30000, 480, 240, NULL, NULL, GetModuleHandleW(NULL), NULL);
    REQUIRE(parent && !IsWindowVisible(parent));
    REQUIRE(jade_markdown_create(parent, &view) == JADE_MARKDOWN_OK);
    child = jade_markdown_hwnd(view);
    REQUIRE(child && MoveWindow(child, 0, 0, 480, 240, FALSE));
    REQUIRE(jade_markdown_set_document(view, document, used, NULL, 0) == JADE_MARKDOWN_OK);

    probe.view = view;
    probe.source = document;
    probe.revision = &revision;
    probe.good = 1;
    REQUIRE(jade_markdown_visit_outline(view, heading, &probe, &revision) == JADE_MARKDOWN_OK);
    REQUIRE(probe.good && probe.count == 3 && probe.far_block > 360);
    REQUIRE(jade_markdown_scroll_to_heading(view, revision, 1) == JADE_MARKDOWN_INVALID_ARGUMENT);
    REQUIRE(jade_markdown_scroll_to_heading(view, revision, probe.far_block) == JADE_MARKDOWN_QUEUED);

    ShowWindow(child, SW_SHOWNOACTIVATE);
    ShowWindow(parent, SW_SHOWNOACTIVATE);
    // An entirely off-screen child can be omitted from normal invalidation.
    // Deliver its native paint once so the real layout timer starts.
    SendMessageW(child, WM_PAINT, 0, 0);
    deadline = GetTickCount64() + 5000;
    info.cbSize = sizeof(info);
    info.fMask = SIF_POS | SIF_RANGE | SIF_PAGE;
    do {
        MSG msg;
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UpdateWindow(child);
        REQUIRE(GetScrollInfo(child, SB_VERT, &info));
        if (info.nPos > 10000) break;
        Sleep(5);
    } while (GetTickCount64() < deadline);
    if (info.nPos <= 10000) fprintf(stderr, "native scroll pos=%d max=%d page=%u visible=%d\n", info.nPos, info.nMax, info.nPage, IsWindowVisible(child));
    REQUIRE(info.nPos > 10000);
    printf("Full outline before paint; queued heading %zu reached native scroll position %d\n",
           probe.far_block, info.nPos);
    REQUIRE(jade_markdown_scroll_to_heading(view, revision, 0) == JADE_MARKDOWN_OK);
    UpdateWindow(child);
    REQUIRE(GetScrollInfo(child, SB_VERT, &info) && info.nPos < 100);
    REQUIRE(jade_markdown_set_document(view, replacement, sizeof(replacement) - 1, NULL, 0) == JADE_MARKDOWN_OK);
    REQUIRE(jade_markdown_visit_outline(view, NULL, NULL, &next_revision) == JADE_MARKDOWN_OK);
    REQUIRE(next_revision != revision);
    REQUIRE(jade_markdown_scroll_to_heading(view, revision, 0) == JADE_MARKDOWN_STALE_DOCUMENT);

    puts("Windows SDK outline: heading names/levels/ranges, live queued scroll, and stale revision OK");
    result = 0;
done:
    if (view) jade_markdown_destroy(view);
    if (parent) DestroyWindow(parent);
    return result;
}
