/* ABI/rendering smoke for the actual Windows DLL, no visible window or screen reader required. */
#define WIN32_LEAN_AND_MEAN
#define COBJMACROS
#include <jade_markdown.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wincodec.h>
#include <wchar.h>

#define REQUIRE(expr) do { if (!(expr)) { \
    fprintf(stderr, "line %d: %s (Win32 %lu)\n", __LINE__, #expr, (unsigned long)GetLastError()); \
    goto done; \
} } while (0)

static DWORD WINAPI wrong_thread(LPVOID arg) {
    return jade_markdown_select_all((JadeMarkdownView *)arg) == JADE_MARKDOWN_WRONG_THREAD ? 0u : 1u;
}

typedef struct EventProbe {
    JadeMarkdownView *view;
    int links;
    int reentrant_destroy_blocked;
} EventProbe;

static void JADE_MARKDOWN_CALL on_event(void *ctx, uint32_t event, const char *target,
                                        size_t length, const char *alt, size_t alt_length) {
    EventProbe *probe = (EventProbe *)ctx;
    static const char url[] = "https://example.invalid/link";
    if (event == JADE_MARKDOWN_LINK_ACTIVATED && !alt && alt_length == 0
        && length == sizeof(url) - 1 && memcmp(target, url, length) == 0) {
        ++probe->links;
        probe->reentrant_destroy_blocked =
            jade_markdown_destroy(probe->view) == JADE_MARKDOWN_BUSY;
    }
}

/* Off-screen, non-activating A11y host for tests/uia.ps1; normal message pump. */
static int serve_uia(void) {
    static char markdown[8192] = "# SDK UIA heading\n\n- [ ] SDK task off\n- [x] SDK task on\n\n";
    HWND parent = NULL;
    HWND child;
    JadeMarkdownView *view = NULL;
    MSG message;
    unsigned i;
    int result = 1;
    size_t used = strlen(markdown);
    for (i = 1; i <= 96; ++i) {
        int n = snprintf(markdown + used, sizeof(markdown) - used, "SDK paragraph %u\n\n", i);
        REQUIRE(n > 0 && (size_t)n < sizeof(markdown) - used);
        used += (size_t)n;
    }
    REQUIRE(snprintf(markdown + used, sizeof(markdown) - used, "SDK-UIA-END\n") > 0);
    parent = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, L"STATIC", L"Jade SDK UIA",
                             WS_POPUP, -30000, -30000, 420, 260, NULL, NULL, GetModuleHandleW(NULL), NULL);
    REQUIRE(parent);
    REQUIRE(jade_markdown_create(parent, &view) == JADE_MARKDOWN_OK);
    child = jade_markdown_hwnd(view);
    REQUIRE(child && MoveWindow(child, 0, 0, 420, 260, FALSE));
    REQUIRE(jade_markdown_set_document(view, markdown, strlen(markdown), NULL, 0) == JADE_MARKDOWN_OK);
    ShowWindow(child, SW_SHOWNOACTIVATE);
    ShowWindow(parent, SW_SHOWNOACTIVATE);
    printf("%p %p\n", (void *)parent, (void *)child);
    fflush(stdout);
    while (IsWindow(parent) && GetMessageW(&message, NULL, 0, 0) > 0) {
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    result = 0;
done:
    if (view) jade_markdown_destroy(view);
    if (IsWindow(parent)) DestroyWindow(parent);
    return result;
}

