/* Adds "Uninstall…" to the right-click menu of apps in the Whisker menu.
 * Choosing it runs ~/.local/bin/app-uninstall with the app's name, which
 * finds the app's package, asks first and removes it.
 *
 * GTK loads this into every GTK 3 app (xsettings Gtk/Modules), so it checks
 * at once whether it is inside the Whisker menu and otherwise does nothing.
 *
 * Build: gcc -shared -fPIC -O2 -o menu-uninstall.so menu-uninstall.c \
 *          $(pkg-config --cflags --libs gtk+-3.0)
 */
#include <gtk/gtk.h>
#include <glib/gi18n.h>
#include <string.h>

#define DOMAIN "xfce4-whiskermenu-plugin"

static gboolean in_whisker(void)
{
  gchar *cmd = NULL;
  gsize len = 0;
  gboolean yes = FALSE;
  if (g_file_get_contents("/proc/self/cmdline", &cmd, &len, NULL)) {
    /* The arguments are separated by NULs: look at each one. */
    for (gsize i = 0; i < len; i += strlen(cmd + i) + 1)
      if (g_str_has_suffix(cmd + i, "/libwhiskermenu.so")) yes = TRUE;
    g_free(cmd);
  }
  return yes;
}

static const char *item_label(GtkWidget *item)
{
  if (!GTK_IS_MENU_ITEM(item)) return NULL;
  return gtk_menu_item_get_label(GTK_MENU_ITEM(item));
}

static gboolean is_edit_item(GtkWidget *item)
{
  const char *l = item_label(item);
  return l && (strcmp(l, "Edit Application...") == 0 ||
               strcmp(l, g_dgettext(DOMAIN, "Edit Application...")) == 0);
}

static void on_uninstall(GtkMenuItem *item, gpointer data)
{
  const char *name = data;
  gchar *helper = g_build_filename(g_get_home_dir(), ".local/bin/app-uninstall", NULL);
  gchar *argv[] = { helper, "--app", (gchar *)name, NULL };
  GError *err = NULL;
  if (!g_spawn_async(NULL, argv, NULL, G_SPAWN_DEFAULT, NULL, NULL, NULL, &err)) {
    g_warning("menu-uninstall: %s", err->message);
    g_error_free(err);
  }
  g_free(helper);
}

/* The menu's first item is the app's name (greyed out). */
static gchar *app_name(GtkWidget *menu)
{
  GList *kids = gtk_container_get_children(GTK_CONTAINER(menu));
  gchar *name = NULL;
  if (kids && item_label(kids->data) && !gtk_widget_get_sensitive(kids->data))
    name = g_strdup(item_label(kids->data));
  g_list_free(kids);
  return name;
}

/* Runs when the menu is about to appear, after Whisker has filled it. */
static void on_menu_show(GtkWidget *menu, gpointer data)
{
  if (g_object_get_data(G_OBJECT(menu), "bobw-uninstall")) return;
  gchar *name = app_name(menu);
  if (!name || !*name) { g_free(name); return; }

  GtkWidget *sep = gtk_separator_menu_item_new();
  GtkWidget *item = gtk_menu_item_new_with_label("Uninstall…");
  gtk_style_context_add_class(gtk_widget_get_style_context(item), "uninstall-item");
  g_signal_connect_data(item, "activate", G_CALLBACK(on_uninstall), name,
                        (GClosureNotify)g_free, 0);
  gtk_menu_shell_append(GTK_MENU_SHELL(menu), sep);
  gtk_menu_shell_append(GTK_MENU_SHELL(menu), item);
  gtk_widget_show(sep);
  gtk_widget_show(item);
  g_object_set_data(G_OBJECT(menu), "bobw-uninstall", item);
}

/* "parent-set" runs for every widget put into a container. An app's menu is
 * the one that gets an "Edit Application..." item. */
static gboolean on_parent_set(GSignalInvocationHint *hint, guint n,
                              const GValue *values, gpointer data)
{
  GtkWidget *w = GTK_WIDGET(g_value_get_object(&values[0]));
  GtkWidget *menu = gtk_widget_get_parent(w);
  if (GTK_IS_MENU(menu) && is_edit_item(w) &&
      !g_object_get_data(G_OBJECT(menu), "bobw-watched")) {
    g_object_set_data(G_OBJECT(menu), "bobw-watched", GINT_TO_POINTER(1));
    g_signal_connect(menu, "show", G_CALLBACK(on_menu_show), NULL);
    if (gtk_widget_get_visible(menu)) on_menu_show(menu, NULL);
  }
  return TRUE; /* keep the hook */
}

G_MODULE_EXPORT void gtk_module_init(gint *argc, gchar ***argv)
{
  if (!in_whisker()) return;
  gpointer klass = g_type_class_ref(GTK_TYPE_WIDGET);
  g_signal_add_emission_hook(g_signal_lookup("parent-set", GTK_TYPE_WIDGET), 0,
                             on_parent_set, NULL, NULL);
  g_type_class_unref(klass);
}

