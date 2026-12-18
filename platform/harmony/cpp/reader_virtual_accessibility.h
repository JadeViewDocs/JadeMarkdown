#ifndef JADEMARKDOWN_READER_VIRTUAL_ACCESSIBILITY_H
#define JADEMARKDOWN_READER_VIRTUAL_ACCESSIBILITY_H

#include "reader_accessibility_wire.h"
#include <algorithm>
#include <array>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace jade::a11y {
// Caller owns the Port's lock. This is an ArkTS transport, not an ArkUI
// provider: the native system discovers the virtual builder on the scene.
class VirtualWindow {
public:
    bool Enabled() const { return (lease_ & 1U) != 0; }
    uint64_t Lease() const { return lease_; }
    uint64_t Document() const { return document_; }
    bool SetEnabled(bool enabled)
    {
        if (enabled == Enabled()) { return false; }
        ++lease_;
        Reset();
        return true;
    }

    void SetDocument(uint64_t document) { document_ = document; Reset(); }

    bool Accept(const JmA11yWindow& raw)
    {
        if (!Enabled() || raw.subscription != lease_ || raw.document != document_ ||
            raw.count > kMaxNodes || (raw.count && !raw.nodes)) { return false; }
        std::vector<Row> next;
        next.reserve(raw.count);
        const auto indexEnd = byKey_.begin() + current_.size();
        for (size_t i = 0; i < raw.count; ++i) {
            const auto& n = raw.nodes[i];
            if (!(n.flags & JmA11yHasRect) || n.rect[0] >= n.rect[2] || n.rect[1] >= n.rect[3] ||
                n.labelLength > 4096 || (n.labelLength && !n.label) ||
                (!n.labelLength && n.role != kTable && n.role != kTableCell && n.role != kTask)) { continue; }
            const auto* label = n.labelLength ? reinterpret_cast<const char*>(n.label) : "";
            const std::string_view text(label, n.labelLength);
            const auto previous = std::lower_bound(byKey_.begin(), indexEnd, n.key,
                [&](size_t index, JmA11yKey key) { return Less(current_[index].key, key); });
            std::shared_ptr<const std::string> name;
            if (previous != indexEnd && Same(current_[*previous].key, n.key) &&
                *current_[*previous].name == text) {
                name = current_[*previous].name;
            } else {
                if (text.find('\0') != std::string_view::npos) { continue; }
                name = std::make_shared<const std::string>(text);
            }
            // A CodeBlock also has a shared Copy fallback for platforms
            // lacking a separate button. In this surface only the actual
            // visible CodeCopy control may run it, never the code body.
            const uint8_t action = (n.role == kLink && n.action == 1) ||
                (n.role == kCodeCopy && n.action == 2) ? n.action : 0;
            next.push_back({n.key, n.parent, {n.rect[0], n.rect[1], n.rect[2], n.rect[3]},
                n.context, n.flags, n.role, n.headingLevel, action, n.checked, std::move(name)});
        }
        const bool keysChanged = next.size() != current_.size() ||
            !std::equal(next.begin(), next.end(), current_.begin(),
                [](const Row& a, const Row& b) { return Same(a.key, b.key); });
        current_ = std::move(next); // Keep the renderer's reading order.
        if (keysChanged) {
            for (size_t i = 0; i < current_.size(); ++i) { byKey_[i] = i; }
            std::sort(byKey_.begin(), byKey_.begin() + current_.size(),
                [&](size_t a, size_t b) { return Less(current_[a].key, current_[b].key); });
        }
        const auto first = std::find_if(current_.begin(), current_.end(), Focusable);
        const auto last = std::find_if(current_.rbegin(), current_.rend(), Focusable);
        before_ = (raw.flags & JmA11yContinueBefore) && first != current_.end()
            ? std::optional<JmA11yKey>(first->key) : std::nullopt;
        after_ = (raw.flags & JmA11yContinueAfter) && last != current_.rend()
            ? std::optional<JmA11yKey>(last->key) : std::nullopt;
        if (raw.focusSequence && raw.focusSequence == pendingSequence_) {
            readySequence_ = raw.focusSequence;
            readyTarget_ = raw.flags & JmA11yHasFocusTarget
                ? std::optional<JmA11yKey>(raw.requestedFocus) : std::nullopt;
        }
        // Preserve actual scroll/focus completions across ordinary redraws until Take consumes them.
        scrolled_ |= (raw.flags & JmA11yScrolled) != 0;
        dirty_ = true;
        return true;
    }

