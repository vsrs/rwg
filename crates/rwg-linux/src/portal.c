// A private GMainContext keeps the synchronous dialog from reentering rwg.
// Async requests run this same function on a worker with a cancellation fd.
#include <gio/gio.h>
#include <glib-unix.h>
#include <unistd.h>

#define BUS "org.freedesktop.portal.Desktop"
#define DESKTOP "/org/freedesktop/portal/desktop"
#define REQUEST "org.freedesktop.portal.Request"

typedef struct {
    const char *name;
    const char *const *patterns;
} Filter;
typedef struct {
    GMainLoop *loop;
    GVariant *response;
    const char *path;
    gboolean cancelled;
} Request;

static void response(GDBusConnection *bus, const char *sender, const char *path, const char *iface,
                     const char *signal, GVariant *args, gpointer data) {
    Request *r = data;
    if (r->path && !strcmp(path, r->path) && !r->response) {
        r->response = g_variant_ref(args);
        g_main_loop_quit(r->loop);
    }
}
static gboolean cancel(gint fd, GIOCondition condition, gpointer data) {
    Request *r = data;
    r->cancelled = TRUE;
    g_main_loop_quit(r->loop);
    return G_SOURCE_REMOVE;
}
static void vanished(GDBusConnection *c, const char *name, gpointer data) {
    g_main_loop_quit(((Request *)data)->loop);
}

// Paths are native byte strings. The receiver copies each before returning.
int rwg_choose(const char *parent, const char *caption, int save, int folder, int multiple,
               const char *path, const char *name, const Filter *filters, size_t count,
               int cancel_fd, void (*receive)(void *, const char *), void *out) {
    g_autoptr(GMainContext) context = g_main_context_new();
    g_autoptr(GMainLoop) loop = g_main_loop_new(context, FALSE);
    g_autoptr(GError) error = NULL;
    g_autoptr(GDBusConnection) bus = g_bus_get_sync(G_BUS_TYPE_SESSION, NULL, &error);
    if (!bus) {
        receive(out, error->message);
        return -1;
    }
    Request r = {.loop = loop};
    g_main_context_push_thread_default(context);
    guint sub = g_dbus_connection_signal_subscribe(bus, BUS, REQUEST, "Response", NULL, NULL,
                                                   G_DBUS_SIGNAL_FLAGS_NONE, response, &r, NULL);
    GVariantBuilder opts;
    g_variant_builder_init(&opts, G_VARIANT_TYPE_VARDICT);
#define OPTION(k, v) g_variant_builder_add(&opts, "{sv}", k, v)
    OPTION("modal", g_variant_new_boolean(TRUE));
    if (!save) {
        OPTION("multiple", g_variant_new_boolean(multiple));
        OPTION("directory", g_variant_new_boolean(folder));
    }
    if (path) {
        gboolean is_dir = g_file_test(path, G_FILE_TEST_IS_DIR);
        g_autofree char *dir = is_dir ? g_strdup(path) : g_path_get_dirname(path);
        OPTION("current_folder", g_variant_new_bytestring(dir));
        if (save && !is_dir && !name) {
            g_autofree char *base = g_path_get_basename(path);
            if (g_utf8_validate(base, -1, NULL))
                OPTION("current_name", g_variant_new_string(base));
        }
    }
    if (save && name)
        OPTION("current_name", g_variant_new_string(name));
    if (count) {
        GVariantBuilder list;
        g_variant_builder_init(&list, G_VARIANT_TYPE("a(sa(us))"));
        for (size_t i = 0; i < count; ++i) {
            GVariantBuilder pats;
            g_variant_builder_init(&pats, G_VARIANT_TYPE("a(us)"));
            for (const char *const *p = filters[i].patterns; *p; ++p)
                g_variant_builder_add(&pats, "(us)", 0u, *p);
            g_variant_builder_add(&list, "(sa(us))", filters[i].name, &pats);
        }
        OPTION("filters", g_variant_builder_end(&list));
    }
    g_autoptr(GVariant) result = g_dbus_connection_call_sync(
        bus, BUS, DESKTOP, "org.freedesktop.portal.FileChooser", save ? "SaveFile" : "OpenFile",
        g_variant_new("(ssa{sv})", parent, caption, &opts), G_VARIANT_TYPE("(o)"),
        G_DBUS_CALL_FLAGS_NONE, 10000, NULL, &error);
    int status = -1;
    if (result) {
        g_variant_get(result, "(&o)", &r.path);
        guint watch = g_bus_watch_name_on_connection(bus, BUS, G_BUS_NAME_WATCHER_FLAGS_NONE, NULL,
                                                     vanished, &r, NULL);
        GSource *source = NULL;
        if (cancel_fd >= 0) {
            source = g_unix_fd_source_new(cancel_fd, G_IO_IN | G_IO_HUP | G_IO_ERR);
            g_source_set_callback(source, G_SOURCE_FUNC(cancel), &r, NULL);
            g_source_attach(source, context);
        }
        g_main_loop_run(loop);
        if (source) {
            g_source_destroy(source);
            g_source_unref(source);
        }
        g_bus_unwatch_name(watch);
        if (r.cancelled) {
            g_dbus_connection_call(bus, BUS, r.path, REQUEST, "Close", NULL, NULL,
                                   G_DBUS_CALL_FLAGS_NONE, 3000, NULL, NULL, NULL);
            status = 1;
        } else if (r.response && g_variant_is_of_type(r.response, G_VARIANT_TYPE("(ua{sv})"))) {
            guint code;
            g_autoptr(GVariant) dict = NULL;
            g_variant_get(r.response, "(u@a{sv})", &code, &dict);
            g_auto(GStrv) uris = NULL;
            gboolean has_uris = g_variant_lookup(dict, "uris", "^as", &uris);
            // GNOME 42 reports WM_DELETE_WINDOW as "ended in another
            // way" with an explicit empty file list. Other failures stay errors.
            if (code == 1 || (code == 2 && has_uris && !uris[0]))
                status = 1;
            if (code == 0) {
                if (has_uris) {
                    status = 0;
                    for (int i = 0; uris[i]; ++i) {
                        g_autoptr(GFile) file = g_file_new_for_uri(uris[i]);
                        g_autofree char *local = g_file_get_path(file);
                        if (!local) {
                            status = -1;
                            break;
                        }
                        receive(out, local);
                    }
                }
            }
        }
    }
    g_dbus_connection_signal_unsubscribe(bus, sub);
    g_clear_pointer(&r.response, g_variant_unref);
    g_main_context_pop_thread_default(context);
    if (status < 0)
        receive(out, error ? error->message : "Invalid or non-local file chooser response");
    return status;
}
