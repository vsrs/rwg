#include <errno.h>
#include <gio/gio.h>
#include <poll.h>

// Only the private GSettings subscription is dispatched by our event loop.
// Never iterate an embedding application's default GLib context.
typedef struct {
    GMainContext *context;
    GSettings *prefs;
    GSettingsSchema *schema;
    gboolean changed;
} Settings;

static void changed(GSettings *prefs, const char *key, Settings *s) {
    s->changed = TRUE;
}

Settings *rwg_settings_new(void) {
    GSettingsSchemaSource *source = g_settings_schema_source_get_default();
    if (!source)
        return NULL;
    GSettingsSchema *schema =
        g_settings_schema_source_lookup(source, "org.gnome.desktop.interface", TRUE);
    if (!schema)
        return NULL;
    Settings *s = g_new0(Settings, 1);
    s->schema = schema;
    s->context = g_main_context_new();
    g_main_context_push_thread_default(s->context);
    s->prefs = g_settings_new_full(schema, NULL, NULL);
    g_signal_connect(s->prefs, "changed", G_CALLBACK(changed), s);
    g_main_context_pop_thread_default(s->context);
    return s;
}

void rwg_settings_drop(Settings *s) {
    if (!s)
        return;
    g_signal_handlers_disconnect_by_data(s->prefs, s);
    g_object_unref(s->prefs);
    g_settings_schema_unref(s->schema);
    g_main_context_unref(s->context);
    g_free(s);
}

void rwg_settings_read(Settings *s, int *dark, int *motion, int *blink) {
    if (!s)
        return;
    s->changed = FALSE;
    GSettingsSchema *schema = s->schema;
    GSettings *prefs = s->prefs;
    if (g_settings_schema_has_key(schema, "color-scheme")) {
        g_autofree char *mode = g_settings_get_string(prefs, "color-scheme");
        *dark = !g_strcmp0(mode, "prefer-dark");
    }
    if (g_settings_schema_has_key(schema, "enable-animations"))
        *motion = g_settings_get_boolean(prefs, "enable-animations");
    if (g_settings_schema_has_key(schema, "cursor-blink") &&
        g_settings_schema_has_key(schema, "cursor-blink-time"))
        *blink = g_settings_get_boolean(prefs, "cursor-blink")
                     ? g_settings_get_int(prefs, "cursor-blink-time") / 2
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
    g_main_context_acquire(ctx);
    g_main_context_prepare(ctx, &priority);
    int capacity = G_N_ELEMENTS(stack) - 2;
    int n;
    while ((n = g_main_context_query(ctx, priority, &delay, fds, capacity)) > capacity) {
        if (fds != stack)
            g_free(fds);
        capacity = n;
        fds = g_new(GPollFD, n + 2);
    }
    if (delay >= 0)
        timeout = MIN(timeout, delay);
    for (int i = 0; i < 2; i++)
        fds[n + i] = (GPollFD){host[i].fd, host[i].events, 0};
    int rc = g_poll(fds, n + 2, timeout);
    int saved = errno;
    for (int i = 0; i < 2; i++)
        host[i].revents = fds[n + i].revents;
    if (rc >= 0 && g_main_context_check(ctx, priority, fds, n))
        g_main_context_dispatch(ctx);
    g_main_context_release(ctx);
    if (fds != stack)
        g_free(fds);
    errno = saved;
    return rc < 0 ? -1 : s->changed;
}

// Use a plain body even on servers which enable markup by default.
unsigned rwg_desktop_notify(const char *app, const char *title, const char *body) {
    g_autoptr(GDBusConnection) bus = g_bus_get_sync(G_BUS_TYPE_SESSION, NULL, NULL);
    if (!bus)
        return 0;
    g_autofree char *escaped = g_markup_escape_text(body, -1);
    g_autoptr(GVariant) result = g_dbus_connection_call_sync(
        bus, "org.freedesktop.Notifications", "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications", "Notify",
        g_variant_new("(susssasa{sv}i)", app, 0u, "", title, escaped, NULL, NULL, -1),
        G_VARIANT_TYPE("(u)"), G_DBUS_CALL_FLAGS_NONE, 3000, NULL, NULL);
    unsigned id = 0;
    if (result)
        g_variant_get(result, "(u)", &id);
    return id;
}
