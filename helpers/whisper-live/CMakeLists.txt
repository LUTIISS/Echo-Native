# Builds whisper-live, and whisper-cli with it, from the sources in WHISPER_SOURCE. See packaging/tools.sh.
cmake_minimum_required(VERSION 3.19)
project(whisper-live C CXX)

set(WHISPER_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_SERVER OFF CACHE BOOL "" FORCE)
set(WHISPER_BUILD_EXAMPLES ON CACHE BOOL "" FORCE)
set(BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
set(CMAKE_RUNTIME_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/bin)
add_subdirectory(${WHISPER_SOURCE} whisper)

add_executable(whisper-live main.cpp)
target_compile_features(whisper-live PRIVATE cxx_std_17)
target_link_libraries(whisper-live PRIVATE whisper)

if(WIN32)
    # Windows hands over the arguments in its own code page, and whisper.cpp reads the path of a model as UTF-8. A
    # folder with Russian letters in its name made whisper-cli crash, so the manifest asks Windows for UTF-8.
    target_sources(whisper-cli PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/utf8.manifest)
    if(GGML_VULKAN)
        target_sources(whisper-cli PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/vulkan.c)
        target_sources(whisper-live PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/vulkan.c)
    endif()
endif()
