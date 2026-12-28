# Respuesta a App Review (1.20.0, rechazo de la build 231)

Enviar solo cuando la build nueva esté subida y el vídeo grabado. Rellenar los `[...]`.

## Texto para pegar en App Store Connect

Hello,

Thank you for the detailed review. We have uploaded a new build, [BUILD NUMBER], that addresses the three points.

**Guideline 2.1(a), crash on "Take Photo or Video".** The app was missing the camera usage description, so iOS terminated it when the system file menu opened the camera. The description is now included, in English and Spanish. We also removed that menu where it made no sense: the camera is now offered only to take a photo for a song cover, and audio and cue files open the Files app directly.

**Guideline 4, sign-in in the default browser.** Signing in to Google Drive, OneDrive, Dropbox and Planning Center now happens inside the app, in Apple's ASWebAuthenticationSession sheet, which shows the page address. LibreTracks has no accounts of its own: there is no registration. These optional sign-ins only connect the user's existing account with that service, and each one can be disconnected at any time inside the app.

**Guideline 2.1, demo video.** As you confirmed, a simple video of the app running on a device is enough. It is filmed on a physical [iPhone/iPad MODEL] with this build, and it is here: [VIDEO LINK]. The link is also in the App Review Information section.

External hardware is optional. LibreTracks is a multitrack player for musicians, and every feature can be used from the screen. It has no dedicated accessory: it works with any standard MIDI pedal or controller.

Best regards,
Otoniel

## Guion del vídeo

Apple confirmó (2026-12-28) que basta un vídeo sencillo de la app en un dispositivo, sin MIDI ni accesorios. Usar la build nueva (TestFlight), en un iPhone o iPad físico.

1. Abrir LibreTracks desde la pantalla de inicio.
2. Abrir una canción y reproducirla.
3. Mover un par de volúmenes, silenciar una pista y saltar de sección.
4. Parar.

Subirlo con un enlace que se abra sin iniciar sesión y probarlo en una ventana privada.

## Probar antes de reenviar (iPhone o iPad, build nueva)

- Portada de una canción > Hacer foto: pide permiso y no se cierra.
- Nota de un pad, sonido de un loop, importar cues y buscar un audio que falta: se abre Archivos directamente, sin fototeca ni cámara, y el archivo se importa bien.
- Importar letra o acordes, y perfiles de controlador MIDI: tampoco ofrecen la cámara.
- Conectar Google Drive, OneDrive, Dropbox y Planning Center: la hoja sale encima de la app, en horizontal, y al terminar la cuenta queda conectada.
- Cerrar la hoja a medias: no sale ningún error y se puede volver a intentar.
