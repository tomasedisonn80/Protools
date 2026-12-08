// Original test helper. Send a real keyboard event to the authorized fixture's native window.
#include <X11/Xlib.h>
#include <X11/keysym.h>
#include <cstring>

int main() {
    Display *display = XOpenDisplay(nullptr);
    if (!display) return 1;
    Window root = DefaultRootWindow(display), actual_root{}, parent{}, *children{};
    unsigned count = 0;
    Window target = 0;
    if (XQueryTree(display, root, &actual_root, &parent, &children, &count)) {
        for (unsigned i = 0; i < count; ++i) {
            char *title = nullptr;
            if (XFetchName(display, children[i], &title) && title) {
                if (std::strcmp(title, "SoundCraft ARA fixture") == 0) target = children[i];
                XFree(title);
            }
        }
        if (children) XFree(children);
    }
    if (!target) {
        XCloseDisplay(display);
        return 2;
    }
    XEvent event{};
    event.xkey.type = KeyPress;
    event.xkey.display = display;
    event.xkey.window = target;
    event.xkey.root = root;
    event.xkey.keycode = XKeysymToKeycode(display, XK_g);
    event.xkey.same_screen = True;
    const bool sent = XSendEvent(display, target, False, KeyPressMask, &event);
    XSync(display, False);
    XCloseDisplay(display);
    return sent ? 0 : 3;
}
