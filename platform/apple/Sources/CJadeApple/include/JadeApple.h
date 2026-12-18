#ifndef JADE_APPLE_H
#define JADE_APPLE_H
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

typedef struct Reader Reader;
typedef struct { size_t block, part, fragment; } JadeKey;
typedef struct {
    JadeKey key;
    const uint8_t *label;
    size_t label_len;
    float left, top, width, height;
    uint64_t ordinal;               // 0 means not an ordered list item
    uint32_t position, set_size;    // 0 means unavailable
    uint32_t row, column;           // zero-based table coordinates
    uint8_t role;                   // 1 heading, 2 link, 3 image, 4 copy, 5 task,
                                    // 6 list item, 7 cell, 8 code title, 9 quote, 10 divider
    uint8_t level;
    int8_t checked;                 // -1 absent, 0 unchecked, 1 checked
    uint8_t action;                 // 0 none, 1 activate, 2 copy
} JadeNode;

typedef bool (*JadeNodeSink)(void *, const JadeNode *);
typedef bool (*JadeActionSink)(void *, uint8_t, const uint8_t *, size_t);

// Main thread. Swift owns document generation. Text/snapshot callbacks are
// synchronous, must not reenter Rust and must copy any retained bytes.
Reader *jade_apple_create(const char *markdown, const char *resource_root);
void jade_apple_destroy(Reader *);
bool jade_apple_draw(Reader *, float width, float height, float scale,
                     int32_t pixel_width, int32_t pixel_height, uint8_t *, size_t);
bool jade_apple_scroll(Reader *, float dy);
bool jade_apple_reveal(Reader *, JadeKey);
bool jade_apple_neighbour(Reader *, JadeKey, bool forward, JadeKey *);
void jade_apple_snapshot(Reader *, void *, JadeNodeSink);
bool jade_apple_activate(Reader *, JadeKey, uint8_t action, void *, JadeActionSink);
bool jade_apple_click(Reader *, float x, float y, void *, JadeActionSink);
#endif