    bool BeginReveal(uint64_t document, uint64_t lease, JmA11yKey key, bool forward, uint64_t sequence)
    {
        const auto& edge = forward ? after_ : before_;
        if (!Enabled() || document != document_ || lease != lease_ || pendingSequence_ ||
            !sequence || !edge || !Same(*edge, key)) { return false; }
        pendingSequence_ = sequence;
        return true;
    }

    bool CancelReveal(uint64_t document, uint64_t lease, uint64_t sequence)
    {
        if (document != document_ || lease != lease_ || !sequence || sequence != pendingSequence_) {
            return false;
        }
        pendingSequence_ = readySequence_ = 0;
        readyTarget_.reset();
        return true;
    }

    bool Allows(uint64_t document, uint64_t lease, JmA11yKey key, uint8_t action) const
    {
        return Enabled() && lease == lease_ && document == document_ && action > 0 && action <= 2 &&
            std::any_of(current_.begin(), current_.end(), [&](const Row& row) {
                return Same(row.key, key) && row.action == action;
            });
    }

    std::optional<std::string> Take()
    {
        if (!Enabled() || !dirty_) { return std::nullopt; }
        dirty_ = false;
        const bool changed = reset_ || current_.size() != sent_.size() ||
            !std::equal(current_.begin(), current_.end(), sent_.begin(), [](const Row& a, const Row& b) {
                return SameSemantics(a, b);
            });
        if (!changed && !readySequence_ && !scrolled_ && SameOptional(before_, sentBefore_) &&
            SameOptional(after_, sentAfter_) &&
            std::equal(current_.begin(), current_.end(), sent_.begin(),
                [](const Row& a, const Row& b) { return a.rect == b.rect; })) { return std::nullopt; }
        reset_ = false;
        std::string out = "{\"document\":\"" + std::to_string(document_) + "\",\"lease\":\"" +
            std::to_string(lease_) + "\",\"replace\":" + (changed ? "true" : "false") + ",\"items\":[";
        if (changed) {
            for (size_t i = 0; i < current_.size(); ++i) {
                if (i) { out += ','; }
                const auto& row = current_[i];
                out += "{\"block\":\"" + std::to_string(row.key.block) + "\",\"part\":\"" +
                    std::to_string(row.key.part) + "\",\"fragment\":\"" + std::to_string(row.key.fragment) +
                    "\",\"role\":" + std::to_string(row.role) +
                    ",\"heading\":" + std::to_string(row.heading) +
                    ",\"action\":" + std::to_string(row.action) +
                    ",\"checked\":" + std::to_string(row.checked) + ",\"label\":";
                Quote(out, *row.name);
                AppendContext(out, row);
                out += '}';
            }
        }
        out += "],\"rects\":[";
        for (size_t i = 0; i < current_.size(); ++i) {
            if (i) { out += ','; }
            const auto& r = current_[i].rect;
            out += '[' + std::to_string(r[0]) + ',' + std::to_string(r[1]) + ',' +
                std::to_string(r[2]) + ',' + std::to_string(r[3]) + ']';
        }
        out += ']';
        AppendKey(out, "before", before_);
        AppendKey(out, "after", after_);
        if (scrolled_) {
            out += ",\"scrolled\":true";
            scrolled_ = false;
        }
        if (readySequence_) {
            out += ",\"focusSequence\":\"" + std::to_string(readySequence_) + '"';
            if (readyTarget_ && std::any_of(current_.begin(), current_.end(), [&](const Row& row) {
                return Focusable(row) && Same(row.key, *readyTarget_);
            })) { AppendKey(out, "focus", readyTarget_); }
            pendingSequence_ = readySequence_ = 0;
            readyTarget_.reset();
        }
        out += '}';
        sentBefore_ = before_;
        sentAfter_ = after_;
        sent_ = current_; // copies references to labels, not their bytes
        return out;
    }

private:
    static constexpr size_t kMaxNodes = 128;
    static constexpr uint8_t kLink = 2, kCodeCopy = 3, kTable = 6, kTableCell = 7, kTask = 8;

