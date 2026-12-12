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

#endif
