#include <stddef.h>
#include <errno.h>
#include <poll.h>

#ifdef RWG_HAVE_GIO
#include <gio/gio.h>
// GLib can define g_free(mem) as a macro. Call the loaded symbol via api.g_free.
#undef g_free

#define RWG_LIBRARY "libgio-2.0.so.0"
#define RWG_SYMBOLS(F) F(g_bus_get_sync) \
    F(g_dbus_connection_call_sync) \
    F(g_free) \
    F(g_main_context_acquire) \
    F(g_main_context_check) \
    F(g_main_context_dispatch) \
    F(g_main_context_new) \
    F(g_main_context_pop_thread_default) \
    F(g_main_context_prepare) \
    F(g_main_context_push_thread_default) \
    F(g_main_context_query) \
    F(g_main_context_release) \
    F(g_main_context_unref) \
    F(g_malloc0) \
    F(g_malloc_n) \
    F(g_markup_escape_text) \
    F(g_object_unref) \
    F(g_poll) \
    F(g_settings_get_boolean) \
    F(g_settings_get_int) \
    F(g_settings_get_string) \
    F(g_settings_new_full) \
    F(g_settings_schema_has_key) \
    F(g_settings_schema_source_get_default) \
    F(g_settings_schema_source_lookup) \
    F(g_settings_schema_unref) \
    F(g_signal_connect_data) \
    F(g_signal_handler_disconnect) \
    F(g_strcmp0) \
    F(g_variant_get) \
    F(g_variant_new) \
    F(g_variant_unref)
#include "optional.h"

// Only the private GSettings subscription is dispatched by our event loop.
// Never iterate an embedding application's default GLib context.
typedef struct {
    GMainContext *context;
    GSettings *prefs;
    GSettingsSchema *schema;
    gulong handler;
    gboolean changed;
} Settings;

static void changed(GSettings *prefs, const char *key, Settings *s) {
    s->changed = TRUE;
}

Settings *rwg_settings_new(void) {
    if (!available())
        return NULL;
    GSettingsSchemaSource *source = api.g_settings_schema_source_get_default();
    if (!source)
        return NULL;
    GSettingsSchema *schema =
        api.g_settings_schema_source_lookup(source, "org.gnome.desktop.interface", TRUE);
    if (!schema)
        return NULL;
    Settings *s = api.g_malloc0(sizeof(Settings));
    s->schema = schema;
    s->context = api.g_main_context_new();
    api.g_main_context_push_thread_default(s->context);
    s->prefs = api.g_settings_new_full(schema, NULL, NULL);
    s->handler = api.g_signal_connect_data(s->prefs, "changed", G_CALLBACK(changed), s, NULL, 0);
    api.g_main_context_pop_thread_default(s->context);
    return s;
}

void rwg_settings_drop(Settings *s) {
    if (!s)
        return;
    api.g_signal_handler_disconnect(s->prefs, s->handler);
    api.g_object_unref(s->prefs);
    api.g_settings_schema_unref(s->schema);
    api.g_main_context_unref(s->context);
    api.g_free(s);
}

void rwg_settings_read(Settings *s, int *dark, int *motion, int *blink) {
    if (!s)
        return;
    s->changed = FALSE;
    GSettingsSchema *schema = s->schema;
    GSettings *prefs = s->prefs;
    if (api.g_settings_schema_has_key(schema, "color-scheme")) {
        char *mode = api.g_settings_get_string(prefs, "color-scheme");
        *dark = !api.g_strcmp0(mode, "prefer-dark");
        api.g_free(mode);
    }
    if (api.g_settings_schema_has_key(schema, "enable-animations"))
        *motion = api.g_settings_get_boolean(prefs, "enable-animations");
    if (api.g_settings_schema_has_key(schema, "cursor-blink") &&
        api.g_settings_schema_has_key(schema, "cursor-blink-time"))
        *blink = api.g_settings_get_boolean(prefs, "cursor-blink")
                     ? api.g_settings_get_int(prefs, "cursor-blink-time") / 2
                     : 0;
}

// Merge GLib's descriptors and deadline with the X socket and engine waker.
// The usual case is one context wakeup descriptor, with no allocation.
int rwg_settings_poll(Settings *s, struct pollfd *host, int timeout) {
    if (!s)
        return poll(host, 2, timeout) < 0 ? -1 : 0;
    GMainContext *ctx = s->context;
    int priority, delay;
    GPollFD stack[8], *fds = stack;
    api.g_main_context_acquire(ctx);
    api.g_main_context_prepare(ctx, &priority);
    int capacity = G_N_ELEMENTS(stack) - 2;
    int n;
    while ((n = api.g_main_context_query(ctx, priority, &delay, fds, capacity)) > capacity) {
        if (fds != stack)
            api.g_free(fds);
        capacity = n;
        fds = api.g_malloc_n(n + 2, sizeof(GPollFD));
    }
    if (delay >= 0)
        timeout = MIN(timeout, delay);
    for (int i = 0; i < 2; i++)
        fds[n + i] = (GPollFD){host[i].fd, host[i].events, 0};
    int rc = api.g_poll(fds, n + 2, timeout);
    int saved = errno;
    for (int i = 0; i < 2; i++)
        host[i].revents = fds[n + i].revents;
    if (rc >= 0 && api.g_main_context_check(ctx, priority, fds, n))
        api.g_main_context_dispatch(ctx);
    api.g_main_context_release(ctx);
    if (fds != stack)
        api.g_free(fds);
    errno = saved;
    return rc < 0 ? -1 : s->changed;
}

// Use a plain body even on servers which enable markup by default.
unsigned rwg_desktop_notify(const char *app, const char *title, const char *body) {
    if (!available())
        return 0;
    GDBusConnection *bus = api.g_bus_get_sync(G_BUS_TYPE_SESSION, NULL, NULL);
    if (!bus)
        return 0;
    char *escaped = api.g_markup_escape_text(body, -1);
    GVariant *result = api.g_dbus_connection_call_sync(
        bus, "org.freedesktop.Notifications", "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications", "Notify",
        api.g_variant_new("(susssasa{sv}i)", app, 0u, "", title, escaped, NULL, NULL, -1),
        (const GVariantType *)"(u)", G_DBUS_CALL_FLAGS_NONE, 3000, NULL, NULL);
    unsigned id = 0;
    api.g_free(escaped);
    api.g_object_unref(bus);
    if (result) {
        api.g_variant_get(result, "(u)", &id);
        api.g_variant_unref(result);
    }
    return id;
}
#else
// Without development headers the host keeps its built-in preferences.
void *rwg_settings_new(void) { return NULL; }
void rwg_settings_drop(void *s) {}
void rwg_settings_read(void *s, int *dark, int *motion, int *blink) {}
int rwg_settings_poll(void *s, struct pollfd *host, int timeout) {
    return poll(host, 2, timeout) < 0 ? -1 : 0;
}
unsigned rwg_desktop_notify(const char *app, const char *title, const char *body) {
    return 0;
}
#endif
