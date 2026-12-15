const { app, BrowserWindow } = require('electron');
const fs = require('node:fs');

if (process.env.OFALL_LAB !== "1" || process.env.XDG_RUNTIME_DIR !== "/run/ofall" ||
    process.env.WAYLAND_DISPLAY !== "wayland-2" || process.env.WAYLAND_SOCKET ||
    fs.existsSync('/run/user') || fs.existsSync('/dev/input') || __dirname !== '/lab')
    throw new Error("Use the isolated Omarchy lab launcher");

let window;
app.whenReady().then(() => {
    app.setAccessibilitySupportEnabled(true);
    window = new BrowserWindow({ width: 300, height: 250, webPreferences: { sandbox: true, contextIsolation: true, nodeIntegration: false } });
    window.removeMenu();
    window.loadFile('/lab/web.html');
});
