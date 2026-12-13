#ifndef EKDYS_IOS_BRIDGE_H
#define EKDYS_IOS_BRIDGE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef bool (*EkdysProfileCancelled)(void *context);
typedef void (*EkdysProfileDeliver)(void *context, bool success,
                                   const uint8_t *bytes, size_t count);

/* The caller owns both input buffers and context for the whole call.
 * Callbacks run synchronously on the calling thread. Result bytes are borrowed
 * by the callback. An absent origin has length zero. */
void ekdys_ios_server_profile(const uint8_t *profile, size_t profile_bytes,
                              const uint8_t *origin, size_t origin_bytes,
                              bool discover, void *context,
                              EkdysProfileCancelled cancelled,
                              EkdysProfileDeliver deliver);

typedef uint8_t EkdysAccountOperation;
enum {
    EKDYS_ACCOUNT_LOGIN = 0,
    EKDYS_ACCOUNT_MANAGE = 1,
    EKDYS_ACCOUNT_REGISTER = 2,
};
typedef void (*EkdysAccountFinished)(void *context, const uint8_t *error,
                                     size_t error_bytes);

/* Run on a worker thread. The binding takes ownership of the connected Unix
 * socket and closes it before the synchronous callback. The caller owns the
 * peer socket, including shutdown for cancellation. The binding buffer is
 * borrowed for the call. A successful callback has no error bytes. */
void ekdys_ios_account_run(int socket, EkdysAccountOperation operation,
                           const uint8_t *binding, size_t binding_bytes,
                           void *context, EkdysAccountFinished finished);

#endif