static BOOL write_png(const WCHAR *path, UINT width, UINT height, const BYTE *pixels) {
    IWICImagingFactory *factory = NULL;
    IWICStream *stream = NULL;
    IWICBitmapEncoder *encoder = NULL;
    IWICBitmapFrameEncode *frame = NULL;
    WICPixelFormatGUID format = GUID_WICPixelFormat24bppBGR;
    const UINT stride = width * 3u;
    BYTE *packed = NULL;
    HRESULT hr = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    UINT i;
    if (FAILED(hr)) return FALSE;
    packed = (BYTE *)malloc((size_t)stride * height);
    if (!packed) { hr = E_OUTOFMEMORY; goto done; }
    for (i = 0; i < width * height; ++i) memcpy(packed + i * 3u, pixels + i * 4u, 3u);
    hr = CoCreateInstance(&CLSID_WICImagingFactory, NULL, CLSCTX_INPROC_SERVER,
                          &IID_IWICImagingFactory, (void **)&factory);
    if (SUCCEEDED(hr)) hr = IWICImagingFactory_CreateStream(factory, &stream);
    if (SUCCEEDED(hr)) hr = IWICStream_InitializeFromFilename(stream, path, GENERIC_WRITE);
    if (SUCCEEDED(hr)) hr = IWICImagingFactory_CreateEncoder(factory, &GUID_ContainerFormatPng, NULL, &encoder);
    if (SUCCEEDED(hr)) hr = IWICBitmapEncoder_Initialize(encoder, (IStream *)stream, WICBitmapEncoderNoCache);
    if (SUCCEEDED(hr)) hr = IWICBitmapEncoder_CreateNewFrame(encoder, &frame, NULL);
    if (SUCCEEDED(hr)) hr = IWICBitmapFrameEncode_Initialize(frame, NULL);
    if (SUCCEEDED(hr)) hr = IWICBitmapFrameEncode_SetSize(frame, width, height);
    if (SUCCEEDED(hr)) hr = IWICBitmapFrameEncode_SetPixelFormat(frame, &format);
    if (SUCCEEDED(hr) && !IsEqualGUID(&format, &GUID_WICPixelFormat24bppBGR)) hr = E_FAIL;
    if (SUCCEEDED(hr)) hr = IWICBitmapFrameEncode_WritePixels(frame, height, stride, stride * height, packed);
    if (SUCCEEDED(hr)) hr = IWICBitmapFrameEncode_Commit(frame);
    if (SUCCEEDED(hr)) hr = IWICBitmapEncoder_Commit(encoder);
done:
    if (frame) IWICBitmapFrameEncode_Release(frame);
    if (encoder) IWICBitmapEncoder_Release(encoder);
    if (stream) IWICStream_Release(stream);
    if (factory) IWICImagingFactory_Release(factory);
    CoUninitialize();
    free(packed);
    if (FAILED(hr)) fprintf(stderr, "WIC PNG encoding failed: 0x%08lx\n", (unsigned long)hr);
    return SUCCEEDED(hr);
}

