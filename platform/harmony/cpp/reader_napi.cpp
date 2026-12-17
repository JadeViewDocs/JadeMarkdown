// Official Node-API bridge. No document AST or pixel buffers cross to ArkTS.
#include <napi/native_api.h>
#include "reader_virtual_accessibility.h"
#include <algorithm>
#include <mutex>
#include <utility>
#include <charconv>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <new>
#include <string>

extern "C" {
struct Handle;
using Notify = void (*)(void*, uint32_t, const uint8_t*, size_t);
using Release = void (*)(void*);
using SemanticUpdate = bool (*)(void*, const JmA11yWindow*);
Handle* jm_oh_reader_new(void*, Notify, Release, SemanticUpdate);
void jm_oh_reader_close(Handle*);
bool jm_oh_reader_document(const Handle*, const uint8_t*, size_t, bool, uint64_t);
bool jm_oh_reader_accessibility(const Handle*, uint64_t, uint64_t, uint64_t, uint64_t, uint8_t, uint64_t, uint64_t);
void jm_oh_reader_surface(const Handle*, uint64_t);
void jm_oh_reader_size(const Handle*, uint32_t, uint32_t, float, float);
void jm_oh_reader_visible(const Handle*, bool);
void jm_oh_reader_theme(const Handle*, bool);
void jm_oh_reader_wheel(const Handle*, float, float);
void jm_oh_reader_pointer(const Handle*, uint32_t, float, float);
bool jm_oh_reader_find(const Handle*, uint32_t, const uint8_t*, size_t);
void jm_oh_reader_find_step(const Handle*, uint32_t, int32_t);
void jm_oh_reader_search_colors(const Handle*, int64_t, int64_t);
}

namespace {
constexpr size_t kMaxBytes = 16 * 1024 * 1024;
constexpr napi_type_tag kReaderType{0xa90d463589364787ULL, 0xada09febd956d3bbULL};
namespace a11y = jade::a11y;

struct Notice {
    uint32_t tag;
    std::string detail;
};
struct Port {
    napi_threadsafe_function queue = nullptr;
    std::mutex frames;
    bool queued = false;
    a11y::VirtualWindow tree;

    // Called under frames, on the producer or UI thread. If the queue is
    // full, already queued callbacks read the newest pending window too.
    void Wake()
    {
        if (!queued) {
            queued = napi_call_threadsafe_function(queue, nullptr, napi_tsfn_nonblocking) == napi_ok;
        }
    }
};
struct Session {
    std::shared_ptr<Port> port = std::make_shared<Port>();
    Handle* reader = nullptr;
    uint64_t document = 0;

