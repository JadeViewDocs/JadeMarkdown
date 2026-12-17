#pragma once
#include <cstddef>
#include <cstdint>

extern "C" {
struct JmMapping {
    uint8_t* bytes;
    size_t len;
    size_t stride;
    uint32_t width;
    uint32_t height;
};

void* jm_oh_surface_open(uint64_t surfaceId);
void jm_oh_surface_close(void* window);
int32_t jm_oh_surface_acquire(void* window, uint32_t width, uint32_t height, JmMapping* out);
int32_t jm_oh_surface_finish(void* window, bool present);
}
