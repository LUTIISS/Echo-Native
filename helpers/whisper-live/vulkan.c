// The functions that ggml calls in vulkan-1.dll by name. Only for Windows.
//
// Linked against that library, a program does not even start on a computer without a Vulkan driver. These look for it
// at run time instead, and ggml works on the processor when it is not there.

#include <windows.h>
#include <stdint.h>

static FARPROC find(const char * name) {
    static HMODULE library;
    if (!library) {
        library = LoadLibraryExW(L"vulkan-1.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
    return library ? GetProcAddress(library, name) : NULL;
}

void * vkGetInstanceProcAddr(void * instance, const char * name) {
    void * (*call)(void *, const char *) = (void * (*)(void *, const char *)) find("vkGetInstanceProcAddr");
    return call ? call(instance, name) : NULL;
}

void * vkGetDeviceProcAddr(void * device, const char * name) {
    void * (*call)(void *, const char *) = (void * (*)(void *, const char *)) find("vkGetDeviceProcAddr");
    return call ? call(device, name) : NULL;
}

void vkGetPhysicalDeviceFeatures2(void * device, void * features) {
    void (*call)(void *, void *) = (void (*)(void *, void *)) find("vkGetPhysicalDeviceFeatures2");
    if (call) {
        call(device, features);
    }
}

void vkCmdCopyBuffer(void * commands, uint64_t from, uint64_t to, uint32_t count, const void * regions) {
    typedef void (*copy)(void *, uint64_t, uint64_t, uint32_t, const void *);
    copy call = (copy) find("vkCmdCopyBuffer");
    if (call) {
        call(commands, from, to, count, regions);
    }
}
