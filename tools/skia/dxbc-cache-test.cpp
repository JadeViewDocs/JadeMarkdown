#include "include/gpu/ganesh/d3d/GrD3DTypes.h"
#include "src/sksl/SkSLProgramKind.h"
#include <d3dcompiler.h>

#include "JadeD3DDxbcCache.h"

int main() {
    using SkSL::ProgramKind;
    constexpr auto vs = ProgramKind::kVertex;
    constexpr auto ps = ProgramKind::kFragment;
    jade_skia::DxbcCache cache;
    gr_cp<ID3DBlob> tinyBlob;
    if (FAILED(D3DCreateBlob(128, &tinyBlob))) {
        return 1;
    }
    cache.store("shader-0", vs, 8, tinyBlob);
    if (cache.find("shader-0", vs, 8).get() != tinyBlob.get() ||
        cache.find("shader-0", ps, 8) || cache.find("shader-0", vs, 9) ||
        cache.find("shader-1", vs, 8)) {
        return 2;
    }
    for (int i = 1; i < 32; ++i) {
        cache.store("shader-" + std::to_string(i), vs, 8, tinyBlob);
    }
    if (!cache.find("shader-0", vs, 8)) {
        return 3;
    }
    cache.store("shader-32", vs, 8, tinyBlob);
    if (cache.count() != 32 || !cache.find("shader-0", vs, 8) ||
        cache.find("shader-1", vs, 8)) {
        return 4;
    }

    jade_skia::DxbcCache bounded;
    gr_cp<ID3DBlob> large;
    if (FAILED(D3DCreateBlob(60 * 1024, &large))) {
        return 5;
    }
    bounded.store(std::string(64 * 1024, 'x'), vs, 8, tinyBlob);
    if (bounded.count() != 0) {
        return 6;
    }
    for (int i = 0; i < 15; ++i) {
        bounded.store("large-" + std::to_string(i), vs, 8, large);
    }
    if (bounded.bytes() > 512 * 1024 || bounded.count() > 8 ||
        bounded.find("large-0", vs, 8) || !bounded.find("large-14", vs, 8)) {
        return 7;
    }
}
