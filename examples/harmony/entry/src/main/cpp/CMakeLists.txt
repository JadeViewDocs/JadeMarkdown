cmake_minimum_required(VERSION 3.16)
project(JadeMarkdownHarmony LANGUAGES CXX)

# DevEco's externalNativeOptions still targets this App-local file.
get_filename_component(JM_REPO_ROOT "${CMAKE_CURRENT_LIST_DIR}/../../../../../.." ABSOLUTE)
set(JM_HARMONY_PREVIEW_PNG "${CMAKE_CURRENT_LIST_DIR}/../resources/rawfile/jade-preview.png")
include("${JM_REPO_ROOT}/platform/harmony/cpp/JadeMarkdownHarmony.cmake")
