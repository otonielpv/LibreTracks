#include <lt_engine/devices/driver_control_panel.h>

#include <lt_engine/devices/driver_call_guard.h>

#include <nlohmann/json.hpp>

#if defined(_WIN32) && defined(JUCE_ASIO) && JUCE_ASIO
#  define LT_HAS_ASIO_PANEL 1
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#  include <objbase.h>
#  include <iasiodrv.h>

#  include <algorithm>
#  include <vector>
#else
#  define LT_HAS_ASIO_PANEL 0
#endif

namespace lt {
namespace {

std::string answer(const std::string& error) {
    nlohmann::json out;
    out["ok"] = error.empty();
    if (!error.empty()) out["error"] = error;
    // Driver messages come in the system code page, not always valid UTF-8.
    return out.dump(-1, ' ', false, nlohmann::json::error_handler_t::replace);
}

#if LT_HAS_ASIO_PANEL

// A driver that shows its window without blocking gets this long to do it.
constexpr ULONGLONG kWindowGraceMs = 2500;
// A driver may close one window to open another: not closed until this long
// without any.
constexpr ULONGLONG kClosedForMs = 400;

std::string to_utf8(const wchar_t* text) {
    const int size = WideCharToMultiByte(CP_UTF8, 0, text, -1, nullptr, 0, nullptr, nullptr);
    if (size <= 1) return {};
    std::string out(static_cast<std::size_t>(size), '\0');
    WideCharToMultiByte(CP_UTF8, 0, text, -1, out.data(), size, nullptr, nullptr);
    out.resize(static_cast<std::size_t>(size - 1));
    return out;
}

bool read_string(HKEY key, const wchar_t* value, std::wstring& out) {
    wchar_t buf[256] = {};
    DWORD size = sizeof(buf) - sizeof(wchar_t); // keep it NUL-terminated
    DWORD type = 0;
    if (RegQueryValueExW(key, value, nullptr, &type, reinterpret_cast<LPBYTE>(buf), &size)
            != ERROR_SUCCESS || type != REG_SZ)
        return false;
    out = buf;
    return true;
}

// Same lookup and naming as JUCE's ASIO device list: the "description" value,
// or the key name when there is none.
bool find_driver_class(const std::string& device_name, CLSID& out) {
    HKEY root = nullptr;
    if (RegOpenKeyExW(HKEY_LOCAL_MACHINE, L"software\\asio", 0, KEY_READ, &root) != ERROR_SUCCESS)
        return false;
    bool found = false;
    wchar_t key_name[256] = {};
    for (DWORD i = 0; !found && RegEnumKeyW(root, i, key_name, 256) == ERROR_SUCCESS; ++i) {
        HKEY key = nullptr;
        if (RegOpenKeyExW(root, key_name, 0, KEY_READ, &key) != ERROR_SUCCESS) continue;
        std::wstring clsid, description;
        if (read_string(key, L"clsid", clsid)) {
            if (!read_string(key, L"description", description)) description = key_name;
            found = to_utf8(description.c_str()) == device_name
                 && CLSIDFromString(clsid.c_str(), &out) == S_OK;
        }
        RegCloseKey(key);
    }
    RegCloseKey(root);
    return found;
}

BOOL CALLBACK collect_window(HWND window, LPARAM param) {
    DWORD pid = 0;
    GetWindowThreadProcessId(window, &pid);
    RECT rect{};
    if (pid == GetCurrentProcessId() && IsWindowVisible(window)
        && GetWindowRect(window, &rect) && rect.right > rect.left && rect.bottom > rect.top)
        reinterpret_cast<std::vector<HWND>*>(param)->push_back(window);
    return TRUE;
}

std::vector<HWND> visible_windows() {
    std::vector<HWND> windows;
    EnumWindows(&collect_window, reinterpret_cast<LPARAM>(&windows));
    return windows;
}

// Runs the driver's message loop until the windows it opened are gone.
// Returns false when none ever appeared.
bool pump_until_closed(const std::vector<HWND>& before) {
    bool seen = false;
    ULONGLONG last_seen = GetTickCount64();
    for (;;) {
        MSG msg;
        while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for (HWND window : visible_windows()) {
            if (std::find(before.begin(), before.end(), window) != before.end()) continue;
            if (!seen) SetForegroundWindow(window);
            seen = true;
            last_seen = GetTickCount64();
            break;
        }
        if (GetTickCount64() - last_seen > (seen ? kClosedForMs : kWindowGraceMs))
            return seen;
        MsgWaitForMultipleObjects(0, nullptr, FALSE, 50, QS_ALLINPUT);
    }
}

std::string show_panel(const std::string& device_name) {
    CLSID clsid{};
    if (!find_driver_class(device_name, clsid))
        return "device not found: " + device_name;
    CoInitialize(nullptr);
    IASIO* driver = nullptr;
    // ASIO drivers use their class id as the interface id too.
    if (CoCreateInstance(clsid, nullptr, CLSCTX_INPROC_SERVER, clsid,
                         reinterpret_cast<void**>(&driver)) != S_OK || driver == nullptr)
        return "the driver could not be loaded";

    // A failed init is not the end: with every output switched off ASIO4ALL
    // may refuse to start, and this window is where the user fixes that.
    const bool init_ok = driver->init(nullptr) != 0;
    char message[512] = {};
    if (!init_ok) driver->getErrorMessage(message);

    const auto before = visible_windows();
    const auto started = GetTickCount64();
    const auto result = driver->controlPanel();
    const bool blocked = GetTickCount64() - started > 1000;
    const bool shown = pump_until_closed(before) || blocked;
    driver->Release();

    if (shown || (init_ok && (result == ASE_OK || result == ASE_SUCCESS))) return {};
    if (!init_ok)
        return message[0] != '\0' ? std::string(message) : std::string("the driver did not start");
    return "the driver has no control panel";
}

#endif

} // namespace

std::string show_driver_control_panel_json(const std::string& device_name) {
#if LT_HAS_ASIO_PANEL
    std::string error;
    const auto call = call_driver_guarded([&] { error = show_panel(device_name); });
    return answer(call.ok ? error : std::string(call.error));
#else
    (void)device_name;
    return answer("driver control panels need an ASIO build");
#endif
}

} // namespace lt
