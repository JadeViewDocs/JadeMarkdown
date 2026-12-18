// Official Node-API bridge. No document AST or pixel buffers cross to ArkTS.
#include <napi/native_api.h>
#include "reader_virtual_accessibility.h"
#include "reader_accessibility.h"
#ifdef JADE_A11Y_TRACE
#include <hilog/log.h>
#define JADE_NATIVE_TRACE(...) OH_LOG_Print(LOG_APP, LOG_DEBUG, 0xD000, "JadeNativeA11y", __VA_ARGS__)
#else
#define JADE_NATIVE_TRACE(...) ((void)0)
#endif
extern "C" void jm_oh_xcomponent_surface(uint64_t, void*);
#include <arkui/native_node_napi.h>
#include <native_window/external_window.h>
#include <algorithm>
#include <mutex>
#include <map>
#include <utility>
#include <charconv>
#include <cmath>
#include <cstdio>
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
struct XSurface { OH_NativeXComponent* component = nullptr; uint64_t id = 0;
    uint64_t width = 0, height = 0;
};
void XApply(const std::string& key, const XSurface& surface);
std::map<std::string, XSurface, std::less<>> gXComponents;
std::string XKey(OH_NativeXComponent* component)
{
    char id[OH_XCOMPONENT_ID_LEN_MAX + 1]{};
    uint64_t capacity = sizeof(id);
    return OH_NativeXComponent_GetXComponentId(component, id, &capacity) ==
        OH_NATIVEXCOMPONENT_RESULT_SUCCESS ? id : "";
}
void XChanged(OH_NativeXComponent* component, void* window)
{
    uint64_t surface = 0;
    if (OH_NativeWindow_GetSurfaceId(static_cast<OHNativeWindow*>(window), &surface) == 0) {
        const auto key = XKey(component);
        XSurface info{component, surface};
        OH_NativeXComponent_GetXComponentSize(component, window, &info.width, &info.height);
        JADE_NATIVE_TRACE("native surface %{public}lu (%{public}lu x %{public}lu)", surface, info.width, info.height);
        jm_oh_xcomponent_surface(surface, window);
        gXComponents[key] = info;
        XApply(key, info);
    }
}
void XDestroyed(OH_NativeXComponent* component, void*)
{
    const auto key = XKey(component);
    if (auto found = gXComponents.find(key); found != gXComponents.end()) { jm_oh_xcomponent_surface(found->second.id, nullptr); }
    XApply(key, {});
    gXComponents.erase(key);
}
OH_NativeXComponent_Callback gSurfaceCallbacks{XChanged, XChanged, XDestroyed, nullptr};

struct Notice {
    uint32_t tag;
    std::string detail;
};
struct Port {
    napi_threadsafe_function queue = nullptr;
    std::mutex frames;
    bool queued = false;
    a11y::VirtualWindow tree;
    a11y::Bridge provider;
    bool native = false;
    std::optional<a11y::Window> nativeFrame;
    Handle* reader = nullptr; // Protected by frames, only used by provider callbacks.
    uint64_t sequence = 0;
    bool nativePagePending = false;
    bool nativeManualScroll = false;
    uint64_t activeSurface = 0;
    std::string componentId;

    // Called under frames, on the producer or UI thread. If the queue is
    // full, already queued callbacks read the newest pending window too.
    void Wake()
    {
        if (!queued) {
            queued = napi_call_threadsafe_function(queue, nullptr, napi_tsfn_nonblocking) == napi_ok;
        }
    }
};
struct XBinding { std::weak_ptr<Port> port; float density; float font; };
std::map<std::string, XBinding, std::less<>> gBindings;

void XApply(const std::string& key, const XSurface& surface)
{
    auto found = gBindings.find(key);
    if (found == gBindings.end()) { return; }
    if (auto port = found->second.port.lock()) {
        std::lock_guard lock(port->frames);
        if (!port->reader) { return; }
        if (port->activeSurface != surface.id) {
            port->activeSurface = surface.id;
            jm_oh_reader_surface(port->reader, surface.id);
        }
        if (surface.width && surface.height && surface.width <= 8192 && surface.height <= 8192) {
            jm_oh_reader_size(port->reader, surface.width, surface.height, found->second.density, found->second.font);
        }
    }
}