    void Close()
    {
        {
            std::lock_guard lock(port->frames);
            port->tree.SetEnabled(false);
        }
        jm_oh_reader_close(std::exchange(reader, nullptr));
    }
    ~Session() { Close(); }
};

napi_value Empty(napi_env env)
{
    napi_value empty = nullptr;
    napi_get_undefined(env, &empty);
    return empty;
}
napi_value Fail(napi_env env, const char* error)
{
    napi_throw_type_error(env, nullptr, error);
    return nullptr;
}

void FreePort(napi_env, void* data, void*) { delete static_cast<std::shared_ptr<Port>*>(data); }

void DeliverNotice(napi_env env, napi_value callback, uint32_t tag, std::string_view text)
{
    if (!callback) { return; }
    napi_value args[2]{};
    if (napi_create_uint32(env, tag, &args[0]) == napi_ok &&
        napi_create_string_utf8(env, text.data(), text.size(), &args[1]) == napi_ok) {
        napi_call_function(env, Empty(env), callback, 2, args, nullptr);
    }
}

void OnJs(napi_env env, napi_value callback, void* context, void* data)
{
    std::unique_ptr<Notice> event(static_cast<Notice*>(data));
    if (!env || !context) { return; }
    auto* port = static_cast<Port*>(context);
    try {
        std::optional<std::string> frame;
        {
            std::lock_guard lock(port->frames);
            port->queued = false;
            frame = port->tree.Take();
        }
        if (frame) { DeliverNotice(env, callback, 10, *frame); }
    } catch (...) { /* A malformed or unavailable snapshot must not stop reader events. */ }
    if (event) { DeliverNotice(env, callback, event->tag, event->detail); }
}
extern "C" void Push(void* context, uint32_t tag, const uint8_t* bytes, size_t len)
{
    auto* port = static_cast<Port*>(context);
    if (!port || len > kMaxBytes) { return; }
    try {
        auto event = std::make_unique<Notice>(Notice{tag, std::string(reinterpret_cast<const char*>(bytes), len)});
        if (napi_call_threadsafe_function(port->queue, event.get(), napi_tsfn_nonblocking) == napi_ok) {
            (void)event.release();
        }
    } catch (...) {
        // A dropped clipboard/status event does not corrupt the document or next frame.
    }
}
extern "C" bool PushAccessibility(void* context, const JmA11yWindow* raw)
{
    auto* port = static_cast<Port*>(context);
    if (!port || !raw) { return false; }
    try {
        std::lock_guard lock(port->frames);
        if (!port->tree.Accept(*raw)) { return false; }
        port->Wake();
        return true;
    } catch (...) { return false; }
}
extern "C" void ReleaseWorker(void* context)
{
    auto* port = static_cast<Port*>(context);
    if (port) { napi_release_threadsafe_function(port->queue, napi_tsfn_release); }
}
void Finalize(napi_env, void* raw, void*) { delete static_cast<Session*>(raw); }

bool Args(napi_env env, napi_callback_info info, size_t total, napi_value* values)
{
    size_t received = total;
    return napi_get_cb_info(env, info, &received, values, nullptr, nullptr) == napi_ok && received == total;
}
Session* Get(napi_env env, napi_value object)
{
    bool tagged = false;
    void* data = nullptr;
    if (napi_check_object_type_tag(env, object, &kReaderType, &tagged) != napi_ok || !tagged ||
        napi_unwrap(env, object, &data) != napi_ok) {
        return nullptr;
    }
    return static_cast<Session*>(data);
}
bool Number(napi_env env, napi_value value, double& out)
{
    return napi_get_value_double(env, value, &out) == napi_ok && std::isfinite(out);
}
bool UInt(napi_env env, napi_value value, uint32_t max, uint32_t& out)
{
    double raw = 0;
    if (!Number(env, value, raw) || raw < 0 || raw > max || std::trunc(raw) != raw) { return false; }
    out = static_cast<uint32_t>(raw);
    return true;
}
napi_value Create(napi_env env, napi_callback_info info)
{
    napi_value arg = nullptr, name = nullptr, object = nullptr;
    napi_valuetype callbackType;
    if (!Args(env, info, 1, &arg) || napi_typeof(env, arg, &callbackType) != napi_ok || callbackType != napi_function) {
        return Fail(env, "Expected a reader-event callback.");
    }
    std::unique_ptr<Session> session;
    std::unique_ptr<std::shared_ptr<Port>> owner;
    try {
        session = std::make_unique<Session>();
        owner = std::make_unique<std::shared_ptr<Port>>(session->port);
    } catch (...) { return Fail(env, "Could not allocate the reader."); }
    Port* port = session->port.get();
    if (napi_create_string_utf8(env, "JadeMarkdown.reader", NAPI_AUTO_LENGTH, &name) != napi_ok ||
        napi_create_threadsafe_function(env, arg, nullptr, name, 16, 1, owner.get(), FreePort, port,
            OnJs, &port->queue) != napi_ok) {
        return Fail(env, "Could not create the reader event bridge.");
    }
    (void)owner.release();
    napi_unref_threadsafe_function(env, port->queue);
    session->reader = jm_oh_reader_new(port, Push, ReleaseWorker, PushAccessibility);
    if (!session->reader) { return Fail(env, "Could not start the reader worker."); }
    if (napi_create_object(env, &object) != napi_ok || napi_type_tag_object(env, object, &kReaderType) != napi_ok ||
        napi_wrap(env, object, session.get(), Finalize, nullptr, nullptr) != napi_ok) {
        return Fail(env, "Could not bind the reader.");
    }
    (void)session.release();
    return object;
}
napi_value Close(napi_env env, napi_callback_info info)
{
    napi_value arg = nullptr;
    if (Args(env, info, 1, &arg)) {
        if (auto* session = Get(env, arg)) {
            session->Close();
        }
    }
    return Empty(env);
}
napi_value Document(napi_env env, napi_callback_info info)
{
    napi_value a[3]{};
    Session* session;
    napi_typedarray_type type;
    size_t size = 0;
    void* data = nullptr;
    bool bundled = false;
    if (!Args(env, info, 3, a) || !(session = Get(env, a[0])) || !session->reader ||
        napi_get_typedarray_info(env, a[1], &type, &size, &data, nullptr, nullptr) != napi_ok ||
        type != napi_uint8_array || size > kMaxBytes || (size && !data) ||
        napi_get_value_bool(env, a[2], &bundled) != napi_ok) {
        return Fail(env, "Expected an open reader and at most 16 MiB of UTF-8 Markdown.");
    }
    ++session->document;
    {
        std::lock_guard lock(session->port->frames);
        session->port->tree.SetDocument(session->document);
        if (session->port->tree.Enabled()) { session->port->Wake(); }
    }
    if (!jm_oh_reader_document(session->reader, static_cast<const uint8_t*>(data), size, bundled, session->document)) {
        return Fail(env, "Could not open Markdown.");
    }
    return Empty(env);
}

napi_value VirtualAccessibility(napi_env env, napi_callback_info info)
{
    napi_value a[2]{};
    Session* session;
    bool enabled = false;
    if (!Args(env, info, 2, a) || !(session = Get(env, a[0])) || !session->reader ||
        napi_get_value_bool(env, a[1], &enabled) != napi_ok) {
        return Fail(env, "Expected an open reader and accessibility state.");
    }
    uint64_t lease;
    bool changed;
    {
        std::lock_guard lock(session->port->frames);
        changed = session->port->tree.SetEnabled(enabled);
        lease = session->port->tree.Lease();
    }
    if (changed) {
        // Commands 0/9 are subscribe/unsubscribe, separate from renderer actions.
        jm_oh_reader_accessibility(session->reader, session->document, 0, 0, 0, enabled ? 0 : 9, lease, 0);
    }
    char text[24];
    const auto end = std::to_chars(text, text + sizeof(text), lease);
    napi_value result = nullptr;
    napi_create_string_utf8(env, text, static_cast<size_t>(end.ptr - text), &result);
    return result;
}

bool Decimal(napi_env env, napi_value value, uint64_t& out)
{
    char raw[24]{};
    size_t size = 0;
    if (napi_get_value_string_utf8(env, value, nullptr, 0, &size) != napi_ok ||
        size == 0 || size >= sizeof(raw) ||
        napi_get_value_string_utf8(env, value, raw, sizeof(raw), &size) != napi_ok) { return false; }
    const auto parsed = std::from_chars(raw, raw + size, out);
    return parsed.ec == std::errc{} && parsed.ptr == raw + size;
}

napi_value VirtualAccessibilityAction(napi_env env, napi_callback_info info)
{
    napi_value a[7]{};
    Session* session;
    uint64_t document = 0, lease = 0;
    JmA11yKey key{};
    uint32_t action = 0;
    if (!Args(env, info, 7, a) || !(session = Get(env, a[0])) || !session->reader ||
        !Decimal(env, a[1], document) || !Decimal(env, a[2], lease) ||
        !Decimal(env, a[3], key.block) || !Decimal(env, a[4], key.part) ||
        !Decimal(env, a[5], key.fragment) || !UInt(env, a[6], 2, action) || !action) { return Empty(env); }
    {
        std::lock_guard lock(session->port->frames);
        if (!session->port->tree.Allows(document, lease, key, static_cast<uint8_t>(action))) { return Empty(env); }
    }
    jm_oh_reader_accessibility(session->reader, document, key.block, key.part, key.fragment,
        static_cast<uint8_t>(action), lease, 0);
    return Empty(env);
}

napi_value VirtualAccessibilityReveal(napi_env env, napi_callback_info info)
{
    napi_value a[8]{};
    Session* session;
    uint64_t document = 0, lease = 0, sequence = 0;
    JmA11yKey key{};
    bool forward = false;
    bool won = false;
    if (Args(env, info, 8, a) && (session = Get(env, a[0])) && session->reader &&
        Decimal(env, a[1], document) && Decimal(env, a[2], lease) &&
        Decimal(env, a[3], key.block) && Decimal(env, a[4], key.part) &&
        Decimal(env, a[5], key.fragment) && napi_get_value_bool(env, a[6], &forward) == napi_ok &&
        Decimal(env, a[7], sequence)) {
        {
            std::lock_guard lock(session->port->frames);
            won = session->port->tree.BeginReveal(document, lease, key, forward, sequence);
        }
        if (won) {
            // Queue after releasing the snapshot lock; the worker owns layout.
            won = jm_oh_reader_accessibility(session->reader, document, key.block, key.part, key.fragment,
                forward ? 4 : 3, lease, sequence);
            if (!won) {
                std::lock_guard lock(session->port->frames);
                session->port->tree.CancelReveal(document, lease, sequence);
            }
        }
    }
    napi_value result = nullptr;
    napi_get_boolean(env, won, &result);
    return result;
}

napi_value VirtualAccessibilityCancel(napi_env env, napi_callback_info info)
{
    napi_value a[4]{};
    Session* session;
    uint64_t document = 0, lease = 0, sequence = 0;
    if (!Args(env, info, 4, a) || !(session = Get(env, a[0])) || !session->reader ||
        !Decimal(env, a[1], document) || !Decimal(env, a[2], lease) ||
        !Decimal(env, a[3], sequence)) { return Empty(env); }
    {
        std::lock_guard lock(session->port->frames);
        session->port->tree.CancelReveal(document, lease, sequence);
    }
    jm_oh_reader_accessibility(session->reader, document, 0, 0, 0, 7, lease, sequence);
    return Empty(env);
}

napi_value Surface(napi_env env, napi_callback_info info)
{
    napi_value a[2]{};
    Session* session;
    char raw[32]{};
    size_t len = 0;
    uint64_t id = 0;
    if (!Args(env, info, 2, a) || !(session = Get(env, a[0])) || !session->reader ||
        napi_get_value_string_utf8(env, a[1], raw, sizeof(raw), &len) != napi_ok) {
        return Fail(env, "Expected a reader and a decimal XComponent surface ID.");
    }
    const auto parsed = std::from_chars(raw, raw + len, id);
    if (parsed.ec != std::errc{} || parsed.ptr != raw + len) { return Fail(env, "Invalid surface ID."); }
    jm_oh_reader_surface(session->reader, id);
    return Empty(env);
}
napi_value Size(napi_env env, napi_callback_info info)
{
    napi_value a[5]{};
    Session* session;
    uint32_t w = 0, h = 0;
    double density = 1, font = 1;
    if (!Args(env, info, 5, a) || !(session = Get(env, a[0])) || !session->reader ||
        !UInt(env, a[1], 8192, w) || !UInt(env, a[2], 8192, h) ||
        !Number(env, a[3], density) || !Number(env, a[4], font)) {
        return Fail(env, "Invalid physical viewport.");
    }
    jm_oh_reader_size(session->reader, w, h, static_cast<float>(density), static_cast<float>(font));
    return Empty(env);
}
template<void (*Set)(const Handle*, bool)>
napi_value SetFlag(napi_env env, napi_callback_info info)
{
    napi_value a[2]{};
    bool value = false;
    if (Args(env, info, 2, a) && napi_get_value_bool(env, a[1], &value) == napi_ok) {
        if (auto* session = Get(env, a[0]); session && session->reader) { Set(session->reader, value); }
    }
    return Empty(env);
}
napi_value Wheel(napi_env env, napi_callback_info info)
{
    napi_value a[3]{};
    double x = 0, y = 0;
    if (Args(env, info, 3, a) && Number(env, a[1], x) && Number(env, a[2], y)) {
        if (auto* session = Get(env, a[0]); session && session->reader) {
            jm_oh_reader_wheel(session->reader, static_cast<float>(x), static_cast<float>(y));
        }
    }
    return Empty(env);
}
napi_value Pointer(napi_env env, napi_callback_info info)
{
    napi_value a[4]{};
    uint32_t action = 0;
    double x = 0, y = 0;
    if (Args(env, info, 4, a) && UInt(env, a[1], 14, action) && Number(env, a[2], x) && Number(env, a[3], y)) {
        if (auto* session = Get(env, a[0]); session && session->reader) {
            jm_oh_reader_pointer(session->reader, action, static_cast<float>(x), static_cast<float>(y));
        }
    }
    return Empty(env);
}
napi_value Find(napi_env env, napi_callback_info info)
{
    napi_value a[3]{};
    Session* session;
    uint32_t id = 0;
    char query[1025]{};
    size_t bytes = 0, copied = 0;
    if (!Args(env, info, 3, a) || !(session = Get(env, a[0])) || !session->reader ||
        !UInt(env, a[1], UINT32_MAX, id) ||
        napi_get_value_string_utf8(env, a[2], nullptr, 0, &bytes) != napi_ok || bytes >= sizeof(query) ||
        napi_get_value_string_utf8(env, a[2], query, sizeof(query), &copied) != napi_ok || copied != bytes ||
        !jm_oh_reader_find(session->reader, id, reinterpret_cast<const uint8_t*>(query), bytes)) {
        return Fail(env, "Invalid document search request.");
    }
    return Empty(env);
}

napi_value FindStep(napi_env env, napi_callback_info info)
{
    napi_value a[3]{};
    Session* session;
    uint32_t id = 0;
    double direction = 0;
    if (Args(env, info, 3, a) && (session = Get(env, a[0])) && session->reader &&
        UInt(env, a[1], UINT32_MAX, id) && Number(env, a[2], direction) &&
        (direction == -1 || direction == 1)) {
        jm_oh_reader_find_step(session->reader, id, static_cast<int32_t>(direction));
    }
    return Empty(env);
}

napi_value SearchColors(napi_env env, napi_callback_info info)
{
    napi_value a[3]{};
    Session* session;
    auto argb = [&](napi_value value, double& color) {
        return Number(env, value, color) && color >= -1 && color <= UINT32_MAX && std::trunc(color) == color;
    };
    double ordinary = -1, active = -1;
    if (!Args(env, info, 3, a) || !(session = Get(env, a[0])) || !session->reader ||
        !argb(a[1], ordinary) || !argb(a[2], active)) {
        return Fail(env, "Search highlights expect unsigned ARGB or -1 for the theme default.");
    }
    jm_oh_reader_search_colors(session->reader, static_cast<int64_t>(ordinary), static_cast<int64_t>(active));
    return Empty(env);
}

napi_value Init(napi_env env, napi_value exports)
{
    napi_property_descriptor properties[] = {
        {"create", nullptr, Create, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"close", nullptr, Close, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"document", nullptr, Document, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"virtualAccessibility", nullptr, VirtualAccessibility, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"virtualAccessibilityAction", nullptr, VirtualAccessibilityAction, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"virtualAccessibilityReveal", nullptr, VirtualAccessibilityReveal, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"virtualAccessibilityCancel", nullptr, VirtualAccessibilityCancel, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"surface", nullptr, Surface, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"size", nullptr, Size, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"visible", nullptr, SetFlag<jm_oh_reader_visible>, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"theme", nullptr, SetFlag<jm_oh_reader_theme>, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"wheel", nullptr, Wheel, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"pointer", nullptr, Pointer, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"find", nullptr, Find, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"findStep", nullptr, FindStep, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"searchColors", nullptr, SearchColors, nullptr, nullptr, nullptr, napi_default, nullptr},
    };
    napi_define_properties(env, exports, sizeof(properties) / sizeof(properties[0]), properties);
    return exports;
}
napi_module kReader{1, 0, nullptr, Init, "jademarkdown", nullptr, {0}};
}

extern "C" __attribute__((constructor)) void RegisterJadeMarkdown() { napi_module_register(&kReader); }