static int verify_document(const WCHAR *fixture, const WCHAR *screenshot) {
    static const char * const markers[] = {
        "SDK-LOAD-HEADING", "\xe6\xb5\x8b\xe8\xaf\x95\xe6\xad\xa3\xe6\x96\x87",
        "SDK-LIST-ITEM", "SDK-TASK-OPEN", "SDK-TASK-DONE",
        "SDK-QUOTE", "SDK-TABLE-BODY", "SDK-LINK-LABEL", "SDK_CODE_VALUE",
        "SDK-HTML-INLINE", "SDK-HTML-BLOCK",
    };
    enum { WIDTH = 820, HEIGHT = 720 };
    HWND parent = NULL, child = NULL;
    JadeMarkdownView *view = NULL;
    HDC dc = NULL;
    HBITMAP bitmap = NULL;
    HGDIOBJ prior = NULL;
    void *bits = NULL;
    WCHAR filename[32768];
    FILE *input = NULL;
    char *markdown = NULL, *selected = NULL;
    long length = 0;
    size_t needed = 0, i, blue = 0, orange = 0;
    RECT client;
    BITMAPINFO info = { 0 };
    int result = 1;

    REQUIRE(swprintf_s(filename, _countof(filename), L"%ls\\document.md", fixture) > 0);
    REQUIRE(_wfopen_s(&input, filename, L"rb") == 0 && input != NULL);
    REQUIRE(fseek(input, 0, SEEK_END) == 0);
    length = ftell(input);
    REQUIRE(length > 0 && length <= 65536 && fseek(input, 0, SEEK_SET) == 0);
    markdown = (char *)malloc((size_t)length);
    REQUIRE(markdown != NULL && fread(markdown, 1, (size_t)length, input) == (size_t)length);
    parent = CreateWindowExW(0, L"STATIC", L"Windows SDK fixture consumer", WS_OVERLAPPEDWINDOW,
                             0, 0, WIDTH, HEIGHT, NULL, NULL, GetModuleHandleW(NULL), NULL);
    REQUIRE(parent && !IsWindowVisible(parent));
    REQUIRE(jade_markdown_create(parent, &view) == JADE_MARKDOWN_OK && view);
    child = jade_markdown_hwnd(view);
    REQUIRE(child && MoveWindow(child, 0, 0, WIDTH, HEIGHT, FALSE));
    REQUIRE(jade_markdown_set_document(view, markdown, (size_t)length, fixture, wcslen(fixture)) == JADE_MARKDOWN_OK);
    REQUIRE(GetClientRect(child, &client) && client.right > 0 && client.bottom > 0);
    REQUIRE(client.right <= WIDTH && client.bottom <= HEIGHT);
    info.bmiHeader.biSize = sizeof(info.bmiHeader);
    info.bmiHeader.biWidth = client.right;
    info.bmiHeader.biHeight = -client.bottom;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    dc = CreateCompatibleDC(NULL);
    REQUIRE(dc != NULL);
    bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &bits, NULL, 0);
    REQUIRE(bitmap && bits);
    prior = SelectObject(dc, bitmap);
    REQUIRE(prior && prior != HGDI_ERROR);
    memset(bits, 0, (size_t)client.right * (size_t)client.bottom * sizeof(DWORD));
    SendMessageW(child, WM_PRINTCLIENT, (WPARAM)dc, PRF_CLIENT);
    REQUIRE(GdiFlush());
    for (i = 0; i < (size_t)client.right * (size_t)client.bottom; ++i) {
        DWORD rgb = ((const DWORD *)bits)[i] & 0x00ffffffu;
        if (rgb == 0x00265bafu) ++blue;
        if (rgb == 0x00ee8e76u) ++orange;
    }
    REQUIRE(blue >= 64 && orange >= 64);
    REQUIRE(jade_markdown_select_all(view) == JADE_MARKDOWN_OK);
    REQUIRE(jade_markdown_selected_text_utf8(view, NULL, 0, &needed) == JADE_MARKDOWN_OK && needed > 1);
    selected = (char *)malloc(needed);
    REQUIRE(selected && jade_markdown_selected_text_utf8(view, selected, needed, &needed) == JADE_MARKDOWN_OK);
    for (i = 0; i < _countof(markers); ++i) {
        if (!strstr(selected, markers[i])) fprintf(stderr, "Missing parsed fixture marker: %s\n", markers[i]);
        REQUIRE(strstr(selected, markers[i]) != NULL);
    }
    REQUIRE(!strstr(selected, "<mark>") && !strstr(selected, "<strong>") && !strstr(selected, "[x]"));
    REQUIRE(write_png(screenshot, (UINT)client.right, (UINT)client.bottom, (const BYTE *)bits));
    printf("Windows SDK fixture: %zu text markers; %zu/%zu image pixels; %ldx%ld PNG\n",
        _countof(markers), blue, orange, (long)client.right, (long)client.bottom);
    result = 0;
done:
    if (dc && prior && prior != HGDI_ERROR) SelectObject(dc, prior);
    if (bitmap) DeleteObject(bitmap);
    if (dc) DeleteDC(dc);
    if (input) fclose(input);
    if (view) jade_markdown_destroy(view);
    if (parent) DestroyWindow(parent);
    free(markdown);
    free(selected);
    return result;
}