struct Session {
    std::shared_ptr<Port> port = std::make_shared<Port>();
    Handle* reader = nullptr;
    uint64_t document = 0;

    void Close()
    {
        port->provider.Detach();
        gBindings.erase(port->componentId);
        {
            std::lock_guard lock(port->frames);
            port->native = false;
            port->reader = nullptr;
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
        std::optional<a11y::Window> nativeFrame;
        bool nativeManualScroll = false;
        {
            std::lock_guard lock(port->frames);
            port->queued = false;
            if (port->native) {
                nativeFrame.swap(port->nativeFrame);
                nativeManualScroll = std::exchange(port->nativeManualScroll, false);
            }
            else { frame = port->tree.Take(); }
        }
        if (nativeFrame) {
            if (nativeFrame->scrolled) { DeliverNotice(env, callback, 12, ""); }
            port->provider.Publish(std::move(*nativeFrame));
        }
        if (nativeManualScroll) { DeliverNotice(env, callback, 11, ""); }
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
a11y::SourceKey Source(JmA11yKey key) { return {key.block, key.part, key.fragment}; }

a11y::Window NativeWindow(const JmA11yWindow& raw)
{
    a11y::Window window;
    window.document = raw.document;
    window.width = raw.width;
    window.height = raw.height;
    window.canGoBack = (raw.flags & JmA11yContinueBefore) != 0;
    window.canGoForward = (raw.flags & JmA11yContinueAfter) != 0;
    window.revealComplete = raw.focusSequence != 0;
    if (raw.flags & JmA11yHasFocusTarget) { window.requestedFocus = Source(raw.requestedFocus); }
    window.nodes.reserve(raw.count);
    for (size_t i = 0; i < raw.count; ++i) {
        const auto& item = raw.nodes[i];
        if (item.role > 12 || item.labelLength > 4096 || (item.labelLength && !item.label)) { continue; }
        a11y::Node node;
        node.key = Source(item.key);
        if (item.flags & JmA11yHasParent) { node.parent = Source(item.parent); }
        if (item.flags & JmA11yHasRect) { node.rect = {item.rect[0], item.rect[1], item.rect[2], item.rect[3]}; }
        node.role = static_cast<a11y::Role>(item.role);
        if (item.labelLength) { node.label.assign(reinterpret_cast<const char*>(item.label), item.labelLength); }
        if (item.flags & JmA11yHasOrdinal) { node.label = std::to_string(item.context.ordinal) + ". " + node.label; }
        if (node.role == a11y::Role::Quote) { node.description = "引用"; }
        if (node.role == a11y::Role::Cell) {
            node.description = ((item.flags & JmA11yTableHeader) ? "表头，第 " : "第 ") +
                std::to_string(item.context.row + 1) + " 行，第 " + std::to_string(item.context.column + 1) + " 列";
        }
        node.headingLevel = item.headingLevel;
        node.checked = item.checked;
        if ((item.role == 2 && item.action == 1) || (item.role == 3 && item.action == 2)) {
            node.action = static_cast<a11y::Action>(item.action);
        }
        window.nodes.push_back(std::move(node));
    }
    return window;
}

void DeliverMouse(OH_NativeXComponent* component, int action, float x, float y, int64_t timestamp)
{
    const auto found = gBindings.find(XKey(component));
    if (found == gBindings.end()) { return; }
    if (const auto port = found->second.port.lock()) {
        // The native event is component-local physical pixels on the SDK runtime.
        // Normalize to the same vp units as ArkUI MouseEvent before shared handling.
        const float density = found->second.density;
        if (!std::isfinite(density) || density <= 0) { return; }
        char payload[128];
        const int size = std::snprintf(payload, sizeof(payload), "[%d,%.9g,%.9g,%lld]",
            action, static_cast<double>(x / density), static_cast<double>(y / density), static_cast<long long>(timestamp));
        if (size > 0 && static_cast<size_t>(size) < sizeof(payload)) {
            Push(port.get(), 13, reinterpret_cast<const uint8_t*>(payload), size);
        }
    }
}

void XMouse(OH_NativeXComponent* component, void* window)
{
    OH_NativeXComponent_MouseEvent event{};
    if (OH_NativeXComponent_GetMouseEvent(component, window, &event) != OH_NATIVEXCOMPONENT_RESULT_SUCCESS ||
        !std::isfinite(event.x) || !std::isfinite(event.y)) { return; }
    if (event.action != OH_NATIVEXCOMPONENT_MOUSE_MOVE) {
        JADE_NATIVE_TRACE("native mouse action=%{public}d button=%{public}d xy=%{public}.1f,%{public}.1f",
            event.action, event.button, event.x, event.y);
    }
    int action = -1;
    switch (event.action) {
        case OH_NATIVEXCOMPONENT_MOUSE_MOVE: action = 0; break;
        case OH_NATIVEXCOMPONENT_MOUSE_PRESS:
            if (event.button == OH_NATIVEXCOMPONENT_LEFT_BUTTON) { action = 1; }
            break;
        case OH_NATIVEXCOMPONENT_MOUSE_RELEASE:
            if (event.button == OH_NATIVEXCOMPONENT_LEFT_BUTTON) { action = 2; }
            break;
        case OH_NATIVEXCOMPONENT_MOUSE_CANCEL: action = 3; break;
        default: break;
    }
    if (action >= 0) { DeliverMouse(component, action, event.x, event.y, event.timestamp); }
}

void XHover(OH_NativeXComponent* component, bool hovered)
{
    if (!hovered) { DeliverMouse(component, 4, 0, 0, 0); }
}
OH_NativeXComponent_MouseEvent_Callback gMouseCallbacks{XMouse, XHover};

extern "C" bool PushAccessibility(void* context, const JmA11yWindow* raw)
{
    auto* port = static_cast<Port*>(context);
    if (!port || !raw) { return false; }
    try {
        std::lock_guard lock(port->frames);
        if (port->native) {
            if (!port->tree.Enabled() || raw->subscription != port->tree.Lease() ||
                raw->document != port->tree.Document() || raw->count > 128 || (raw->count && !raw->nodes)) {
                return false;
            }
            auto latest = NativeWindow(*raw);
            // Native ScreenReader needs the same root's completion after its action.
            latest.scrolled = (latest.revealComplete || port->nativePagePending) && (raw->flags & JmA11yScrolled);
            if (latest.scrolled) {
                port->nativePagePending = false;
                port->nativeManualScroll = false;
            } else {
                port->nativeManualScroll |= (raw->flags & JmA11yScrolled) != 0;
            }
            if (port->nativeFrame) { latest.scrolled |= port->nativeFrame->scrolled; }
            if (!latest.revealComplete && port->nativeFrame && port->nativeFrame->revealComplete) {
                latest.revealComplete = true;
                latest.requestedFocus = port->nativeFrame->requestedFocus;
            }
            port->nativeFrame = std::move(latest);
        } else if (!port->tree.Accept(*raw)) { return false; }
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
    port->reader = session->reader;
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
    session->port->provider.SetDocument(session->document);
    {
        std::lock_guard lock(session->port->frames);
        session->port->tree.SetDocument(session->document);
        session->port->nativeFrame.reset();
        session->port->nativePagePending = false;
        session->port->nativeManualScroll = false;
        if (session->port->tree.Enabled()) { session->port->Wake(); }
    }
    if (!jm_oh_reader_document(session->reader, static_cast<const uint8_t*>(data), size, bundled, session->document)) {
        return Fail(env, "Could not open Markdown.");
    }
    return Empty(env);
}

bool NativeAction(Port& port, const a11y::Request& request)
{
    std::lock_guard lock(port.frames);
    if (!port.reader || !port.tree.Enabled() || request.document != port.tree.Document()) { return false; }
    const auto lease = port.tree.Lease();
    const auto key = request.key;
    uint8_t action = 0;
    uint64_t sequence = 0;
    switch (request.command) {
        case a11y::Command::RequestSnapshot: return true;
        case a11y::Command::Activate: action = 1; break;
        case a11y::Command::Copy: action = 2; break;
        case a11y::Command::RevealBefore:
        case a11y::Command::RevealAfter: {
            const bool forward = request.command == a11y::Command::RevealAfter;
            action = forward ? 4 : 3;
            sequence = ++port.sequence;
            break;
        }
        case a11y::Command::PageUp: action = 5; break;
        case a11y::Command::PageDown: action = 6; break;
        case a11y::Command::Focused:
        case a11y::Command::FocusCleared: return true;
    }
    const auto accepted = jm_oh_reader_accessibility(port.reader, request.document, key.block, key.part, key.fragment,
        action, lease, sequence);
    if (accepted && (action == 5 || action == 6)) { port.nativePagePending = true; }
    return accepted;
}

napi_value NativeAccessibilityHost(napi_env env, napi_callback_info info)
{
    napi_value a[7]{};
    double density = 1, font = 1, x = 0, y = 0;
    Session* session;
    char id[128]{};
    size_t len = 0;
    if (Args(env, info, 7, a) && (session = Get(env, a[0])) && session->reader &&
        napi_get_value_string_utf8(env, a[1], id, sizeof(id), &len) == napi_ok && len && len < sizeof(id)-1 &&
        Number(env, a[3], density) && Number(env, a[4], font) && Number(env, a[5], x) && Number(env, a[6], y)) {
        ArkUI_NodeHandle node = nullptr;
        OH_ArkUI_GetNodeHandleFromNapiValue(env, a[2], &node);
        auto port = session->port;
        port->provider.SetDocument(session->document);
        const auto result = port->provider.Attach(std::string(id, len),
            [weak = std::weak_ptr<Port>(port)](const a11y::Request& request) {
                auto current = weak.lock();
                return current && NativeAction(*current, request);
            }, node, gXComponents.contains(id) ? gXComponents.at(id).component : nullptr);
        {
            std::lock_guard lock(port->frames);
            port->native = result;
            port->componentId.assign(id, len);
        }
        if (result) { port->provider.SetPosition(static_cast<int32_t>(x), static_cast<int32_t>(y)); }
        gBindings[id] = {port, static_cast<float>(density), static_cast<float>(font)};
        JADE_NATIVE_TRACE("surface entry %{public}d id=%{public}lu", gXComponents.contains(id), gXComponents.contains(id) ? gXComponents.at(id).id : 0);
        if (auto found = gXComponents.find(id); found != gXComponents.end() && found->second.id) {
            XApply(id, found->second);
            const auto text = std::to_string(found->second.id);
            napi_value value = nullptr;
            napi_create_string_utf8(env, text.data(), text.size(), &value);
            return value;
        }
    }
    return Empty(env);
}

napi_value NativeScrollComplete(napi_env env, napi_callback_info info)
{
    napi_value a = nullptr;
    if (Args(env, info, 1, &a)) {
        if (auto* session = Get(env, a); session && session->reader) {
            session->port->provider.ScrollComplete();
        }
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
        if (changed && !enabled) {
            session->port->nativeFrame.reset();
            session->port->nativePagePending = false;
            session->port->nativeManualScroll = false;
        }
    }
    if (changed) {
        session->port->provider.SetEnabled(enabled);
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
    napi_value exported = nullptr;
    OH_NativeXComponent* native = nullptr;
    if (napi_get_named_property(env, exports, OH_NATIVE_XCOMPONENT_OBJ, &exported) == napi_ok &&
        napi_unwrap(env, exported, reinterpret_cast<void**>(&native)) == napi_ok && native) {
        gXComponents[XKey(native)] = {native, 0};
        OH_NativeXComponent_RegisterCallback(native, &gSurfaceCallbacks);
        const auto mouseResult = OH_NativeXComponent_RegisterMouseEventCallback(native, &gMouseCallbacks);
        JADE_NATIVE_TRACE("native mouse registration=%{public}d", mouseResult);
    }
    napi_property_descriptor properties[] = {
        {"create", nullptr, Create, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"close", nullptr, Close, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"document", nullptr, Document, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"nativeAccessibilityHost", nullptr, NativeAccessibilityHost, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"nativeScrollComplete", nullptr, NativeScrollComplete, nullptr, nullptr, nullptr, napi_default, nullptr},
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
