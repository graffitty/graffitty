// Keep a capture library local to the fixture, including when loaded via a symlink.
#pragma once
#include <dlfcn.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static void detach_capture_library(void) {
    const char *value = getenv("DYLD_INSERT_LIBRARIES");
    Dl_info image;
    struct stat own;
    if (!value || !dladdr((const void *)&detach_capture_library, &image)
        || !image.dli_fname || stat(image.dli_fname, &own)) return;

    char *entries = strdup(value);
    if (!entries) return;
    char *cursor = entries, *out = entries, *entry;
    while ((entry = strsep(&cursor, ":"))) {
        struct stat candidate;
        if (!*entry || (!stat(entry, &candidate) && candidate.st_dev == own.st_dev
                        && candidate.st_ino == own.st_ino)) continue;
        if (out != entries) *out++ = ':';
        size_t length = strlen(entry);
        memmove(out, entry, length);
        out += length;
    }
    *out = 0;
    if (out == entries) unsetenv("DYLD_INSERT_LIBRARIES");
    else setenv("DYLD_INSERT_LIBRARIES", entries, 1);
    free(entries);
}
