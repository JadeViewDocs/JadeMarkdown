if(OHOS_ARCH STREQUAL "arm64-v8a")
    set(JM_RUST_TARGET aarch64-unknown-linux-ohos)
elseif(OHOS_ARCH STREQUAL "x86_64")
    set(JM_RUST_TARGET x86_64-unknown-linux-ohos)
else()
    message(FATAL_ERROR "JadeMarkdown supports arm64-v8a and x86_64")
endif()

# Do not silently fall back to downloading/building Skia on opening the HAP
# in DevEco. Its isolated official-SDK cache is an explicit prerequisite.
if(NOT DEFINED ENV{SKIA_SOURCE_DIR} OR NOT EXISTS "$ENV{SKIA_SOURCE_DIR}/BUILD.gn")
    message(FATAL_ERROR "Set the verified isolated m159.1 SKIA_SOURCE_DIR; see examples/harmony/README.md")
endif()

find_program(JM_CARGO cargo HINTS "$ENV{USERPROFILE}/.cargo/bin" "$ENV{HOME}/.cargo/bin" REQUIRED)
get_filename_component(JM_HARMONY "${CMAKE_CURRENT_LIST_DIR}/.." ABSOLUTE)
get_filename_component(JM_NDK "${CMAKE_SYSROOT}/.." ABSOLUTE)
set(JM_RUST "${JM_HARMONY}/native")
set(JM_RUST_FEATURE_ARGS)
set(JM_RUST_ENV_ARGS)
set(JM_RUST_EXTRA_DEPENDS)
if(DEFINED JM_HARMONY_PREVIEW_PNG)
    get_filename_component(JM_HARMONY_PREVIEW_PNG "${JM_HARMONY_PREVIEW_PNG}" ABSOLUTE)
    if(NOT EXISTS "${JM_HARMONY_PREVIEW_PNG}")
        message(FATAL_ERROR "Missing Harmony example preview image: ${JM_HARMONY_PREVIEW_PNG}")
    endif()
    list(APPEND JM_RUST_FEATURE_ARGS --features example-preview)
    list(APPEND JM_RUST_ENV_ARGS "JADE_HARMONY_PREVIEW_PNG=${JM_HARMONY_PREVIEW_PNG}")
    list(APPEND JM_RUST_EXTRA_DEPENDS "${JM_HARMONY_PREVIEW_PNG}")
endif()
if(DEFINED ENV{JADE_OHOS_CARGO_CACHE})
    file(TO_CMAKE_PATH "$ENV{JADE_OHOS_CARGO_CACHE}" JM_CARGO_OUT)
else()
    set(JM_CARGO_OUT "${CMAKE_CURRENT_BINARY_DIR}/cargo")
endif()
set(JM_ARCHIVE "${JM_CARGO_OUT}/${JM_RUST_TARGET}/release/libjade_markdown_harmony.a")
# rust-skia's generic FreeType directory is /usr/share/fonts; HarmonyOS uses
# /system/fonts. Give the target C++ bindings the same path on clean rebuilds.
string(REPLACE "-" "_" JM_TARGET_ENV "${JM_RUST_TARGET}")
set(JM_TARGET_CXXFLAGS "CXXFLAGS_${JM_TARGET_ENV}")
set(JM_OHOS_CXXFLAGS "$ENV{${JM_TARGET_CXXFLAGS}}")
# cc-rs shell-parses the flags below; keep the literal quotes around the C string.
set(JM_SYSTEM_FONT_FLAG [=[-DSK_FONT_FILE_PREFIX='"/system/fonts/"']=])
if(NOT JM_OHOS_CXXFLAGS MATCHES "(^|[ \t])-DSK_FONT_FILE_PREFIX=")
    string(APPEND JM_OHOS_CXXFLAGS " ${JM_SYSTEM_FONT_FLAG}")
endif()
string(STRIP "${JM_OHOS_CXXFLAGS}" JM_OHOS_CXXFLAGS)
file(GLOB JM_HOST CONFIGURE_DEPENDS "${JM_RUST}/src/*.rs")
# Cargo tracks the transitive crate content. An always-scheduled custom target
# delegates incremental work to Cargo instead of comparing one partial glob.
add_custom_target(jademd_rust
    COMMAND "${CMAKE_COMMAND}" -E env "ohos_sdk_native=${JM_NDK}" "${JM_TARGET_CXXFLAGS}=${JM_OHOS_CXXFLAGS}" "CC_SHELL_ESCAPED_FLAGS=1" ${JM_RUST_ENV_ARGS}
            "${JM_CARGO}" build --locked --offline --manifest-path "${JM_RUST}/Cargo.toml"
            --release --target "${JM_RUST_TARGET}" --target-dir "${JM_CARGO_OUT}" ${JM_RUST_FEATURE_ARGS}
    BYPRODUCTS "${JM_ARCHIVE}"
    DEPENDS ${JM_HOST} ${JM_RUST_EXTRA_DEPENDS} "${JM_RUST}/Cargo.toml" "${JM_RUST}/Cargo.lock"
    COMMENT "Building JadeMarkdown with the isolated CPU Skia cache for ${JM_RUST_TARGET}"
    VERBATIM)

add_library(jademarkdown SHARED
    "${CMAKE_CURRENT_LIST_DIR}/reader_napi.cpp"
    "${CMAKE_CURRENT_LIST_DIR}/reader_accessibility.cpp"
    "${CMAKE_CURRENT_LIST_DIR}/surface.cpp")
target_compile_features(jademarkdown PRIVATE cxx_std_20)
target_compile_options(jademarkdown PRIVATE -fexceptions)
add_dependencies(jademarkdown jademd_rust)
target_link_libraries(jademarkdown PRIVATE "${JM_ARCHIVE}"
    libace_napi.z.so libace_ndk.z.so libnative_window.so libnative_buffer.so dl m)

# Debug traces identify failed hand-offs without logging any document text.
target_compile_definitions(jademarkdown PRIVATE $<$<CONFIG:Debug>:JADE_A11Y_TRACE>)
target_link_libraries(jademarkdown PRIVATE $<$<CONFIG:Debug>:libhilog_ndk.z.so>)
