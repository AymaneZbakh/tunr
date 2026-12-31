// The engine (src-tauri/src/engine.rs).
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

char *_Nullable tunr_start(void (*_Nonnull on_event)(const char *_Nonnull, const char *_Nonnull));
void tunr_free(char *_Nullable);
void tunr_call(const char *_Nonnull command, const char *_Nonnull args, void *_Nonnull context,
               void (*_Nonnull done)(void *_Nonnull, bool, const char *_Nonnull));
void tunr_image(const char *_Nonnull url, void *_Nonnull context,
                void (*_Nonnull done)(void *_Nonnull, const uint8_t *_Nullable, size_t));
