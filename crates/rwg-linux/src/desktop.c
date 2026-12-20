#include <gio/gio.h>

// Missing schemas are common outside GNOME. Leave engine defaults alone.
int rwg_desktop_preferences(int *dark, int *motion, int *blink) {
    GSettingsSchemaSource *source = g_settings_schema_source_get_default();
    if (!source)
        return 0;
    g_autoptr(GSettingsSchema) schema =
        g_settings_schema_source_lookup(source, "org.gnome.desktop.interface", TRUE);
    if (!schema)
        return 0;
    g_autoptr(GSettings) prefs = g_settings_new_full(schema, NULL, NULL);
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
    return 1;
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
