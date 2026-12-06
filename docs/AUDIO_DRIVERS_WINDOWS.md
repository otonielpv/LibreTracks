# Drivers ASIO que cierran la app (Windows)

Para saber cuántas salidas tiene un dispositivo ASIO hay que cargar su driver,
y al abrir Configuración o Remote se cargan **todos** los instalados, no sólo
el de la interfaz que se usa. Hay drivers que cierran el proceso entero al
cargarse (ExitProcess, abort, `__fastfail`): ni `call_driver_guarded` ni el
filtro de `crash_report` lo pueden parar. Caso de campo en 1.18: la app se
cerraba al abrir Configuración o Remote, sin `crash-*.txt`, hasta que el
usuario desinstaló los drivers ASIO que no eran de su interfaz.

Desde 1.18.2 la carga se hace en un proceso aparte:

- El motor pregunta al host (`set_external_channel_probe`,
  `native/audio-engine-v2/include/lt_engine/devices/external_channel_probe.h`).
- En Windows la app arranca una copia de sí misma por driver:
  `LibreTracks.exe --probe-audio-driver <backend> <dispositivo>`
  (`apps/desktop/src-tauri/src/infra/audio_driver_probe.rs`). El hijo responde
  `{"ok":true,"names":[...]}` y sale antes de levantar nada de la app.
- Si el hijo muere, la app sigue abierta y el driver:
  - se oculta de la lista de dispositivos;
  - queda en `%APPDATA%\com.libretracks.desktop\audio-driver-blocklist.json`
    (con motivo, código de salida, fecha y versión), así que no se vuelve a
    cargar en el siguiente arranque;
  - deja una línea `[audio-driver] ...` en `logs/errors.log`;
  - deja `probe_device FAILED (external)` en
    `%LOCALAPPDATA%\LibreTracks\lt_audio_debug.log`;
  - aparece en Configuración › Audio, en «Drivers de audio bloqueados», con
    un botón «Volver a probar» que lo saca de la lista y fuerza un escaneo.
- Un driver que sólo lanza una excepción, o que tarda más de 30 s, se oculta
  en esa sesión y se registra, pero **no** se bloquea.
- Si no se puede lanzar el hijo (antivirus, exe movido), se registra y se
  sondea dentro de la app como antes.
- Fuera de Windows no se instala: el sondeo sigue dentro del proceso.

Para probarlo a mano con un driver concreto:

```powershell
& "C:\Program Files\LibreTracks\LibreTracks.exe" --probe-audio-driver ASIO "ASIO4ALL v2" | Out-String
```
