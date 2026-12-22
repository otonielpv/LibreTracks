# Respuesta a App Review (1.20.0, build 231)

Enviar solo cuando la build nueva esté subida y el vídeo grabado. Rellenar los `[...]`.

## Texto para pegar en App Store Connect

Hello,

Thank you for the detailed review. We have uploaded a new build, [BUILD NUMBER], that addresses the three points.

**Guideline 2.1(a), crash on "Take Photo or Video".** The app was missing the camera usage description, so iOS terminated it when the system file menu opened the camera. The description is now included, in English and Spanish. We also removed that menu where it made no sense: the camera is now offered only to take a photo for a song cover, and audio and cue files open the Files app directly.

**Guideline 4, sign-in in the default browser.** Signing in to Google Drive, OneDrive, Dropbox and Planning Center now happens inside the app, in Apple's ASWebAuthenticationSession sheet, which shows the page address. LibreTracks has no accounts of its own: there is no registration. These optional sign-ins only connect the user's existing account with that service, and each one can be disconnected at any time inside the app.

**Guideline 2.1, demo video.** The video, filmed on a physical [iPhone/iPad MODEL], is here: [VIDEO LINK]. It shows this build pairing with a [PEDAL OR CONTROLLER MODEL] over Bluetooth and the whole workflow with it. The link is also in the App Review Information section.

External hardware is optional. LibreTracks is a multitrack player for musicians, and every feature can be used from the screen. It has no dedicated accessory: it works with any standard MIDI pedal or controller.

Best regards,
Otoniel

## Guion del vídeo

Una sola toma, con otro móvil o cámara. Se tienen que ver a la vez el iPhone o iPad y la pedalera. Usar la build nueva (TestFlight). Olvidar antes la pedalera en LibreTracks y en los ajustes de Bluetooth, para que se vea el emparejamiento desde cero.

1. La pedalera apagada junto al iPhone. Encenderla.
2. Abrir LibreTracks desde la pantalla de inicio. Enseñar la versión si está a mano.
3. Ajustes > MIDI > Buscar dispositivos Bluetooth. Aceptar el permiso.
4. Tocar la pedalera en la lista, esperar a que ponga que está conectada y cerrar.
5. Elegirla como dispositivo de entrada MIDI.
6. Con MIDI Learn, asignar un pedal a reproducir/parar y otro a la sección siguiente.
7. Abrir una canción y manejarla solo con el pie: arrancar, saltar de sección y parar.
8. Apagar la pedalera y arrancar la canción desde la pantalla, para que se vea que es opcional.

Subirlo con un enlace que se abra sin iniciar sesión y probarlo en una ventana privada.

## Probar antes de reenviar (iPhone o iPad, build nueva)

- Portada de una canción > Hacer foto: pide permiso y no se cierra.
- Nota de un pad, sonido de un loop, importar cues y buscar un audio que falta: se abre Archivos directamente, sin fototeca ni cámara, y el archivo se importa bien.
- Importar letra o acordes, y perfiles de controlador MIDI: tampoco ofrecen la cámara.
- Conectar Google Drive, OneDrive, Dropbox y Planning Center: la hoja sale encima de la app, en horizontal, y al terminar la cuenta queda conectada.
- Cerrar la hoja a medias: no sale ningún error y se puede volver a intentar.
