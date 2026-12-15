// Synthetic test pointer. The outer seat stands in for the user and the
// inner seat for the client. Both displays exist only inside the lab.
#include <linux/input-event-codes.h>
#include <stdlib.h>
#include <unistd.h>
#include <time.h>
#include <string.h>
#include "pointer.h"

static struct zwlr_virtual_pointer_manager_v1 *manager;
static void bindManager(void *data, struct wl_registry *r, unsigned id, const char *name, unsigned version) {
    if (!strcmp(name, zwlr_virtual_pointer_manager_v1_interface.name))
        manager = wl_registry_bind(r, id, &zwlr_virtual_pointer_manager_v1_interface, 1);
}
static void removed(void *data, struct wl_registry *r, unsigned id) {}
static unsigned nowMs(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

int main(int argc, char **argv) {
    const char *dir = getenv("XDG_RUNTIME_DIR");
    const char *display = getenv("WAYLAND_DISPLAY");
    if (argc != 2 || !dir || strcmp(dir, "/run/ofall") || !display || getenv("WAYLAND_SOCKET") ||
        (strcmp(display, "wayland-1") && strcmp(display, "wayland-2")) || !getenv("OFALL_LAB") ||
        !access("/run/user", F_OK) || !access("/dev/input", F_OK))
        return 2;
    struct wl_display *d = wl_display_connect(NULL);
    if (!d)
        return 1;
    struct wl_registry *r = wl_display_get_registry(d);
    struct wl_registry_listener rl = {bindManager, removed};
    wl_registry_add_listener(r, &rl, NULL);
    if (wl_display_roundtrip(d) < 0 || !manager)
        return 3;
    struct zwlr_virtual_pointer_v1 *p = zwlr_virtual_pointer_manager_v1_create_virtual_pointer(manager, NULL);
    if (!strcmp(argv[1], "seat")) {
        // Keep the parent seat alive until the entire namespace exits.
        if (wl_display_roundtrip(d) < 0)
            return 4;
        while (wl_display_dispatch(d) >= 0) {
        }
        return 0;
    }
    if (!strcmp(argv[1], "drag") && !strcmp(display, "wayland-2")) {
        // Keep the same virtual device alive across separate commands so
        // that removing a device cannot be mistaken for releasing a hold.
        char op;
        while (read(STDIN_FILENO, &op, 1) == 1) {
            if (op == 'o' || op == 'm')
                zwlr_virtual_pointer_v1_motion_absolute(p, nowMs(), op == 'o' ? 400 : 525, 300, 800, 600);
            else if (op == 'd' || op == 'u')
                zwlr_virtual_pointer_v1_button(p, nowMs(), BTN_LEFT, op == 'd');
            else
                return 2;
            zwlr_virtual_pointer_v1_frame(p);
            if (wl_display_roundtrip(d) < 0 || write(STDOUT_FILENO, &op, 1) != 1)
                return 4;
        }
        return 0;
    }
    if (!strcmp(argv[1], "move") || !strcmp(argv[1], "click")) {
        // Absolute center of the 800x600 physical output, or a user motion.
        int center = !strcmp(argv[1], "click");
        zwlr_virtual_pointer_v1_motion_absolute(p, nowMs(), center ? 400 : 210, center ? 300 : 170, 800, 600);
        zwlr_virtual_pointer_v1_frame(p);
        if (wl_display_roundtrip(d) < 0)
            return 4;
    } else if (strcmp(argv[1], "button"))
        return 2;
    if (strcmp(argv[1], "move")) {
        for (int i = 1; i >= 0; --i) {
            usleep(50000);
            zwlr_virtual_pointer_v1_button(p, nowMs(), BTN_LEFT, i);
            zwlr_virtual_pointer_v1_frame(p);
            if (wl_display_roundtrip(d) < 0)
                return 4;
        }
    }
    zwlr_virtual_pointer_v1_destroy(p);
    wl_display_roundtrip(d);
    wl_display_disconnect(d);
    return 0;
}
