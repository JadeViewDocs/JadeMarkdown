// The render worker is the sole producer and sole owner of the native handle.
// No cross-thread NativeWindow calls and no spare app-side full-frame bitmap.
#include "surface.h"
#include <native_buffer/buffer_common.h>
#include <native_buffer/native_buffer.h>
#include <native_window/external_window.h>
#include <poll.h>
#include <unistd.h>
#include <cerrno>
#include <new>
#include <map>
#include <mutex>

namespace {
constexpr int32_t kInvalid = -1;
constexpr int32_t kFenceNotReady = -2;
constexpr int32_t kStaleBuffer = -3;

std::mutex gWindowsLock;
std::map<uint64_t, OHNativeWindow*> gWindows;

struct Surface {
    bool borrowed = false;
    OHNativeWindow* window = nullptr;
    OHNativeWindowBuffer* active = nullptr;
    OH_NativeBuffer* mapped = nullptr; // borrowed from active; map/unmap only
    uint32_t width = 0;
    uint32_t height = 0;

    int32_t Finish(bool publish)
    {
        if (mapped != nullptr) {
            if (OH_NativeBuffer_Unmap(mapped) != 0) {
                publish = false;
            }
            mapped = nullptr;
        }
        if (active == nullptr) {
            return kInvalid;
        }
        auto* frame = active;
        active = nullptr;
        if (!publish) {
            return OH_NativeWindow_NativeWindowAbortBuffer(window, frame);
        }
        // CPU writes finished; no release fence. An empty region presents the full buffer.
        const int32_t result = OH_NativeWindow_NativeWindowFlushBuffer(window, frame, -1, {});
        if (result != 0) {
            OH_NativeWindow_NativeWindowAbortBuffer(window, frame);
        }
        return result;
    }

    ~Surface()
    {
        if (active != nullptr) { Finish(false); }
        if (window != nullptr) {
            if (borrowed) { OH_NativeWindow_NativeObjectUnreference(window); }
            else { OH_NativeWindow_DestroyNativeWindow(window); }
        }
    }
};

bool WaitAndCloseFence(int fence)
{
    if (fence < 0) {
        return true;
    }
    pollfd p{fence, POLLIN, 0};
    // A missing/unready recycled buffer is not allowed to block handling resize indefinitely.
    const auto result = poll(&p, 1, 12);
    close(fence);
    return result == 1 && (p.revents & POLLIN) != 0 && (p.revents & (POLLERR | POLLNVAL)) == 0;
}
}

extern "C" void jm_oh_xcomponent_surface(uint64_t id, void* raw)
{
    if (!id) { return; }
    std::lock_guard lock(gWindowsLock);
    if (raw) { gWindows[id] = static_cast<OHNativeWindow*>(raw); }
    else { gWindows.erase(id); }
}

extern "C" void* jm_oh_surface_open(uint64_t surfaceId)
{
    if (!surfaceId) { return nullptr; }
    auto* target = new (std::nothrow) Surface;
    if (!target) { return nullptr; }
    {
        std::lock_guard lock(gWindowsLock);
        if (auto found = gWindows.find(surfaceId); found != gWindows.end() &&
            OH_NativeWindow_NativeObjectReference(found->second) == 0) {
            target->borrowed = true;
            target->window = found->second;
        }
    }
    auto result = target->borrowed ? 0 : OH_NativeWindow_CreateNativeWindowFromSurfaceId(surfaceId, &target->window);
    if (result == 0 && target->window) {
        result = OH_NativeWindow_NativeWindowHandleOpt(target->window, SET_FORMAT,
            static_cast<int32_t>(NATIVEBUFFER_PIXEL_FMT_RGBA_8888));
    }
    if (result == 0 && target->window) {
        result = OH_NativeWindow_NativeWindowHandleOpt(target->window, SET_USAGE,
            static_cast<uint64_t>(NATIVEBUFFER_USAGE_CPU_WRITE | NATIVEBUFFER_USAGE_CPU_READ |
                                  NATIVEBUFFER_USAGE_MEM_DMA));
    }
    if (result != 0 || !target->window) {
        delete target;
        return nullptr;
    }
    return target;
}

extern "C" int32_t jm_oh_surface_acquire(void* window, uint32_t width, uint32_t height, JmMapping* out)
{
    auto* target = static_cast<Surface*>(window);
    if (!target || !out || !width || !height || width > 8192 || height > 8192 ||
        uint64_t(width) * height > 48 * 1024 * 1024 || target->active) {
        return kInvalid;
    }
    *out = {};
    if (width != target->width || height != target->height) {
        const auto configured = OH_NativeWindow_NativeWindowHandleOpt(target->window,
            SET_BUFFER_GEOMETRY, static_cast<int32_t>(width), static_cast<int32_t>(height));
        if (configured != 0) { return configured; }
        target->width = width;
        target->height = height;
    }

    int fence = -1;
    const auto status = OH_NativeWindow_NativeWindowRequestBuffer(target->window, &target->active, &fence);
    if (status != 0 || !target->active) {
        if (fence >= 0) { close(fence); }
        if (target->active) { target->Finish(false); }
        return status == 0 ? kInvalid : status;
    }
    if (!WaitAndCloseFence(fence)) {
        target->Finish(false);
        return kFenceNotReady;
    }

    OH_NativeBuffer* backing = nullptr;
    if (OH_NativeBuffer_FromNativeWindowBuffer(target->active, &backing) != 0 || !backing) {
        target->Finish(false);
        return kInvalid;
    }
    void* map = nullptr;
    OH_NativeBuffer_Config config{};
    const auto mapResult = OH_NativeBuffer_MapAndGetConfig(backing, &map, &config);
    if (mapResult != 0) {
        target->Finish(false);
        return mapResult;
    }
    target->mapped = backing;
    // Official API reports byte stride. Reject a buffer from the previous shape.
    const auto* handle = OH_NativeWindow_GetBufferHandleFromNative(target->active);
    const auto bytes = config.stride > 0 ? size_t(config.stride) * height : 0;
    if (!map || !handle || handle->size <= 0 || bytes > static_cast<size_t>(handle->size) ||
        config.width != static_cast<int32_t>(width) || config.height != static_cast<int32_t>(height) ||
        config.format != NATIVEBUFFER_PIXEL_FMT_RGBA_8888 || config.stride < static_cast<int32_t>(width * 4)) {
        target->Finish(false);
        return kStaleBuffer;
    }
    *out = {static_cast<uint8_t*>(map), bytes, static_cast<size_t>(config.stride), width, height};
    return 0;
}

extern "C" int32_t jm_oh_surface_finish(void* window, bool present)
{
    auto* target = static_cast<Surface*>(window);
    return target ? target->Finish(present) : kInvalid;
}

extern "C" void jm_oh_surface_close(void* window)
{
    delete static_cast<Surface*>(window);
}
