/* Lite Terminal: Ctrl+C copies when text is selected (else interrupts), Ctrl+V pastes.
 * Ctrl+Shift+C and Ctrl+Shift+V keep working. The terminal has no setting for its
 * shortcuts, so this is a GTK module.
 *
 * GTK loads it into every GTK 3 app (xsettings Gtk/Modules); it does nothing outside
 * Lite Terminal. GTK and VTE are looked up at run time, so their headers are not needed.
 *
 * Build: gcc -shared -fPIC -O2 -Wl,-z,nodelete -o terminal-keys.so terminal-keys.c -ldl
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <string.h>

typedef struct { int type; void *window; signed char send_event; unsigned time, state, keyval; } Key;

#define FN(ret, name, ...) ret (*name)(__VA_ARGS__) = (ret (*)(__VA_ARGS__))dlsym(RTLD_DEFAULT, #name)

static int snoop(void *window, Key *e, void *data)
{
    FN(void *, gtk_window_get_focus, void *);
    FN(unsigned long, g_type_from_name, const char *);
    FN(int, g_type_check_instance_is_a, void *, unsigned long);
    FN(int, vte_terminal_get_has_selection, void *);
    FN(void, vte_terminal_copy_clipboard_format, void *, int);
    FN(void, vte_terminal_unselect_all, void *);
    FN(void, vte_terminal_paste_clipboard, void *);

    /* key press with Ctrl alone (not Shift, Alt or Super) */
    if (e->type != 8 || (e->state & (1u | 4u | 8u | 64u)) != 4u)
        return 0;
    unsigned long vte = g_type_from_name("VteTerminal");
    void *term = vte ? gtk_window_get_focus(window) : 0;
    if (!term || !g_type_check_instance_is_a(term, vte))
        return 0;
    if ((e->keyval == 'c' || e->keyval == 'C') && vte_terminal_get_has_selection(term)) {
        vte_terminal_copy_clipboard_format(term, 1); /* plain text */
        vte_terminal_unselect_all(term);             /* so the next Ctrl+C interrupts */
        return 1;
    }
    if (e->keyval == 'v' || e->keyval == 'V') {
        vte_terminal_paste_clipboard(term);
        return 1;
    }
    return 0;
}

int gtk_module_init(int *argc, char ***argv)
{
    FN(unsigned, gtk_key_snooper_install, int (*)(void *, Key *, void *), void *);
    FN(const char *, g_get_prgname, void);
    const char *prog = g_get_prgname ? g_get_prgname() : 0;
    if (prog && !strcmp(prog, "lite-terminal") && gtk_key_snooper_install)
        gtk_key_snooper_install(snoop, 0);
    return 0;
}