int wmain(int argc, WCHAR **argv) {
    static const char document[] = "# SDK Native\n\nBody: " "\xE4\xBD\xA0\xE5\xA5\xBD" "\n\n- [x] Finished\n";
    static const char link[] = "[Open this link](https://example.invalid/link)";
    static const char invalid_utf8[] = "\xff";
    const WCHAR relative_root[] = L"relative";
    enum { W = 480, H = 180 };
    HWND parent = NULL;
    HWND child = NULL;
    JadeMarkdownView *view = NULL;
    HDC dc = NULL;
    HBITMAP bitmap = NULL;
    HGDIOBJ prior = NULL;
    void *bits = NULL;
    DWORD *pixels = NULL;
    HANDLE thread = NULL;
    DWORD thread_result = 1;
    char *selected = NULL;
    size_t needed = 0;
    size_t i = 0;
    size_t ink = 0;
    DWORD light = 0;
    BITMAPINFO info;
    int result = 1;
    EventProbe probe = { 0 };

    if (argc == 2 && wcscmp(argv[1], L"--uia") == 0) return serve_uia();
    if (argc == 4 && wcscmp(argv[1], L"--document") == 0) return verify_document(argv[2], argv[3]);
    if (argc != 1) return 2;
    REQUIRE(jade_markdown_abi_version() == JADE_MARKDOWN_ABI_VERSION);
    REQUIRE(jade_markdown_create(NULL, &view) == JADE_MARKDOWN_INVALID_ARGUMENT && view == NULL);
    parent = CreateWindowExW(0, L"STATIC", L"ABI consumer", WS_OVERLAPPEDWINDOW,
                             0, 0, W, H, NULL, NULL, GetModuleHandleW(NULL), NULL);
    REQUIRE(parent != NULL && !IsWindowVisible(parent));
    REQUIRE(jade_markdown_create(parent, &view) == JADE_MARKDOWN_OK && view);
    child = jade_markdown_hwnd(view);
    REQUIRE(child && GetParent(child) == parent && IsWindow(child) && !IsWindowVisible(child));
    REQUIRE(MoveWindow(child, 0, 0, W, H, FALSE));
    REQUIRE(jade_markdown_copy_selection(view) == JADE_MARKDOWN_NO_SELECTION);
    REQUIRE(jade_markdown_set_document(view, document, sizeof(document) - 1, NULL, 0) == JADE_MARKDOWN_OK);
    REQUIRE(jade_markdown_set_document(view, invalid_utf8, sizeof(invalid_utf8) - 1, NULL, 0) == JADE_MARKDOWN_INVALID_UTF8);
    REQUIRE(jade_markdown_set_document(view, NULL, 0, relative_root,
                                      (sizeof(relative_root) / sizeof(WCHAR)) - 1) == JADE_MARKDOWN_INVALID_ARGUMENT);
    REQUIRE(jade_markdown_set_dark_mode(view, 2) == JADE_MARKDOWN_INVALID_ARGUMENT);
    REQUIRE(jade_markdown_select_all(view) == JADE_MARKDOWN_OK);
    REQUIRE(jade_markdown_selected_text_utf8(view, NULL, 1, &needed) == JADE_MARKDOWN_INVALID_ARGUMENT);
    REQUIRE(jade_markdown_selected_text_utf8(view, NULL, 0, &needed) == JADE_MARKDOWN_OK && needed > 10);
    selected = (char *)malloc(needed);
    REQUIRE(selected != NULL);
    selected[0] = '?';
    REQUIRE(jade_markdown_selected_text_utf8(view, selected, needed - 1, &needed) == JADE_MARKDOWN_BUFFER_TOO_SMALL);
    REQUIRE(selected[0] == '?');
    REQUIRE(jade_markdown_selected_text_utf8(view, selected, needed, &needed) == JADE_MARKDOWN_OK);
    REQUIRE(strstr(selected, "SDK Native") && strstr(selected, "\xE4\xBD\xA0\xE5\xA5\xBD")
            && strstr(selected, "Finished") && !strstr(selected, "[x]"));

    thread = CreateThread(NULL, 0, wrong_thread, view, 0, NULL);
    REQUIRE(thread && WaitForSingleObject(thread, 5000) == WAIT_OBJECT_0);
    REQUIRE(GetExitCodeThread(thread, &thread_result) && thread_result == 0);

    memset(&info, 0, sizeof(info));
    info.bmiHeader.biSize = sizeof(info.bmiHeader);
    info.bmiHeader.biWidth = W;
    info.bmiHeader.biHeight = -H;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    dc = CreateCompatibleDC(NULL);
    REQUIRE(dc != NULL);
    bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &bits, NULL, 0);
    REQUIRE(bitmap != NULL && bits != NULL);
    prior = SelectObject(dc, bitmap);
    REQUIRE(prior != NULL && prior != HGDI_ERROR);
    pixels = (DWORD *)bits;

    memset(pixels, 0, W * H * sizeof(DWORD));
    SendMessageW(child, WM_PRINTCLIENT, (WPARAM)dc, PRF_CLIENT);
    REQUIRE(GdiFlush());
    light = pixels[0] & 0x00ffffffu;
    for (i = 0; i < W * H; ++i) if ((pixels[i] & 0x00ffffffu) != light) ++ink;
    REQUIRE(light > 0x00eeeeeeu && ink > 300);
    REQUIRE(jade_markdown_set_dark_mode(view, 1) == JADE_MARKDOWN_OK);
    SendMessageW(child, WM_PRINTCLIENT, (WPARAM)dc, PRF_CLIENT);
    REQUIRE(GdiFlush() && (pixels[0] & 0x00ffffffu) < 0x00444444u);

    /* Drive the actual child's pointer path at its rendered hyperlink, not an internal action. */
    REQUIRE(jade_markdown_set_dark_mode(view, 0) == JADE_MARKDOWN_OK);
    REQUIRE(jade_markdown_set_document(view, link, sizeof(link) - 1, NULL, 0) == JADE_MARKDOWN_OK);
    probe.view = view;
    REQUIRE(jade_markdown_set_event_handler(view, on_event, &probe) == JADE_MARKDOWN_OK);
    SendMessageW(child, WM_PRINTCLIENT, (WPARAM)dc, PRF_CLIENT);
    REQUIRE(GdiFlush());
    for (i = 0; i < W * H; ++i) {
        DWORD color = pixels[i];
        DWORD red = (color >> 16) & 255u;
        DWORD green = (color >> 8) & 255u;
        DWORD blue = color & 255u;
        if (blue > red + 45u && blue > green + 20u) {
            LPARAM hit = MAKELPARAM((WORD)(i % W), (WORD)(i / W));
            SendMessageW(child, WM_LBUTTONDOWN, MK_LBUTTON, hit);
            SendMessageW(child, WM_LBUTTONUP, 0, hit);
            break;
        }
    }
    REQUIRE(i < W * H && probe.links == 1 && probe.reentrant_destroy_blocked);
    REQUIRE(jade_markdown_set_event_handler(view, NULL, NULL) == JADE_MARKDOWN_OK);
    REQUIRE(jade_markdown_selected_text_utf8(view, NULL, 0, &needed) == JADE_MARKDOWN_OK && needed == 1);

    REQUIRE(DestroyWindow(parent));
    parent = NULL;
    REQUIRE(!IsWindow(child) && jade_markdown_hwnd(view) == NULL);
    REQUIRE(jade_markdown_select_all(view) == JADE_MARKDOWN_WINDOW_DESTROYED);
    REQUIRE(jade_markdown_destroy(view) == JADE_MARKDOWN_OK);
    view = NULL;
    puts("Windows C SDK: native child, paint, UTF-8 selection, link event, thread/lifetime OK");
    result = 0;

done:
    if (thread) CloseHandle(thread);
    if (dc && prior && prior != HGDI_ERROR) SelectObject(dc, prior);
    if (bitmap) DeleteObject(bitmap);
    if (dc) DeleteDC(dc);
    if (view) jade_markdown_destroy(view);
    if (parent) DestroyWindow(parent);
    free(selected);
    return result;
}
