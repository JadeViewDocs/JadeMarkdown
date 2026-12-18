#ifndef JADEMARKDOWN_READER_ACCESSIBILITY_WIRE_H
#define JADEMARKDOWN_READER_ACCESSIBILITY_WIRE_H

#include <cstddef>
#include <cstdint>

// ABI passed synchronously by the Rust worker; the UI queue must own its
// bounded copy before returning. Nothing in this wire refers to an Arc/Skia object.
extern "C" {
struct JmA11yKey {
    uint64_t block;
    uint64_t part;
    uint64_t fragment;
};
enum JmA11yFlags : uint32_t {
    JmA11yHasParent = 1U << 0,
    JmA11yHasRect = 1U << 1,
    JmA11yHasOrdinal = 1U << 2,
    JmA11yTableHeader = 1U << 3,
};
struct JmA11yContext {
    uint64_t ordinal;
    uint32_t listDepth;
    uint32_t row;
    uint32_t column;
    uint32_t rows;
    uint32_t columns;
    uint32_t quoteDepth;
    uint32_t positionInSet;
    uint32_t setSize;
};
struct JmA11yNode {
    JmA11yKey key;
    JmA11yKey parent;
    const uint8_t* label;
    size_t labelLength;
    int32_t rect[4];
    uint32_t flags; // JmA11yFlags
    uint8_t role;
    uint8_t headingLevel;
    int8_t checked; // -1: not applicable; 0/1: read-only task state
    uint8_t action;
    JmA11yContext context;
};
enum JmA11yWindowFlags : uint32_t {
    JmA11yContinueBefore = 1U << 0,
    JmA11yContinueAfter = 1U << 1,
    JmA11yHasFocusTarget = 1U << 2,
    JmA11yScrolled = 1U << 3,
};
struct JmA11yWindow {
    uint64_t document;
    uint64_t subscription;
    uint64_t focusSequence; // 0=no response; otherwise an explicit reveal completion
    JmA11yKey requestedFocus;
    const JmA11yNode* nodes;
    size_t count;
    int32_t width;
    int32_t height;
    uint32_t flags; // JmA11yWindowFlags
};
}
static_assert(sizeof(JmA11yKey) == 24);
static_assert(sizeof(JmA11yContext) == 40);
static_assert(sizeof(JmA11yNode) == 128);
static_assert(sizeof(JmA11yWindow) == 80);

#endif
