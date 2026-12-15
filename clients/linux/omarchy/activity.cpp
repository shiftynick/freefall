// Activity only. No key codes or pointer positions leave this disposable
// compositor. Its parent presents simulated input as wl_keyboard/wl_pointer.
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/managers/input/InputManager.hpp>
#include <fcntl.h>
#include <unistd.h>

static std::vector<CHyprSignalListener> listeners;

static void signalStop() {
    int fd = open("/tmp/physical-activity", O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0600);
    if (fd >= 0)
        close(fd);
}

APICALL EXPORT std::string PLUGIN_API_VERSION() { return HYPRLAND_API_VERSION; }
APICALL EXPORT PLUGIN_DESCRIPTION_INFO PLUGIN_INIT(HANDLE) {
    const char *dir = getenv("XDG_RUNTIME_DIR");
    if (!dir || std::string_view(dir) != "/run/ofall" || !getenv("OFALL_LAB") ||
        !access("/dev/input", F_OK) || !access("/run/user", F_OK))
        throw std::runtime_error("requires the disposable Omarchy lab");
    for (auto &keyboard : g_pInputManager->m_keyboards) {
        if (!keyboard->isVirtual() && keyboard->m_hlName == "wl_keyboard")
            listeners.push_back(keyboard->m_keyboardEvents.key.listen(signalStop));
    }
    for (auto &pointer : g_pInputManager->m_pointers) {
        if (pointer->isVirtual() || pointer->m_hlName != "wl_pointer")
            continue;
        auto &events = pointer->m_pointerEvents;
        listeners.push_back(events.motionAbsolute.listen(signalStop));
        listeners.push_back(events.motion.listen(signalStop));
        listeners.push_back(events.button.listen(signalStop));
        listeners.push_back(events.axis.listen(signalStop));
    }
    if (listeners.size() != 5)
        throw std::runtime_error("expected one parent keyboard and pointer");
    int fd = open("/tmp/activity-ready", O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0600);
    if (fd < 0)
        throw std::runtime_error("failed to arm test");
    close(fd);
    return {"ofall-fixture", "Parent device activity flag", "Freefall contributors", "1"};
}
APICALL EXPORT void PLUGIN_EXIT() {
    unlink("/tmp/activity-ready");
    listeners.clear();
}
