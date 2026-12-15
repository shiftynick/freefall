#include <wayland-client.h>
#include <string.h>
#include <stdarg.h>
#include <stdint.h>
// Aquamarine 0.16 requests xdg_wm_base v6 unconditionally. The headless
// Sway 1.12 parent advertises v5. Cap this one bind in the nested process.
// Forward arguments via the array API, following the Wayland signature.
struct wl_proxy *wl_proxy_marshal_flags(struct wl_proxy *p, uint32_t op, const struct wl_interface *iface,
                                        uint32_t version, uint32_t flags, ...) {
    const struct wl_interface *pi = wl_proxy_get_interface(p);
    if (op >= (uint32_t)pi->method_count)
        __builtin_trap();
    const char *sig = pi->methods[op].signature;
    union wl_argument args[32] = {0};
    va_list ap;
    va_start(ap, flags);
    unsigned i = 0;
    for (; *sig; sig++) {
        if (i >= 32)
            __builtin_trap();
        switch (*sig) {
        case 'u':
            args[i++].u = va_arg(ap, uint32_t);
            break;
        case 'f':
        case 'h':
        case 'i':
            args[i++].i = va_arg(ap, int32_t);
            break;
        case 'o':
            args[i++].o = va_arg(ap, struct wl_object *);
            break;
        case 'n':
            (void)va_arg(ap, void *);
            args[i++].n = 0;
            break;
        case 's':
            args[i++].s = va_arg(ap, const char *);
            break;
        case 'a':
            args[i++].a = va_arg(ap, struct wl_array *);
            break;
        default:
            break;
        }
    }
    va_end(ap);
    if (!strcmp(pi->name, "wl_registry") && iface && !strcmp(iface->name, "xdg_wm_base") && version > 5)
        version = args[2].u = 5;
    return wl_proxy_marshal_array_flags(p, op, iface, version, flags, args);
}