    struct Row {
        JmA11yKey key, parent;
        std::array<int32_t, 4> rect;
        JmA11yContext context;
        uint32_t flags;
        uint8_t role, heading, action;
        int8_t checked;
        std::shared_ptr<const std::string> name;
    };
    static bool Less(JmA11yKey a, JmA11yKey b)
    {
        if (a.block != b.block) { return a.block < b.block; }
        return a.part != b.part ? a.part < b.part : a.fragment < b.fragment;
    }
    static bool Same(JmA11yKey a, JmA11yKey b)
    {
        return a.block == b.block && a.part == b.part && a.fragment == b.fragment;
    }
    static bool Focusable(const Row& row)
    {
        return row.role != kTable && (row.role == kTask || row.role == kTableCell ||
            row.name->find_first_not_of(" \t\r\n") != std::string::npos);
    }
    static bool SameOptional(const std::optional<JmA11yKey>& a, const std::optional<JmA11yKey>& b)
    {
        return a.has_value() == b.has_value() && (!a || Same(*a, *b));
    }
    static void AppendKey(std::string& out, const char* name, const std::optional<JmA11yKey>& key)
    {
        if (!key) { return; }
        out += ",\"";
        out += name;
        out += "Block\":\"" + std::to_string(key->block) + "\",\"";
        out += name;
        out += "Part\":\"" + std::to_string(key->part) + "\",\"";
        out += name;
        out += "Fragment\":\"" + std::to_string(key->fragment) + '"';
    }
    static bool SameSemantics(const Row& a, const Row& b)
    {
        return Same(a.key, b.key) && a.flags == b.flags &&
            (!(a.flags & JmA11yHasParent) || Same(a.parent, b.parent)) &&
            a.role == b.role && a.heading == b.heading && a.action == b.action && a.checked == b.checked &&
            a.context.ordinal == b.context.ordinal && a.context.listDepth == b.context.listDepth &&
            a.context.row == b.context.row && a.context.column == b.context.column &&
            a.context.rows == b.context.rows && a.context.columns == b.context.columns &&
            a.context.quoteDepth == b.context.quoteDepth &&
            a.context.positionInSet == b.context.positionInSet && a.context.setSize == b.context.setSize &&
            (a.name == b.name || *a.name == *b.name);
    }
    static void AppendContext(std::string& out, const Row& row)
    {
        if (row.flags & JmA11yHasParent) {
            out += ",\"parentBlock\":\"" + std::to_string(row.parent.block) +
                "\",\"parentPart\":\"" + std::to_string(row.parent.part) + '"';
        }
        if (row.context.listDepth) { out += ",\"listDepth\":" + std::to_string(row.context.listDepth); }
        if (row.context.quoteDepth) { out += ",\"quoteDepth\":" + std::to_string(row.context.quoteDepth); }
        if (row.context.positionInSet) {
            out += ",\"positionInSet\":" + std::to_string(row.context.positionInSet);
        }
        if (row.context.setSize) { out += ",\"setSize\":" + std::to_string(row.context.setSize); }
        if (row.flags & JmA11yHasOrdinal) {
            // Keep u64 source numbers exact through JavaScript.
            out += ",\"listOrdinal\":\"" + std::to_string(row.context.ordinal) + '"';
        }
        if (row.role == kTable) {
            out += ",\"tableRows\":" + std::to_string(row.context.rows) +
                ",\"tableColumns\":" + std::to_string(row.context.columns);
        } else if (row.role == kTableCell) {
            out += ",\"cellRow\":" + std::to_string(row.context.row) +
                ",\"cellColumn\":" + std::to_string(row.context.column) +
                ",\"cellHeader\":" + ((row.flags & JmA11yTableHeader) ? "true" : "false");
        }
    }
    static void Quote(std::string& out, std::string_view value)
    {
        out += '"';
        constexpr char hex[] = "0123456789abcdef";
        for (unsigned char c : value) {
            if (c == '"' || c == '\\') { out += '\\'; out += static_cast<char>(c); }
            else if (c < 32) { out += "\\u00"; out += hex[c >> 4]; out += hex[c & 15U]; }
            else { out += static_cast<char>(c); }
        }
        out += '"';
    }
    void Reset()
    {
        current_.clear();
        sent_.clear();
        before_.reset(); after_.reset(); sentBefore_.reset(); sentAfter_.reset();
        pendingSequence_ = readySequence_ = 0;
        readyTarget_.reset();
        reset_ = true;
        dirty_ = true;
        scrolled_ = false;
    }
    uint64_t document_ = 0, lease_ = 0;
    bool dirty_ = false, reset_ = false, scrolled_ = false;
    std::vector<Row> current_, sent_;
    std::optional<JmA11yKey> before_, after_, sentBefore_, sentAfter_, readyTarget_;
    uint64_t pendingSequence_ = 0, readySequence_ = 0;
    // Semantic reading order need not be sorted by opaque source key.
    std::array<size_t, kMaxNodes> byKey_{};
};
}
#endif
