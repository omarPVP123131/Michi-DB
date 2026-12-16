#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "michi.h"

static int expect_get(MichiDb* db, const char* key, const char* expected) {
    uint8_t* out = NULL;
    size_t len = 0;
    int32_t rc = michi_get(db, (const uint8_t*)key, strlen(key), &out, &len);
    if (expected == NULL) {
        return rc == MICHI_NOT_FOUND;
    }
    if (rc != MICHI_OK) {
        return 0;
    }
    int ok = (len == strlen(expected)) && (memcmp(out, expected, len) == 0);
    michi_free(out, len);
    return ok;
}

int main(int argc, char** argv) {
    const char* dir = (argc > 1) ? argv[1] : "/tmp/michi-c-client-db";
    if (michi_abi_version() != 1) {
        fprintf(stderr, "unexpected ABI version\n");
        return 1;
    }

    MichiDb* db = michi_open(dir);
    if (!db) {
        fprintf(stderr, "michi_open failed\n");
        return 2;
    }

    const char* k1 = "acct:1";
    const char* v1 = "1000";
    const char* k2 = "acct:2";
    const char* v2 = "2500";
    const char* k3 = "temp:key";
    const char* v3 = "ephemeral";

    if (michi_put(db, (const uint8_t*)k1, strlen(k1), (const uint8_t*)v1, strlen(v1)) != MICHI_OK) return 3;
    if (michi_put(db, (const uint8_t*)k2, strlen(k2), (const uint8_t*)v2, strlen(v2)) != MICHI_OK) return 4;
    if (michi_put(db, (const uint8_t*)k3, strlen(k3), (const uint8_t*)v3, strlen(v3)) != MICHI_OK) return 5;
    if (michi_delete(db, (const uint8_t*)k3, strlen(k3)) != MICHI_OK) return 6;
    if (michi_flush(db) != MICHI_OK) return 7;
    michi_close(db);

    MichiDb* reopened = michi_open(dir);
    if (!reopened) {
        fprintf(stderr, "michi_open reopen failed\n");
        return 8;
    }

    if (!expect_get(reopened, k1, v1)) return 9;
    if (!expect_get(reopened, k2, v2)) return 10;
    if (!expect_get(reopened, k3, NULL)) return 11;

    michi_close(reopened);
    printf("c_client=ok abi=1 persisted=true\n");
    return 0;
}
