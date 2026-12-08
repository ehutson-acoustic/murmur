// C interface of murmur-core (core/src/ffi.rs). Keep the two in step.
// Strings returned by murmur_* must be released with murmur_free_string.
#pragma once
#include <stdbool.h>
#include <stdint.h>

typedef void (*murmur_event_cb)(const char *json, void *ctx);

// Starts the engine; events arrive as JSON on arbitrary threads.
// Returns NULL on success, or an error message.
char *murmur_start(murmur_event_cb callback, void *ctx);

void murmur_begin_recording(const char *app_name);
void murmur_begin_command(const char *app_name);      // voice command on the selection
void murmur_end_recording(void);
void murmur_cancel_recording(void);

char *murmur_get_config(void);
char *murmur_set_config(const char *config_json);   // NULL on success
char *murmur_default_cleanup_prompt(void);

// Optional Anthropic API key, kept in the Keychain (never in the config, never returned).
char *murmur_api_key_set(const char *key);           // NULL on success
char *murmur_api_key_clear(void);                    // NULL on success
bool murmur_api_key_present(void);

char *murmur_history(uint32_t limit);                // JSON array, newest first
void murmur_reclean(uint64_t id);                    // result arrives as a "recleaned" event
void murmur_delete_history(uint64_t id);
void murmur_clear_history(void);

char *murmur_list_models(void);                      // JSON array
void murmur_download_model(const char *name);
char *murmur_list_input_devices(void);               // JSON array of names

char *murmur_paste_text(const char *text);           // NULL on success
char *murmur_data_dir(void);
char *murmur_log_path(void);
void murmur_log(const char *message);
void murmur_free_string(char *s);
