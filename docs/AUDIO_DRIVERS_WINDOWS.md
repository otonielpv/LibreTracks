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

# Panel del driver ASIO (Windows)

ASIO4ALL y otros drivers sólo ofrecen las salidas que se encienden en su propia
ventana, y ASIO4ALL guarda esa elección por programa. El botón «Abrir panel del
driver» (Configuración › Audio) la abre:

- `open_audio_driver_panel` cierra el dispositivo (`ReleaseOutputDevice`), lanza
  `LibreTracks.exe --audio-driver-panel <dispositivo>`, espera a que se cierre
  la ventana, vuelve a listar los dispositivos y reabre el audio
  (`ReopenOutputDevice`), también si algo falla.
- Va en un proceso hijo porque la ventana necesita un bucle de mensajes en el
  hilo que cargó el driver, y porque así un driver que falla no cierra la app.
  Es el mismo exe, así que ASIO4ALL aplica los ajustes a LibreTracks.
- El hijo habla con el driver sin JUCE (`driver_control_panel.cpp`): JUCE
  descarta un driver sin canales, que es justo cuando hace falta el panel.
- Máximo 15 minutos abierto; después se cierra y vuelve el sonido.
- Drivers que abren un programa aparte: el hijo termina enseguida. Tras cambiar
  algo ahí hay que pulsar «Refrescar dispositivos de audio».

«Refrescar dispositivos de audio» también cierra el driver ASIO en uso antes de
contar sus salidas: si no, JUCE no lo reabría y no se veían los canales nuevos.

```powershell
& "C:\Program Files\LibreTracks\LibreTracks.exe" --audio-driver-panel "ASIO4ALL v2" | Out-String
```
