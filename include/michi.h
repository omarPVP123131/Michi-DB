#ifndef MICHI_DB_H
#define MICHI_DB_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define MICHI_OK        0
#define MICHI_NOT_FOUND 1
#define MICHI_ERR_NULL  (-1)
#define MICHI_ERR_IO    (-2)
#define MICHI_ERR_UTF8  (-3)

typedef struct MichiDb MichiDb;

uint32_t michi_abi_version(void);

MichiDb* michi_open(const char* dir_path);
void     michi_close(MichiDb* db);

int32_t  michi_put(MichiDb* db, const uint8_t* key, size_t klen, const uint8_t* val, size_t vlen);
int32_t  michi_get(MichiDb* db, const uint8_t* key, size_t klen, uint8_t** out_val, size_t* out_len);
int32_t  michi_delete(MichiDb* db, const uint8_t* key, size_t klen);
int32_t  michi_flush(MichiDb* db);
void     michi_free(uint8_t* ptr, size_t len);

#ifdef __cplusplus
}
#endif

#endif /* MICHI_DB_H */
