#include "reader_accessibility.h"

#include <ace/xcomponent/native_interface_xcomponent.h>
#include <arkui/native_interface_accessibility.h>
#include <arkui/native_node.h>
#include <algorithm>
#ifdef JADE_A11Y_TRACE
#include <hilog/log.h>
#define TRACE(...) OH_LOG_Print(LOG_APP, LOG_DEBUG, 0xD000, "JadeNativeA11y", __VA_ARGS__)
#else
#define TRACE(...) ((void)0)
#endif
#include <atomic>
#include <limits>
#include <map>
#include <mutex>
#include <new>
#include <string_view>
#include <unordered_map>
#include <unordered_set>
#include <utility>

namespace jade::a11y {
namespace {
constexpr int32_t kRoot = 0;
constexpr int32_t kExternalParent = -2100000; // XComponent provider root sentinel in Huawei's contract.
constexpr size_t kMaxNodes = 128;
constexpr size_t kMaxRecentIds = 512;
constexpr size_t kMaxLabelBytes = 4096;
constexpr int32_t kOk = ARKUI_ACCESSIBILITY_NATIVE_RESULT_SUCCESSFUL;
constexpr int32_t kFailed = ARKUI_ACCESSIBILITY_NATIVE_RESULT_FAILED;
constexpr int32_t kBad = ARKUI_ACCESSIBILITY_NATIVE_RESULT_BAD_PARAMETER;

struct KeyHash {
    size_t operator()(SourceKey id) const
    {
        const auto a = std::hash<uint64_t>{}(id.block);
        const auto b = std::hash<uint64_t>{}(id.part);
        return (a ^ (b + 0x9e3779b97f4a7c15ULL + (a << 6) + (a >> 2))) ^ std::hash<uint64_t>{}(id.fragment);
    }
};

struct ViewNode {
    int32_t id;
    int32_t parent;
    Node node;
    std::vector<int64_t> children;
    bool operator==(const ViewNode&) const = default;
};
struct Snapshot {
    uint64_t document = 0;
    bool before = false;
    bool after = false;
    std::vector<ViewNode> ordered;
    std::unordered_map<int32_t, size_t> byId;
    const ViewNode* Find(int64_t id) const
    {
        if (id == -1) { id = kRoot; }
        if (id < 0 || id > std::numeric_limits<int32_t>::max()) { return nullptr; }
        auto found = byId.find(static_cast<int32_t>(id));
        return found == byId.end() ? nullptr : &ordered[found->second];
    }
};

const char* Component(Role role)
{
    switch (role) {
        case Role::Link: return "Link";
        case Role::Button: return "Button";
        case Role::Image: return "Image";
        case Role::ListItem: return "ListItem";
        case Role::Table: return "Grid";
        case Role::Cell: return "GridItem";
        case Role::Task: return "Checkbox";
        case Role::Separator: return "Divider";
        default: return "Text";
    }
}

int32_t Add(int32_t first, int32_t second)
{
    return static_cast<int32_t>(std::clamp<int64_t>(int64_t{first} + second,
        std::numeric_limits<int32_t>::min(), std::numeric_limits<int32_t>::max()));
}

std::mutex gRegistryLock;
std::map<std::string, std::weak_ptr<Bridge::State>, std::less<>> gRegistry;

std::shared_ptr<Bridge::State> StateFor(const char* id)
{
    if (!id) { return {}; }
    std::lock_guard lock(gRegistryLock);
    auto found = gRegistry.find(id);
    return found == gRegistry.end() ? nullptr : found->second.lock();
}
}  // namespace

struct Bridge::State {
    struct Entry { int32_t id; uint64_t lastFrame; };
    struct Read {
        std::shared_ptr<const Snapshot> frame;
        int32_t x;
        int32_t y;
        int32_t focus;
    };

    mutable std::mutex lock;
    std::string instance;
    PostRequest post;
    // Only a UI-thread Attach/Detach/Publish/ReportFocus accesses this borrowed or owned handle.
    ArkUI_AccessibilityProvider* provider = nullptr;
    ArkUI_NodeHandle node = nullptr;
    bool ownsProvider = false;
    bool enabled = false;
    std::atomic<bool> requested{false};
    uint64_t document = 0;
    ArkUI_IntOffset offset{0, 0};
    bool validOffset = false;
    int32_t focused = -1;
    int32_t confirmedFocus = -1; // Changed only by actual service focus callbacks.
    uint64_t focusActionEpoch = 0;
    std::optional<Request> pendingReveal;
    uint64_t frameNumber = 0;
    // Native element/parent/request-focus setters are int32, even though queries receive int64.
    // Never recycle a number: a late action on an evicted node must not activate another node.
    int64_t nextId = 1;
    std::unordered_map<SourceKey, Entry, KeyHash> recent;
    std::shared_ptr<const Snapshot> frame;

