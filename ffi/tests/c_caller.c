/* The header is C as well as C++, and a C caller can do what it asks: check the version, read an
   error, free it. */
#include "astroframe.h"

#include <stdio.h>
#include <string.h>

int main(void) {
    static const char path[] = "no/such/file";
    const af_str name = {(const uint8_t*)path, sizeof path - 1};
    af_reader* reader = NULL;
    af_error* error = NULL;
    af_str message;

    if (af_abi_version() != AF_ABI_VERSION) {
        fprintf(stderr, "the header is for another library\n");
        return 1;
    }
    if (af_reader_open(name, NULL, &reader, &error) != AF_STATUS_IO || reader || !error) {
        fprintf(stderr, "a missing file was not an AF_STATUS_IO error\n");
        return 1;
    }
    message = af_error_message(error);
    printf("%.*s\n", (int)message.len, (const char*)message.data);
    af_error_free(error);
    return 0;
}
