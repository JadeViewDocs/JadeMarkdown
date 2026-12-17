// This cache belongs to JadeMarkdown's dedicated GPU worker, not the document.
#pragma once

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <list>
#include <string>
#include <utility>

namespace jade_skia {

class DxbcCache {
public:
    gr_cp<ID3DBlob> find(const std::string& source, SkSL::ProgramKind kind, uint32_t flags) {
        const auto found = std::find_if(fEntries.begin(), fEntries.end(), [&](const Entry& e) {
            return e.kind == kind && e.flags == flags && e.source == source;
        });
        if (found == fEntries.end()) {
            return {};
        }
        auto blob = found->blob;
        fEntries.splice(fEntries.end(), fEntries, found);
        return blob;
    }

    void store(const std::string& source, SkSL::ProgramKind kind, uint32_t flags,
               const gr_cp<ID3DBlob>& blob) {
        if (!blob || source.size() >= kEntryLimit ||
            blob->GetBufferSize() > kEntryLimit - source.size()) {
            return;
        }
        Entry entry{source, kind, flags, blob};
        const size_t bytes = entry.bytes();
        if (bytes > kEntryLimit) {
            return;
        }
        while (fEntries.size() >= kCount || fBytes + bytes > kCacheLimit) {
            fBytes -= fEntries.front().bytes();
            fEntries.pop_front();
        }
        fEntries.push_back(std::move(entry));
        fBytes += bytes;
    }

    size_t count() const { return fEntries.size(); }
    size_t bytes() const { return fBytes; }

private:
    struct Entry {
        std::string source;
        SkSL::ProgramKind kind;
        uint32_t flags;
        gr_cp<ID3DBlob> blob;

        size_t bytes() const { return source.capacity() + 1 + blob->GetBufferSize(); }
    };

    static constexpr size_t kCount = 32;
    static constexpr size_t kCacheLimit = 512 * 1024;
    static constexpr size_t kEntryLimit = 64 * 1024;
    std::list<Entry> fEntries;  // LRU first, MRU last.
    size_t fBytes = 0;
};

}  // namespace jade_skia