    Read Peek() const
    {
        std::lock_guard guard(lock);
        return {enabled && validOffset ? frame : nullptr, offset.x, offset.y, focused};
    }
    bool Post(const Request& request)
    {
        PostRequest callback;
        {
            std::lock_guard guard(lock);
            if (!enabled || document != request.document || !post) { return false; }
            callback = post;
        }
        // The recipient rechecks the generation after dequeuing.
        return callback(request);
    }
    void Demand()
    {
        if (requested.exchange(true, std::memory_order_acq_rel)) { return; }
        uint64_t generation;
        {
            std::lock_guard guard(lock);
            generation = document;
        }
        if (!Post({generation, {}, Command::RequestSnapshot})) {
            requested.store(false, std::memory_order_release);
        }
    }
};

namespace {
int32_t Fill(const Bridge::State::Read& read, const ViewNode& value, ArkUI_AccessibilityElementInfo* out)
{
    if (!out || !read.frame) { return kBad; }
    const auto& node = value.node;
    bool root = value.id == kRoot;
    bool focusable = !root && node.rect && !node.label.empty() && node.role != Role::Table && node.role != Role::Separator;
    OH_ArkUI_AccessibilityElementInfoSetElementId(out, value.id);
    OH_ArkUI_AccessibilityElementInfoSetParentId(out, value.parent);
    OH_ArkUI_AccessibilityElementInfoSetComponentType(out, root ? "Scroll" : Component(node.role));
    OH_ArkUI_AccessibilityElementInfoSetContents(out, node.label.c_str());
    OH_ArkUI_AccessibilityElementInfoSetVisible(out, node.rect.has_value());
    OH_ArkUI_AccessibilityElementInfoSetEnabled(out, true);
    OH_ArkUI_AccessibilityElementInfoSetFocusable(out, focusable);
    OH_ArkUI_AccessibilityElementInfoSetAccessibilityLevel(out, focusable ? "yes" : "no");
    OH_ArkUI_AccessibilityElementInfoSetAccessibilityFocused(out, value.id == read.focus);
    OH_ArkUI_AccessibilityElementInfoSetClickable(out, node.action != Action::None);
    if (!node.description.empty()) {
        OH_ArkUI_AccessibilityElementInfoSetAccessibilityDescription(out, node.description.c_str());
    } else if (node.role == Role::Heading && node.headingLevel > 0) {
        const auto description = "Heading " + std::to_string(node.headingLevel);
        // ArkUI native does not expose an h1-h6 trait here. Name it without claiming a heading rotor.
        OH_ArkUI_AccessibilityElementInfoSetAccessibilityDescription(out, description.c_str());
    }
    if (node.checked >= 0) {
        OH_ArkUI_AccessibilityElementInfoSetCheckable(out, true);
        OH_ArkUI_AccessibilityElementInfoSetChecked(out, node.checked != 0);
    }
    if (node.rect) {
        const auto& r = *node.rect;
        ArkUI_AccessibleRect rect{Add(r[0], read.x), Add(r[1], read.y), Add(r[2], read.x), Add(r[3], read.y)};
        OH_ArkUI_AccessibilityElementInfoSetScreenRect(out, &rect);
    }
    std::vector<int64_t> children = value.children;
    if (!children.empty()) {
        OH_ArkUI_AccessibilityElementInfoSetChildNodeIds(out, static_cast<int32_t>(children.size()), children.data());
    }
    ArkUI_AccessibleAction operations[5]{};
    int32_t count = 0;
    if (root) {
        OH_ArkUI_AccessibilityElementInfoSetScrollable(out, read.frame->before || read.frame->after);
        if (read.frame->before) { operations[count++] = {ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_SCROLL_BACKWARD, ""}; }
        if (read.frame->after) { operations[count++] = {ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_SCROLL_FORWARD, ""}; }
    }
    if (focusable) {
        operations[count++] = {ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_GAIN_ACCESSIBILITY_FOCUS, ""};
        operations[count++] = {ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_CLEAR_ACCESSIBILITY_FOCUS, ""};
    }
    if (node.action != Action::None) {
        operations[count++] = {ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_CLICK, ""};
        if (node.action == Action::Copy) { operations[count++] = {ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_COPY, ""}; }
    }
    return count == 0 ? kOk : OH_ArkUI_AccessibilityElementInfoSetOperationActions(out, count, operations);
}

int32_t FindById(const char* instance, int64_t id, ArkUI_AccessibilitySearchMode mode, int32_t,
                 ArkUI_AccessibilityElementInfoList* list)
{
    auto state = StateFor(instance);
    if (!state || !list) { return kBad; }
    TRACE("provider callback");
    state->Demand();
    auto read = state->Peek();
    if (!read.frame) { return kFailed; }
    const ViewNode* current = read.frame->Find(id);
    if (!current) { return kFailed; }
    std::unordered_set<int32_t> seen;
    auto append = [&](const ViewNode& candidate) {
        if (!seen.insert(candidate.id).second) { return kOk; }
        return Fill(read, candidate, OH_ArkUI_AddAndGetAccessibilityElementInfo(list));
    };
    if (append(*current) != kOk) { return kFailed; }
    if (mode & ARKUI_ACCESSIBILITY_NATIVE_SEARCH_MODE_PREFETCH_PREDECESSORS) {
        for (auto* parent = read.frame->Find(current->parent);
             parent && !seen.count(parent->id); parent = read.frame->Find(parent->parent)) {
            if (append(*parent) != kOk) { return kFailed; }
        }
    }
    for (const ViewNode& candidate : read.frame->ordered) {
        if ((mode & ARKUI_ACCESSIBILITY_NATIVE_SEARCH_MODE_PREFETCH_SIBLINGS) &&
            candidate.parent == current->parent && append(candidate) != kOk) { return kFailed; }
        if (((mode & ARKUI_ACCESSIBILITY_NATIVE_SEARCH_MODE_PREFETCH_CHILDREN) || id == -1) &&
            candidate.parent == current->id && append(candidate) != kOk) { return kFailed; }
        if (mode & ARKUI_ACCESSIBILITY_NATIVE_SEARCH_MODE_PREFETCH_RECURSIVE_CHILDREN) {
            const ViewNode* walk = &candidate;
            // Untrusted provider queries always stay within the finite snapshot.
            for (size_t i = 0; walk && i < read.frame->ordered.size(); ++i) {
                if (walk->parent == current->id) {
                    if (append(candidate) != kOk) { return kFailed; }
                    break;
                }
                walk = read.frame->Find(walk->parent);
            }
        }
    }
    return kOk;
}

int32_t FindByText(const char* instance, int64_t root, const char* text, int32_t,
                   ArkUI_AccessibilityElementInfoList* list)
{
    auto state = StateFor(instance);
    if (!state || !text || !list) { return kBad; }
    TRACE("provider callback");
    state->Demand();
    auto read = state->Peek();
    if (!read.frame || !read.frame->Find(root)) { return kFailed; }
    const auto wanted = read.frame->Find(root)->id;
    const std::string_view query(text);
    if (query.empty()) { return kOk; }
    for (const auto& candidate : read.frame->ordered) {
        if (candidate.id == kRoot || candidate.node.label.find(query) == std::string::npos) { continue; }
        for (auto* p = &candidate; p && p->id != kRoot; p = read.frame->Find(p->parent)) {
            if (p->id == wanted || wanted == kRoot) {
                if (Fill(read, candidate, OH_ArkUI_AddAndGetAccessibilityElementInfo(list)) != kOk) { return kFailed; }
                break;
            }
        }
    }
    return kOk;
}

int32_t FindFocused(const char* instance, int64_t, ArkUI_AccessibilityFocusType type, int32_t,
                    ArkUI_AccessibilityElementInfo* out)
{
    auto state = StateFor(instance);
    if (!state || type != ARKUI_ACCESSIBILITY_NATIVE_FOCUS_TYPE_ACCESSIBILITY) { return kFailed; }
    const auto read = state->Peek();
    const auto* focused = read.frame && read.focus > 0 ? read.frame->Find(read.focus) : nullptr;
    return focused ? Fill(read, *focused, out) : kFailed;
}

bool IsReadingNode(const ViewNode& entry)
{
    return entry.id != kRoot && entry.node.rect &&
        entry.node.role != Role::Table && entry.node.role != Role::Separator && !entry.node.label.empty();
}

bool Reveal(const std::shared_ptr<Bridge::State>& state, const Bridge::State::Read& read,
            const ViewNode& edge, bool forward)
{
    const Request request{read.frame->document, edge.node.key,
        forward ? Command::RevealAfter : Command::RevealBefore};
    {
        std::lock_guard lock(state->lock);
        if (state->frame != read.frame || state->pendingReveal) { return false; }
        state->pendingReveal = request;
        ++state->focusActionEpoch;
    }
    if (state->Post(request)) { return true; }
    std::lock_guard lock(state->lock);
    if (state->pendingReveal && state->pendingReveal->document == request.document &&
        state->pendingReveal->key == request.key && state->pendingReveal->command == request.command) {
        state->pendingReveal.reset();
    }
    return false;
}

int32_t FindNext(const char* instance, int64_t current, ArkUI_AccessibilityFocusMoveDirection direction,
                 int32_t, ArkUI_AccessibilityElementInfo* out)
{
    auto state = StateFor(instance);
    if (!state || !out) { return kBad; }
    TRACE("native next focus %{public}ld direction=%{public}d", current, direction);
    state->Demand();
    auto read = state->Peek();
    if (!read.frame) { return kFailed; }
    bool forward = direction == ARKUI_ACCESSIBILITY_NATIVE_DIRECTION_FORWARD ||
                   direction == ARKUI_ACCESSIBILITY_NATIVE_DIRECTION_DOWN;
    bool backward = direction == ARKUI_ACCESSIBILITY_NATIVE_DIRECTION_BACKWARD ||
                    direction == ARKUI_ACCESSIBILITY_NATIVE_DIRECTION_UP;
    if (!forward && !backward) { return kFailed; }
    auto* node = read.frame->Find(current);
    if (!node) { return kFailed; }
    const auto& order = read.frame->ordered;
    auto previous = read.frame->byId.at(node->id);
    if (forward) {
        for (size_t i = previous + 1; i < order.size(); ++i) {
            if (IsReadingNode(order[i])) { return Fill(read, order[i], out); }
        }
    } else {
        size_t start = node->id == kRoot ? order.size() : previous;
        for (size_t i = start; i > 0; --i) {
            if (IsReadingNode(order[i - 1])) { return Fill(read, order[i - 1], out); }
        }
    }
    TRACE("visible edge id=%{public}d forward=%{public}d", node->id, forward);
    if (node->id != kRoot && (forward ? read.frame->after : read.frame->before)) {
        Reveal(state, read, *node, forward);
    }
    // An offscreen node is never fabricated; the next presented window requests focus.
    return kFailed;
}

int32_t ClearFocus(const char* instance);

int32_t Execute(const char* instance, int64_t id, ArkUI_Accessibility_ActionType action,
                ArkUI_AccessibilityActionArguments*, int32_t)
{
    auto state = StateFor(instance);
    if (!state) { return kBad; }
    auto read = state->Peek();
    const auto* node = read.frame ? read.frame->Find(id) : nullptr;
    if (!node) { return kFailed; }
    Request request{read.frame->document, node->node.key, Command::RequestSnapshot};
    TRACE("native action %{public}ld action=%{public}d", id, action);
    {
        std::lock_guard lock(state->lock);
        if (state->frame != read.frame) { return kFailed; }
        ++state->focusActionEpoch;
    }
    switch (action) {
        case ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_CLICK:
        case ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_COPY:
            if (node->node.action == Action::Copy) { request.command = Command::Copy; }
            else if (action == ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_CLICK && node->node.action == Action::Activate) {
                request.command = Command::Activate;
            } else { return kFailed; }
            break;
        case ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_GAIN_ACCESSIBILITY_FOCUS:
            if (node->id == kRoot || !node->node.rect || node->node.label.empty()) { return kFailed; }
            {
                std::lock_guard lock(state->lock);
                if (state->frame != read.frame) { return kFailed; }
                state->focused = node->id;
            }
            request.command = Command::Focused;
            break;
        case ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_CLEAR_ACCESSIBILITY_FOCUS:
            return read.focus == node->id ? ClearFocus(instance) : kFailed;
        case ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_SCROLL_FORWARD:
        case ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_SCROLL_BACKWARD: {
            const bool forward = action == ARKUI_ACCESSIBILITY_NATIVE_ACTION_TYPE_SCROLL_FORWARD;
            if (node->id != kRoot || !(forward ? read.frame->after : read.frame->before)) {
                return kFailed;
            }
            const auto& order = read.frame->ordered;
            const ViewNode* edge = nullptr;
            if (forward) {
                const auto found = std::find_if(order.rbegin(), order.rend(), IsReadingNode);
                if (found != order.rend()) { edge = &*found; }
            } else {
                const auto found = std::find_if(order.begin(), order.end(), IsReadingNode);
                if (found != order.end()) { edge = &*found; }
            }
            if (edge && edge->id == read.focus) {
                TRACE("root scroll from semantic edge %{public}d", edge->id);
                return Reveal(state, read, *edge, forward) ? kOk : kFailed;
            }
            request.command = forward ? Command::PageDown : Command::PageUp;
            break;
        }
        default: return kFailed;
    }
    if (state->Post(request)) {
        if (request.command == Command::Focused) {
            std::lock_guard lock(state->lock);
            if (state->frame == read.frame && state->focused == node->id) { state->confirmedFocus = node->id; }
        }
        return kOk;
    }
    if (request.command == Command::Focused) {
        std::lock_guard lock(state->lock);
        if (state->frame == read.frame && state->focused == node->id) { state->focused = read.focus; }
    }
    return kFailed;
}

int32_t ClearFocus(const char* instance)
{
    auto state = StateFor(instance);
    if (!state) { return kBad; }
    auto read = state->Peek();
    const ViewNode* node = read.frame && read.focus > 0 ? read.frame->Find(read.focus) : nullptr;
    if (!node) { return kOk; }
    {
        std::lock_guard lock(state->lock);
        if (state->frame != read.frame || state->focused != read.focus) { return kFailed; }
        state->focused = -1;
        state->confirmedFocus = -1;
        ++state->focusActionEpoch;
    }
    if (state->Post({read.frame->document, node->node.key, Command::FocusCleared})) { return kOk; }
    std::lock_guard lock(state->lock);
    if (state->frame == read.frame && state->focused == -1) { state->focused = read.focus; }
    return kFailed;
}

int32_t NoCursor(const char*, int64_t, int32_t, int32_t*) { return kFailed; }

template<auto Fn, class... Args>
int32_t GuardCallback(Args... args) noexcept
{
    try {
        return Fn(args...);
    } catch (const std::bad_alloc&) {
        return ARKUI_ACCESSIBILITY_NATIVE_RESULT_OUT_OF_MEMORY;
    } catch (...) {
        return kFailed;
    }
}

ArkUI_AccessibilityProviderCallbacksWithInstance gCallbacks{
    GuardCallback<FindById>, GuardCallback<FindByText>, GuardCallback<FindFocused>,
    GuardCallback<FindNext>, GuardCallback<Execute>, GuardCallback<ClearFocus>, GuardCallback<NoCursor>,
};

void Sent(int32_t) {}

bool Notify(ArkUI_AccessibilityProvider* provider, const Bridge::State::Read& read, const ViewNode* node,
            ArkUI_AccessibilityEventType type)
{
    if (!provider || !node) { return false; }
    using NodeOwner = std::unique_ptr<ArkUI_AccessibilityElementInfo, decltype(&OH_ArkUI_DestoryAccessibilityElementInfo)>;
    using EventOwner = std::unique_ptr<ArkUI_AccessibilityEventInfo, decltype(&OH_ArkUI_DestoryAccessibilityEventInfo)>;
    NodeOwner element(OH_ArkUI_CreateAccessibilityElementInfo(), OH_ArkUI_DestoryAccessibilityElementInfo);
    EventOwner event(OH_ArkUI_CreateAccessibilityEventInfo(), OH_ArkUI_DestoryAccessibilityEventInfo);
    if (!element || !event || Fill(read, *node, element.get()) != kOk) { return false; }
    OH_ArkUI_AccessibilityEventSetEventType(event.get(), type);
    OH_ArkUI_AccessibilityEventSetElementInfo(event.get(), element.get());
    if (type == ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_REQUEST_ACCESSIBILITY_FOCUS) {
        OH_ArkUI_AccessibilityEventSetRequestFocusId(event.get(), node->id);
    }
    // The official API example releases the caller-owned event after submission.
    OH_ArkUI_SendAccessibilityAsyncEvent(provider, event.get(), Sent);
    return true;
}
}  // namespace

Bridge::Bridge() : state_(std::make_shared<State>()) {}
Bridge::~Bridge() { Detach(); }

bool Bridge::Attach(const std::string& id, PostRequest post, ArkUI_NodeHandle supplied, OH_NativeXComponent* native)
{
    if (id.empty() || !post) { return false; }
    ArkUI_NodeHandle node = supplied;
    if (!node && (OH_ArkUI_NodeUtils_GetAttachedNodeHandleById(id.c_str(), &node) != 0 || !node)) {
        TRACE("provider lookup node failed");
        Detach();
        return false;
    }
    if (state_->provider && state_->instance == id && state_->node == node) {
        if (!native) { RefreshPosition(); }
        return true;
    }
    Detach();
    ArkUI_AccessibilityProvider* provider = nullptr;
    if (auto* component = native ? native : OH_NativeXComponent_GetNativeXComponent(node)) {
        if (OH_NativeXComponent_GetNativeAccessibilityProvider(component, &provider) != 0) { provider = nullptr; }
    }
    // Keep the existing ArkTS XComponent's SurfaceId and draw/input lifecycle. For an
    // ArkTS-only XComponent without a legacy native object, API 20 exposes this direct route.
    const bool owned = !provider;
    TRACE("Attach resolved: owned=%{public}d", owned);
    if (owned) { provider = OH_ArkUI_AccessibilityProvider_Create(node); }
    if (!provider) { TRACE("provider create failed"); return false; }
    {
        std::lock_guard guard(state_->lock);
        state_->post = std::move(post);
        state_->instance = id;
    }
    {
        std::lock_guard guard(gRegistryLock);
        gRegistry[id] = state_;
    }
    if (OH_ArkUI_AccessibilityProviderRegisterCallbackWithInstance(state_->instance.c_str(), provider, &gCallbacks) != kOk) {
        TRACE("provider callback registration failed");
        Detach();
        if (owned) { OH_ArkUI_AccessibilityProvider_Dispose(provider); }
        return false;
    }
    TRACE("provider callback registration succeeded");
    state_->provider = provider;
    state_->node = node;
    state_->ownsProvider = owned;
    if (!native) { RefreshPosition(); }
    return true;
}

void Bridge::Detach()
{
    if (!state_->instance.empty()) {
        std::lock_guard guard(gRegistryLock);
        auto found = gRegistry.find(state_->instance);
        if (found != gRegistry.end() && found->second.lock() == state_) { gRegistry.erase(found); }
    }
    {
        std::lock_guard guard(state_->lock);
        state_->post = {};
        state_->frame.reset();
        state_->focused = -1;
        state_->confirmedFocus = -1;
        ++state_->focusActionEpoch;
        state_->pendingReveal.reset();
        state_->validOffset = false;
        state_->recent.clear();
        state_->requested.store(false, std::memory_order_release);
    }
    if (state_->ownsProvider && state_->provider) { OH_ArkUI_AccessibilityProvider_Dispose(state_->provider); }
    state_->provider = nullptr;
    state_->node = nullptr;
    state_->instance.clear();
    state_->ownsProvider = false;
}

void Bridge::SetDocument(uint64_t generation)
{
    {
        std::lock_guard guard(state_->lock);
        if (state_->document == generation) { return; }
        state_->document = generation;
        state_->frame.reset();
        state_->recent.clear();
        state_->focused = -1;
        state_->confirmedFocus = -1;
        ++state_->focusActionEpoch;
        state_->pendingReveal.reset();
    }
    // The next accepted viewport republishes the root.
}

void Bridge::SetEnabled(bool enabled)
{
    std::lock_guard lock(state_->lock);
    state_->enabled = enabled;
    if (!enabled) {
        state_->frame.reset();
        state_->focused = -1;
        state_->confirmedFocus = -1;
        ++state_->focusActionEpoch;
        state_->pendingReveal.reset();
        state_->requested.store(false, std::memory_order_release);
    }
}

void Bridge::ScrollComplete()
{
    const auto read = state_->Peek();
    if (!read.frame) { return; }
    Notify(state_->provider, read, read.frame->Find(kRoot), ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_SCROLLED);
}

void Bridge::SetPosition(int32_t x, int32_t y)
{
    std::lock_guard lock(state_->lock);
    state_->offset = {x, y};
    state_->validOffset = true;
}

void Bridge::RefreshPosition()
{
    if (!state_->provider) { return; }
    ArkUI_NodeHandle node = state_->node;
    ArkUI_IntOffset offset{};
    const bool ok = node && OH_ArkUI_NodeUtils_GetPositionWithTranslateInScreen(node, &offset) == 0;
    ArkUI_IntSize size{};
    const bool measured = ok && OH_ArkUI_NodeUtils_GetLayoutSize(node, &size) == 0 && size.width > 0 && size.height > 0;
    bool changed;
    {
        std::lock_guard guard(state_->lock);
        changed = ok && (!state_->validOffset || state_->offset.x != offset.x || state_->offset.y != offset.y);
        state_->validOffset = ok;
        state_->offset = offset;
        if (measured && !state_->frame) {
            // Root is queryable before the worker publishes its first semantic frame.
            auto empty = std::make_shared<Snapshot>();
            empty->document = state_->document;
            Node root;
            root.rect = std::array<int32_t, 4>{0, 0, size.width, size.height};
            empty->ordered.push_back({kRoot, kExternalParent, std::move(root), {}});
            empty->byId.emplace(kRoot, 0);
            state_->frame = std::move(empty);
            changed = true;
        }
    }
    if (changed && Requested()) {
        auto read = state_->Peek();
        Notify(state_->provider, read, read.frame ? read.frame->Find(kRoot) : nullptr,
            ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_PAGE_CONTENT_UPDATE);
    }
}

void Bridge::Publish(Window input)
{
    TRACE("provider render requested=%{public}d nodes=%{public}lu", Requested(), input.nodes.size());
    if (!state_->provider || input.width <= 0 || input.height <= 0) { return; }
    auto next = std::make_shared<Snapshot>();
    next->document = input.document;
    next->before = input.canGoBack;
    next->after = input.canGoForward;
    int32_t requestedFocus = -1;
    int32_t geometryFocus = -1;
    bool explicitViewportScroll = false;
    uint64_t focusActionEpoch = 0;
    {
        std::lock_guard guard(state_->lock);
        if (!state_->enabled || state_->document != input.document) { return; }
        ++state_->frameNumber;
        next->ordered.reserve(std::min(kMaxNodes, input.nodes.size()) + 1);
        Node root;
        root.rect = std::array<int32_t, 4>{0, 0, input.width, input.height};
        next->ordered.push_back({kRoot, kExternalParent, std::move(root), {}});
        next->byId.emplace(kRoot, 0);
        std::unordered_map<SourceKey, int32_t, KeyHash> inFrame;
        for (Node& node : input.nodes) {
            if (next->ordered.size() > kMaxNodes) { break; }
            if (node.label.size() > kMaxLabelBytes || node.label.find('\0') != std::string::npos ||
                inFrame.count(node.key)) { continue; }
            if (node.rect) {
                auto& r = *node.rect;
                r[0] = std::clamp(r[0], 0, input.width);
                r[2] = std::clamp(r[2], 0, input.width);
                r[1] = std::clamp(r[1], 0, input.height);
                r[3] = std::clamp(r[3], 0, input.height);
                if (r[0] >= r[2] || r[1] >= r[3]) { node.rect.reset(); }
            }
            auto token = state_->recent.find(node.key);
            if (token == state_->recent.end()) {
                if (state_->nextId > std::numeric_limits<int32_t>::max()) { break; }
                token = state_->recent.emplace(node.key, State::Entry{static_cast<int32_t>(state_->nextId++), 0}).first;
            }
            token->second.lastFrame = state_->frameNumber;
            const int32_t id = token->second.id;
            // Semantic parents precede their descendants in the snapshot. A clipped parent
            // attaches its visible children to the root rather than a stale offscreen node.
            const auto parent = node.parent ? inFrame.find(*node.parent) : inFrame.end();
            const int32_t parentId = parent == inFrame.end() ? kRoot : parent->second;
            next->ordered[next->byId.at(parentId)].children.push_back(id);
            next->byId.emplace(id, next->ordered.size());
            inFrame.emplace(node.key, id);
            if (input.requestedFocus == node.key && node.rect) { requestedFocus = id; }
            next->ordered.push_back({id, parentId, std::move(node), {}});
        }
        while (state_->recent.size() > kMaxRecentIds) {
            auto oldest = std::min_element(state_->recent.begin(), state_->recent.end(),
                [](const auto& a, const auto& b) { return a.second.lastFrame < b.second.lastFrame; });
            state_->recent.erase(oldest);
        }
        // On resize/fold, refresh the actual focused source in the accepted projection.
        // Do not invent a focus or replace an explicit scroll/reveal's target.
        const auto* oldRoot = state_->frame ? state_->frame->Find(kRoot) : nullptr;
        const auto* kept = next->Find(state_->confirmedFocus);
        if (!input.scrolled && !input.revealComplete && !state_->pendingReveal &&
            oldRoot && oldRoot->node.rect != root.rect && kept && IsReadingNode(*kept) &&
            kept->id == state_->focused) {
            geometryFocus = kept->id;
            focusActionEpoch = state_->focusActionEpoch;
        }
        if (input.scrolled && input.revealComplete && requestedFocus > 0 && state_->pendingReveal &&
            oldRoot && oldRoot->node.rect == root.rect) {
            // A same-document reveal changes the viewport, not the semantic identity.
            // A genuine change on any node surviving the scroll still needs the root event.
            explicitViewportScroll = std::none_of(next->ordered.begin() + 1, next->ordered.end(),
                [&](const ViewNode& item) {
                    const auto* previous = state_->frame->Find(item.id);
                    if (!previous) { return false; }
                    const auto& a = item.node;
                    const auto& b = previous->node;
                    return a.role != b.role || a.label != b.label || a.description != b.description ||
                        a.checked != b.checked || a.action != b.action || a.headingLevel != b.headingLevel ||
                        a.parent != b.parent;
                });
        }
        if (input.revealComplete) { state_->pendingReveal.reset(); }
        if (requestedFocus > 0) {
            state_->focused = requestedFocus;
            state_->pendingReveal.reset();
        } else if (state_->focused > 0 && !next->Find(state_->focused)) {
            state_->focused = -1;
        }
        // Paint-only updates (selection/highlight/cursor) must not wake or re-announce the tree.
        if (!input.scrolled && requestedFocus < 0 && state_->frame && state_->frame->before == next->before &&
            state_->frame->after == next->after && state_->frame->ordered == next->ordered) { return; }
        state_->frame = next;
    }
    const auto read = state_->Peek();
    if (!read.frame) { return; }
    if (geometryFocus > 0) {
        std::lock_guard lock(state_->lock);
        if (state_->frame != next || state_->confirmedFocus != geometryFocus ||
            state_->focusActionEpoch != focusActionEpoch) { geometryFocus = -1; }
    }
    // ArkUI already invalidates the window on a size change. A second root
    // content update makes ScreenReader restart at the viewport's first node.
    const bool geometryNotified = geometryFocus > 0 && read.focus == geometryFocus &&
        Notify(state_->provider, read, read.frame->Find(geometryFocus),
            ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_REQUEST_ACCESSIBILITY_FOCUS);
    const auto* currentRoot = read.frame->Find(kRoot);
    bool scrollNotified = false;
    if (explicitViewportScroll) {
        scrollNotified = Notify(state_->provider, read, currentRoot, ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_SCROLLED);
        if (scrollNotified) { TRACE("native explicit viewport scroll only"); }
    }
    if (geometryNotified) {
        TRACE("native geometry focus retained id=%{public}d", geometryFocus);
    } else if (!scrollNotified) {
        Notify(state_->provider, read, currentRoot, ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_PAGE_CONTENT_UPDATE);
    }
    if (input.scrolled) {
        if (!scrollNotified) {
            Notify(state_->provider, read, currentRoot, ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_SCROLLED);
        }
        TRACE("native root scroll completion submitted");
    }
    if (requestedFocus > 0) {
        Notify(state_->provider, read, read.frame->Find(requestedFocus),
            ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_REQUEST_ACCESSIBILITY_FOCUS);
    }
}

void Bridge::ReportFocus(const Request& request)
{
    if (request.command != Command::Focused && request.command != Command::FocusCleared) { return; }
    auto read = state_->Peek();
    if (!read.frame || read.frame->document != request.document) { return; }
    const auto& order = read.frame->ordered;
    const auto found = std::find_if(order.begin() + 1, order.end(),
        [&](const ViewNode& node) { return node.node.key == request.key; });
    if (found != order.end()) {
        Notify(state_->provider, read, &*found, request.command == Command::Focused ?
            ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_ACCESSIBILITY_FOCUSED :
            ARKUI_ACCESSIBILITY_NATIVE_EVENT_TYPE_ACCESSIBILITY_FOCUS_CLEARED);
    }
}

bool Bridge::Requested() const { return state_->requested.load(std::memory_order_acquire); }

}  // namespace jade::a11y
