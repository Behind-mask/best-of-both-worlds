/* Gives Clipman's history menu (Super+V) CSS classes so gtk.css can style it
 * as a macOS-style clipboard panel without touching any other app's menus.
 * Loaded only into xfce4-clipman, by clipman-start.
 *
 * It also keeps Clipman running when no top bar has a system tray: Clipman quits a
 * minute after starting if its tray icon isn't shown, and Xfce allows only one tray,
 * on the laptop screen's top bar, so with the lid closed the clipboard stopped working.
 * clipman-start preloads this file (LD_PRELOAD) so Clipman's check gets the answer below.
 *
 *   menu.clipman-menu            the menu
 *   menuitem.clip-entry          a copied item
 *   menuitem.clip-action         Show full history / Clear history / Settings
 *
 * Build: gcc -shared -fPIC -O2 -o clipman-style.so clipman-style.c \
 *          $(pkg-config --cflags --libs gtk+-3.0)
 */
#include <gtk/gtk.h>

static gboolean is_clipman_menu(GtkWidget *w)
{
  return w && GTK_IS_MENU(w) && g_strcmp0(G_OBJECT_TYPE_NAME(w), "ClipmanMenu") == 0;
}

static void tag(GtkWidget *w, const char *cls)
{
  GtkStyleContext *sc = gtk_widget_get_style_context(w);
  if (!gtk_style_context_has_class(sc, cls))
    gtk_style_context_add_class(sc, cls);
}

/* "parent-set" runs for every widget put into a container: tag the menu and
 * each item Clipman adds to it. Clipman's own commands have mnemonics
 * ("_Clear history"); copied items never do. */
static gboolean on_parent_set(GSignalInvocationHint *hint, guint n,
                              const GValue *values, gpointer data)
{
  GtkWidget *w = GTK_WIDGET(g_value_get_object(&values[0]));
  GtkWidget *parent = gtk_widget_get_parent(w);

  if (is_clipman_menu(w)) {
    tag(w, "clipman-menu");
  } else if (is_clipman_menu(parent) && GTK_IS_MENU_ITEM(w) &&
             !GTK_IS_SEPARATOR_MENU_ITEM(w)) {
    tag(parent, "clipman-menu");
    tag(w, gtk_menu_item_get_use_underline(GTK_MENU_ITEM(w)) ? "clip-action"
                                                              : "clip-entry");
  }
  return TRUE; /* keep the hook */
}

/* Clipman's "is my tray icon shown?" check: always yes. Only Clipman gets this: the
 * preload is dropped below so programs Clipman starts don't inherit it. */
G_MODULE_EXPORT gboolean gtk_status_icon_is_embedded(GtkStatusIcon *icon)
{
  (void)icon;
  return TRUE;
}

G_MODULE_EXPORT void gtk_module_init(gint *argc, gchar ***argv)
{
  g_unsetenv("LD_PRELOAD");
  gpointer klass = g_type_class_ref(GTK_TYPE_WIDGET);
  g_signal_add_emission_hook(g_signal_lookup("parent-set", GTK_TYPE_WIDGET), 0,
                             on_parent_set, NULL, NULL);
  g_type_class_unref(klass);
}
